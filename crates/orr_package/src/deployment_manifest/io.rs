//! Bounded no-follow records, never executable provenance or deployment.
use crate::authoring_io::{directory, error, read_at, recheck_directory};
use std::path::{Component, Path, PathBuf};
const MAX_BINARY: u64 = 512 * 1024 * 1024;
#[cfg(target_os = "linux")]
#[path = "io/linux.rs"]
mod platform;
#[cfg(windows)]
#[path = "io/windows.rs"]
mod platform;
pub(super) use platform::binary_hash;
use platform::write_with;
pub(super) fn absolute(path: &Path) -> Result<PathBuf, String> {
    if path.as_os_str().is_empty() {
        return Err("empty path".into());
    }
    let p = if path.is_absolute() {
        path.to_owned()
    } else {
        std::env::current_dir().map_err(error)?.join(path)
    };
    if p.as_os_str().as_encoded_bytes().len() > 4096
        || p.components().count() > 128
        || p.components().any(|c| matches!(c, Component::ParentDir))
        || p.as_os_str().as_encoded_bytes().contains(&0)
    {
        return Err("path exceeds bounds or contains traversal/NUL".into());
    }
    Ok(p)
}
pub(super) fn manifest(path: &Path) -> Result<Vec<u8>, String> {
    let p = absolute(path)?;
    let root = p.parent().ok_or("missing parent")?;
    let fd = directory(root)?;
    let bytes = read_at(&fd, p.file_name().ok_or("missing filename")?, 1024 * 1024)?;
    recheck_directory(root, &fd)?;
    Ok(bytes)
}
pub(super) fn write_new(path: &Path, bytes: &[u8]) -> Result<Option<String>, String> {
    write_with(path, bytes, |_| Ok(()))
}
#[cfg(test)]
mod tests {
    use super::*;
    use std::fs::File;
    #[test]
    fn exclusive_and_partial_failures_preserve_output() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("out");
        let e = write_with(&p, b"full", |phase| {
            if phase == "after-write" {
                Err("injected".into())
            } else {
                Ok(())
            }
        })
        .unwrap_err();
        assert!(e.contains("partial output"));
        assert_eq!(std::fs::read(&p).unwrap(), b"full");
        assert!(write_new(&p, b"replace").is_err());
        assert_eq!(std::fs::read(&p).unwrap(), b"full");
    }
    #[test]
    fn completed_sync_failure_warns_not_absence() {
        for phase in ["before-file-sync", "before-parent-sync"] {
            let t = tempfile::tempdir().unwrap();
            let p = t.path().join("out");
            let warning = write_with(&p, b"verified", |p| {
                if p == phase {
                    Err("injectedsync".into())
                } else {
                    Ok(())
                }
            })
            .unwrap();
            assert!(warning.is_some());
            assert_eq!(std::fs::read(&p).unwrap(), b"verified");
        }
    }
    #[test]
    fn binary_streaming_and_sparse_limit() {
        let t = tempfile::tempdir().unwrap();
        let p = t.path().join("binary");
        std::fs::write(&p, b"abc").unwrap();
        assert_eq!(
            binary_hash(&p).unwrap(),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        File::create(&p).unwrap().set_len(MAX_BINARY + 1).unwrap();
        assert!(binary_hash(&p).is_err());
    }
}
