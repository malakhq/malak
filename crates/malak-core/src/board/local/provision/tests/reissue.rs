//! Explicit replacement and board-owned retry identities.

use super::*;
use crate::{GetReply, SendRequest};
use malak_layers::{ClaimedSession, ProcessIdentity, SessionProcess};
use malak_proto::encode_frame;

#[test]
fn reissue_applies_exactly_the_requested_grant() {
    let fixture = Fixture::new();
    let id = fixture.enrol_with("worker", [Action::Send, Action::Read]);
    let mut requested = Grant::default();
    requested.allow("lead".parse().unwrap(), [Action::Get]);

    fixture
        .entrances
        .replace_local(
            &id,
            &fixture.saved_fingerprint(&id),
            &fixture.root.path().join("worker"),
            None,
            Some(requested.clone()),
        )
        .unwrap();

    assert_eq!(
        fixture.owner.status(Some(&id), None).participants[0].grant,
        requested
    );
}

#[test]
fn a_stale_reissue_changes_neither_grant_nor_key() {
    let fixture = Fixture::new();
    let id = fixture.enrol_with("worker", [Action::Send]);
    let fingerprint = fixture.saved_fingerprint(&id);
    let before = fixture.owner.status(Some(&id), None).participants[0]
        .grant
        .clone();
    let path = fixture.root.path().join("replacement");

    let result =
        fixture
            .entrances
            .replace_local(&id, &"0".repeat(64), &path, None, Some(Grant::default()));

    assert!(result.unwrap_err().to_string().contains("fingerprint"));
    assert_eq!(fixture.saved_fingerprint(&id), fingerprint);
    assert_eq!(
        fixture.owner.status(Some(&id), None).participants[0].grant,
        before
    );
    assert!(!path.exists());
}

#[test]
fn participant_sends_cannot_create_channels_with_reserved_message_ids() {
    let fixture = Fixture::new();
    for id in ["malak:claim-example", "claim-example"] {
        let result = fixture
            .owner
            .lead()
            .send(SendRequest::note("new-channel", id, b"body"));
        assert!(result.unwrap_err().to_string().contains("reserved"));
        assert!(
            fixture
                .owner
                .status(None, Some(&"new-channel".parse().unwrap()))
                .channels
                .is_empty()
        );
    }
}

fn ended_worker() -> (Fixture, ParticipantId, PathBuf) {
    let mut fixture = Fixture::new();
    let mut grant = Grant::default();
    grant.allow("lead".parse().unwrap(), [Action::Send]);
    let id = fixture
        .entrances
        .enrol_at(
            "worker",
            grant,
            &fixture.root.path().join("worker"),
            nix::unistd::geteuid().as_raw(),
            None,
            Some(ClaimedSession {
                process: SessionProcess {
                    identity: ProcessIdentity {
                        pid: 123,
                        start_time: 456,
                    },
                    program: "fixture".into(),
                },
                folder: None,
            }),
        )
        .unwrap();
    fixture.entrances.set_process_identity(|_| None).unwrap();
    let path = fixture.root.path().join("result");
    std::fs::write(&path, "completed").unwrap();
    (fixture, id, path)
}

#[test]
fn a_legacy_exit_report_keeps_its_original_retry_id() {
    let (fixture, id, path) = ended_worker();
    let person = &fixture.owner.status(Some(&id), None).participants[0];
    let legacy = format!(
        "claim-{id}-{}-ended",
        person.claim.as_ref().unwrap().issued_at_ms
    );
    let body = format!(
        "Worker exit status: 0\n\n{}\n\ncompleted",
        crate::claim_notice::ended(&person.name)
    );
    let mut request = SendRequest::note("lead", &legacy, body.as_bytes());
    request.kind = crate::Kind::Report;
    let sender = crate::record_fields::RecordSender {
        id: &id,
        name: &person.name,
        grade: crate::Grade::Proven,
        peer: None,
        agent_session_id: None,
    };
    let board = &fixture.owner.board;
    let original = board
        .persist_send(
            request.validate(&board.limits, sender.grade).unwrap(),
            sender,
            |name| Ok(board.table.check().channels.get(name).unwrap().clone()),
        )
        .unwrap();

    let (retry, message) = fixture
        .entrances
        .report_worker_exit(
            &id,
            0,
            &path,
            None,
            &Arc::new(malak_layers::SenderPeer::transport("unix")),
        )
        .unwrap();

    assert_eq!(message, legacy);
    assert_eq!(retry.position, original.position);
    assert!(retry.duplicate);
}

#[test]
fn a_worker_exit_report_retries_after_its_connection_drops() {
    let (fixture, id, path) = ended_worker();
    let request = || {
        encode_frame(
            1,
            "WORKER_EXIT",
            3,
            |out| {
                out.str("id").unwrap().str(id.as_str()).unwrap();
                out.str("status").unwrap().str("0").unwrap();
                out.str("path")
                    .unwrap()
                    .str(path.to_str().unwrap())
                    .unwrap();
            },
            &[],
        )
        .unwrap()
    };
    let state = fixture.root.path().join("state");
    let credential = || OwnerCredential::read(&state).unwrap();
    let address = credential().address().to_owned();
    let unix = Arc::new(UnixTransport::bind(&address).unwrap());

    std::thread::scope(|tasks| {
        let fixture = &fixture;
        let unix = &unix;
        let address = &address;
        let (admitted, ready) = mpsc::channel();
        let (closed, resume) = mpsc::channel();
        let server = tasks.spawn(move || {
            let link = unix.accept(address).unwrap();
            let mut owner = fixture
                .entrances
                .open(Entrance::Owner, unix.clone(), link)
                .unwrap()
                .owner_requests()
                .unwrap();
            let request = owner.next_request().unwrap();
            admitted.send(()).unwrap();
            resume.recv_timeout(WAIT).unwrap();
            let _ = owner.dispatch(request);
        });
        let mut first = LocalClient::owner(unix.clone(), credential()).unwrap();
        first.send_frame(request(), WAIT).unwrap();
        ready.recv_timeout(WAIT).unwrap();
        drop(first);
        closed.send(()).unwrap();
        server.join().unwrap();

        let server = tasks.spawn(move || {
            let link = unix.accept(address).unwrap();
            let mut owner = fixture
                .entrances
                .open(Entrance::Owner, unix.clone(), link)
                .unwrap()
                .owner_requests()
                .unwrap();
            let request = owner.next_request().unwrap();
            owner.dispatch(request).unwrap();
        });
        let mut retry = LocalClient::owner(unix.clone(), credential()).unwrap();
        let reply = retry.owner_call(request(), 1).unwrap();
        assert!(
            crate::frame_fields::Fields::new(&reply)
                .unwrap()
                .get("duplicate")
                .unwrap()
                .bool()
                .unwrap()
        );
        server.join().unwrap();
    });
    let GetReply::Message(record) = fixture.owner.lead().get("lead", 1).unwrap() else {
        panic!("exit report missing")
    };
    assert!(record.id.as_str().starts_with("malak:"));
    assert!(record.body.ends_with(b"completed"));
    assert_eq!(
        fixture
            .owner
            .status(None, Some(&"lead".parse().unwrap()))
            .channels[0]
            .head,
        2
    );
}
