//! The `licenses` folder of mesh and hazard bundles. Their manifests bind it, so a bundle without it is refused.
use super::{digest, read_bounded, valid_digest, write_new_file};
pub(crate) use crate::player_notices::FOLDER;
use crate::player_notices::{complete, files, MAX_BYTES};
use serde::{Deserialize, Serialize};
use std::{collections::BTreeSet, fs, path::Path};

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(crate) struct Notice {
    name: String,
    bytes: u64,
    sha256: String,
}

/// Writes the notices of this build to a bundle that is being put together and returns their manifest records.
pub(crate) fn write(root: &Path) -> Result<Vec<Notice>, String> {
    fs::create_dir(root.join(FOLDER)).map_err(|error| format!("create license folder: {error}"))?;
    files()
        .map(|(name, bytes)| {
            write_new_file(&root.join(name), bytes)?;
            Ok(Notice { name: name.to_owned(), bytes: bytes.len() as u64, sha256: digest(bytes) })
        })
        .collect()
}

/// Checks that the `licenses` folder holds exactly the files of `notices`. The caller checks that it is a real folder.
pub(crate) fn verify(root: &Path, notices: &[Notice]) -> Result<(), String> {
    let valid = |notice: &Notice| (1..=MAX_BYTES as u64).contains(&notice.bytes) && valid_digest(&notice.sha256);
    if !complete(notices.iter().map(|notice| notice.name.as_str())) || !notices.iter().all(valid) {
        return Err("bundle manifest does not list its license notices".into());
    }
    let expected: BTreeSet<_> = notices.iter().map(|notice| root.join(&notice.name)).collect();
    let mut found = 0;
    for entry in fs::read_dir(root.join(FOLDER)).map_err(|error| format!("read license folder: {error}"))? {
        let entry = entry.map_err(|error| format!("read license folder: {error}"))?;
        if !expected.contains(&entry.path()) {
            return Err("bundle license folder contains an unexpected entry".into());
        }
        found += 1;
    }
    if found != expected.len() {
        return Err("bundle license folder lacks a file".into());
    }
    for notice in notices {
        let bytes = read_bounded(&root.join(&notice.name), MAX_BYTES as u64, "bundle license notice")?;
        if bytes.len() as u64 != notice.bytes || digest(&bytes) != notice.sha256 {
            return Err("bundle license notice does not match the bundle manifest".into());
        }
    }
    Ok(())
}
