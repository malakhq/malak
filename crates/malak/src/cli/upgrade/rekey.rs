//! Carry the exact public reach through executable replacement without argv growth.

use crate::cli::{board_list, config, credentials::UpgradePlan, managed_seats, participant};
use malak::Error;
use sha2::{Digest, Sha256};
use std::path::{Path, PathBuf};

pub(super) const PROBE: &str = "malak upgrade continuation 3 rekey";
const PREFIX: &str = ".rekey-plan-";

pub(super) struct Handoff {
    pub path: PathBuf,
    pub digest: String,
}

impl Handoff {
    pub fn save(plan: &UpgradePlan) -> Result<Self, Error> {
        let root = board_list::directory()?.join("launches");
        let directory = config::private_directory(&root)?;
        directory
            .child_or_create("caller-permits".as_ref())
            .map_err(config::io_error)?;
        let path = root
            .join("caller-permits")
            .join(format!("{PREFIX}{}.json", participant::random_id()?));
        let digest = digest(plan)?;
        managed_seats::write(&path, plan)?;
        Ok(Self { path, digest })
    }
}

impl Drop for Handoff {
    fn drop(&mut self) {
        let _ = remove(&self.path);
    }
}

pub(super) fn load(path: &Path, expected: &str) -> Result<UpgradePlan, Error> {
    let root = board_list::directory()?.join("launches/caller-permits");
    if path.parent() != Some(root.as_path())
        || !path
            .file_name()
            .and_then(|name| name.to_str())
            .is_some_and(manages_file)
    {
        return Err(Error::refused(
            "upgrade credential plan is outside its private handoff directory",
        ));
    }
    let plan: UpgradePlan = managed_seats::read(path)?
        .ok_or_else(|| Error::refused("upgrade credential plan is missing"))?;
    if digest(&plan)? != expected {
        return Err(Error::refused(
            "upgrade credential plan changed after confirmation",
        ));
    }
    Ok(plan)
}

pub(super) fn remove(path: &Path) -> Result<(), Error> {
    let (parent, name) = malak_fs::trusted_parent(path, nix::unistd::geteuid().as_raw())
        .map_err(config::io_error)?;
    match parent.remove(
        name.to_str()
            .ok_or_else(|| Error::refused("invalid handoff filename"))?,
    ) {
        Ok(()) => parent.sync().map_err(config::io_error),
        Err(error) if error.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(error) => Err(config::io_error(error)),
    }
}

fn digest(plan: &UpgradePlan) -> Result<String, Error> {
    Ok(
        Sha256::digest(serde_json::to_vec(plan).map_err(|error| config::io_error(error.into()))?)
            .iter()
            .map(|byte| format!("{byte:02x}"))
            .collect(),
    )
}

pub(in crate::cli) fn manages_file(name: &str) -> bool {
    name.strip_prefix(PREFIX)
        .and_then(|name| name.strip_suffix(".json"))
        .is_some_and(|id| id.len() == 32 && id.bytes().all(|byte| byte.is_ascii_hexdigit()))
}
