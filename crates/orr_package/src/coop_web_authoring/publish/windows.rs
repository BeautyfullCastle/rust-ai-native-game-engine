//! Windows sibling stage and hard-link no-replace publication. Windows has no directory sync.
use super::super::absolute;
use super::SERIAL;
use crate::authoring_io::{absent, directory, error, read_at, recheck_directory};
use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::Path,
    sync::atomic::Ordering,
};

pub(in super::super) fn preflight(path: &Path) -> Result<(), String> {
    let path = absolute(path)?;
    let name = path.file_name().ok_or("output filename missing")?;
    // `:` names an alternate stream and Win32 drops trailing dots and spaces.
    let text = name.to_str().ok_or("output filename must be Unicode")?;
    if text.contains(':') || text.ends_with(['.', ' ']) {
        return Err("output filename is not a plain Windows file name".into());
    }
    let parent = directory(path.parent().ok_or("output parent missing")?)?;
    absent(&parent, name)
}
pub(super) fn write_bounded(
    path: &Path,
    bytes: &[u8],
    max: usize,
    mut checkpoint: impl FnMut(&str, &Path) -> Result<(), String>,
) -> Result<Option<String>, String> {
    if bytes.len() > max {
        return Err("manifest exceeds64KiB".into());
    }
    let path = absolute(path)?;
    let root = path.parent().ok_or("output parent missing")?;
    let parent = directory(root)?;
    preflight(&path)?;
    let mut allocated = None;
    for _ in 0..128 {
        let name = format!(
            ".orr-web-animation-{}-{}.tmp",
            std::process::id(),
            SERIAL.fetch_add(1, Ordering::Relaxed)
        );
        match OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(root.join(&name))
        {
            Ok(file) => {
                allocated = Some((name, file));
                break;
            }
            Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
            Err(e) => return Err(error(e)),
        }
    }
    let (name, mut file) = allocated.ok_or("unable to claim private output sibling")?;
    let stage = root.join(&name);
    let mut published = false;
    let result = (|| -> Result<(), String> {
        file.write_all(bytes).map_err(error)?;
        file.sync_all().map_err(error)?;
        checkpoint("before-link", &stage)?;
        recheck_directory(root, &parent)?;
        if !orr_fsid::same_file(&stage, &file).map_err(error)? {
            return Err("staged identity changed".into());
        }
        if read_at(&parent, name.as_ref(), max)? != bytes {
            return Err("staged bytes changed".into());
        }
        fs::hard_link(&stage, &path).map_err(error)?;
        published = true;
        checkpoint("after-link", &path)?;
        if !orr_fsid::same_file(&path, &file).map_err(error)? {
            return Err("published identity changed".into());
        }
        if !orr_fsid::same_file(&stage, &file).map_err(error)? {
            return Err("sibling identity changed; retained".into());
        }
        fs::remove_file(&stage).map_err(error)?;
        recheck_directory(root, &parent)?;
        Ok(())
    })();
    match result {
        Ok(()) => Ok(None),
        Err(e) if published => Ok(Some(format!(
            "published; durability or cleanup uncertain: {e}; inspect {}",
            stage.display()
        ))),
        Err(e) => Err(format!(
            "{e}; unpublished sibling retained at {}; no automatic deletion",
            stage.display()
        )),
    }
}
