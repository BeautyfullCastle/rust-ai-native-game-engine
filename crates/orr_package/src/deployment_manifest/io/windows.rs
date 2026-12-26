//! Path-based hashing and exclusive creation that refuse reparse points. No directory sync.
use super::{absolute, MAX_BINARY};
use crate::authoring_io::{directory, error, read_at, recheck_directory};
use sha2::{Digest, Sha256};
use std::{
    fs::OpenOptions,
    io::{Read, Write},
    os::windows::fs::MetadataExt,
    path::Path,
};

pub(in super::super) fn binary_hash(path: &Path) -> Result<String, String> {
    let p = absolute(path)?;
    let root = p.parent().ok_or("missing binary parent")?;
    let parent = directory(root)?;
    let mut file = orr_fsid::open_file(&p).map_err(error)?;
    let before = file.metadata().map_err(error)?;
    if before.len() > MAX_BINARY {
        return Err("binary provenance requires a regular file <=512 MiB".into());
    }
    let mut hasher = Sha256::new();
    let mut buffer = vec![0; 1024 * 1024];
    let mut count = 0u64;
    loop {
        let n = file.read(&mut buffer).map_err(error)?;
        if n == 0 {
            break;
        }
        count += n as u64;
        if count > MAX_BINARY {
            return Err("binary grew beyond512MiB".into());
        }
        hasher.update(&buffer[..n]);
    }
    let after = file.metadata().map_err(error)?;
    if count != before.len()
        || after.len() != before.len()
        || after.last_write_time() != before.last_write_time()
        || after.creation_time() != before.creation_time()
        || !orr_fsid::same_file(&p, &file).map_err(error)?
    {
        return Err("binary changed during provenance hash".into());
    }
    recheck_directory(root, &parent)?;
    Ok(hasher
        .finalize()
        .iter()
        .map(|b| format!("{b:02x}"))
        .collect())
}
pub(super) fn write_with(
    path: &Path,
    bytes: &[u8],
    mut checkpoint: impl FnMut(&str) -> Result<(), String>,
) -> Result<Option<String>, String> {
    if bytes.len() > 1024 * 1024 {
        return Err("manifest exceeds1MiB".into());
    }
    let p = absolute(path)?;
    let root = p.parent().ok_or("missing output parent")?;
    let name = p.file_name().ok_or("missing output filename")?;
    // `:` names an alternate stream and Win32 drops trailing dots and spaces.
    let text = name.to_str().ok_or("output filename must be Unicode")?;
    if text.contains(':') || text.ends_with(['.', ' ']) {
        return Err("output filename is not a plain Windows file name".into());
    }
    let parent = directory(root)?;
    recheck_directory(root, &parent)?;
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(&p)
        .map_err(error)?;
    let writing = (|| -> Result<(), String> {
        file.write_all(bytes).map_err(error)?;
        checkpoint("after-write")?;
        if !orr_fsid::same_file(&p, &file).map_err(error)? {
            return Err("output identity changed".into());
        }
        if read_at(&parent, name, bytes.len())? != bytes {
            return Err("output bytes changed".into());
        }
        recheck_directory(root, &parent)
    })();
    if let Err(e) = writing {
        return Err(format!(
            "{e}; claimed partial output may remain; inspect manually, do not retry/remove blindly"
        ));
    }
    let sync = (|| -> Result<(), String> {
        checkpoint("before-file-sync")?;
        file.sync_all().map_err(error)?;
        checkpoint("before-parent-sync")
    })();
    Ok(sync.err())
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn junction_ancestors_streams_and_existing_outputs_are_refused() {
        let t = tempfile::tempdir().unwrap();
        let real = t.path().join("real folder");
        std::fs::create_dir(&real).unwrap();
        std::fs::write(real.join("game.exe"), b"abc").unwrap();
        let link = t.path().join("link");
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(&real)
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
        assert!(binary_hash(&real.join("game.exe")).is_ok());
        assert!(binary_hash(&link.join("game.exe")).is_err());
        assert!(binary_hash(&link).is_err());
        let none = |_: &str| Ok(());
        assert!(write_with(&link.join("m.json"), b"{}", none).is_err());
        assert!(write_with(&real.join("m.json:stream"), b"{}", none).is_err());
        assert!(write_with(&real.join("m.json."), b"{}", none).is_err());
        assert!(write_with(&real.join("game.exe"), b"{}", none).is_err());
        assert_eq!(std::fs::read(real.join("game.exe")).unwrap(), b"abc");
        assert_eq!(std::fs::read_dir(&real).unwrap().count(), 1);
    }
}
