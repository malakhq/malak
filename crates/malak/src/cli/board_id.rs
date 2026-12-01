//! Board identity is the public-key pin required by its authenticated opening.

use super::{config::Board, config::Config, owner_credential};
use malak::Error;
use std::path::Path;

pub(super) fn from_board(board: &Board) -> Result<String, Error> {
    let credential = owner_credential(board)?;
    super::board::check_owner_address(board, &credential)?;
    Ok(credential
        .board_key()
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect())
}

pub(super) fn read(config: &Path) -> Result<String, Error> {
    from_board(&Config::read(Some(config.to_owned()))?.board)
}

/// Resolve a recorded pin or its legacy config locator without guessing.
pub(super) fn from_record(value: &serde_json::Value, id: &str, path: &str) -> Option<String> {
    value[id]
        .as_str()
        .filter(|pin| valid(pin))
        .map(str::to_owned)
        .or_else(|| {
            value[path]
                .as_str()
                .and_then(|path| read(Path::new(path)).ok())
        })
}

pub(super) fn valid(id: &str) -> bool {
    id.len() == 64
        && id
            .bytes()
            .all(|byte| byte.is_ascii_digit() || (b'a'..=b'f').contains(&byte))
}

/// Decode a public board-key pin stored by the legacy client registry.
pub(super) fn public_pin(value: &serde_json::Value) -> Option<String> {
    let bytes: Vec<u8> = value
        .as_array()?
        .iter()
        .map(|byte| u8::try_from(byte.as_u64()?).ok())
        .collect::<Option<_>>()?;
    (bytes.len() == 32).then(|| bytes.iter().map(|byte| format!("{byte:02x}")).collect())
}

pub(super) fn same(left: &Path, right: &Path) -> bool {
    read(left)
        .ok()
        .zip(read(right).ok())
        .is_some_and(|(left, right)| left == right)
}

#[cfg(test)]
pub(super) fn test_credential(config: &Path) {
    use nix::fcntl::OFlag;
    use std::io::Write;
    let board = Config::read(Some(config.to_owned())).unwrap().board;
    let root = super::config::private_directory(&board.state).unwrap();
    if root
        .open_file(malak_core::OwnerCredential::FILE_NAME, OFlag::O_RDONLY)
        .is_ok()
    {
        return;
    }
    let mut pin = [0; 32];
    getrandom::fill(&mut pin).unwrap();
    let mut encoded = minicbor::Encoder::new(Vec::new());
    encoded
        .array(4)
        .unwrap()
        .u8(1)
        .unwrap()
        .str(&format!("unix:{}/o/s", board.socket_folder.display()))
        .unwrap()
        .bytes(&pin)
        .unwrap()
        .bytes(&[7; 32])
        .unwrap();
    root.open_file(
        malak_core::OwnerCredential::FILE_NAME,
        OFlag::O_WRONLY | OFlag::O_CREAT,
    )
    .unwrap()
    .write_all(&encoded.into_writer())
    .unwrap();
}

#[cfg(test)]
pub(super) fn test_config(root: &Path) -> std::path::PathBuf {
    let config = root.join("board.toml");
    if !config.exists() {
        std::fs::write(
            &config,
            format!(
                "[board]\nstate = {:?}\nsocket_folder = {:?}\n",
                root.join("state"),
                root.join("sockets")
            ),
        )
        .unwrap();
    }
    test_credential(&config);
    config
}
