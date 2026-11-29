//! Count small requests with a child proxy so native caller identity is kept.

use std::{
    cell::RefCell,
    fs,
    io::{BufRead, BufReader, Write},
    path::{Path, PathBuf},
    process::{Child, ChildStdin, ChildStdout, Command, Stdio},
};

pub(super) struct CountedLead {
    socket: PathBuf,
    upstream: PathBuf,
    proxy: Child,
    input: RefCell<ChildStdin>,
    output: RefCell<BufReader<ChildStdout>>,
    fault: PathBuf,
}

impl CountedLead {
    pub(super) fn open(handover: &Path) -> Self {
        let key = malak_core::HandoverFile::read(handover).unwrap();
        let socket = PathBuf::from(key.address().strip_prefix("unix:").unwrap());
        let upstream = socket.with_extension("counted");
        let fault = socket.with_extension("drop-reply");
        fs::rename(&socket, &upstream).unwrap();
        let mut proxy = Command::new("python3")
            .args([
                "-B",
                "-u",
                concat!(
                    env!("CARGO_MANIFEST_DIR"),
                    "/tests/fixtures/counted_lead.py"
                ),
            ])
            .arg(&socket)
            .arg(&upstream)
            .arg(&fault)
            .stdin(Stdio::piped())
            .stdout(Stdio::piped())
            .spawn()
            .unwrap();
        let mut output = BufReader::new(proxy.stdout.take().unwrap());
        let mut ready = String::new();
        output.read_line(&mut ready).unwrap();
        assert_eq!(ready.trim(), "ready");
        let input = proxy.stdin.take().unwrap();
        Self {
            socket,
            upstream,
            proxy,
            input: RefCell::new(input),
            output: RefCell::new(output),
            fault,
        }
    }

    pub(super) fn calls(&self) -> u64 {
        self.input.borrow_mut().write_all(b"count\n").unwrap();
        let mut reply = String::new();
        self.output.borrow_mut().read_line(&mut reply).unwrap();
        reply.trim().parse().unwrap()
    }

    pub(super) fn drop_reply_after(&self, calls: u64) {
        fs::write(&self.fault, calls.to_string()).unwrap();
    }
}

impl Drop for CountedLead {
    fn drop(&mut self) {
        self.proxy.kill().unwrap();
        self.proxy.wait().unwrap();
        fs::remove_file(&self.socket).unwrap();
        fs::rename(&self.upstream, &self.socket).unwrap();
        let _ = fs::remove_file(&self.fault);
    }
}
