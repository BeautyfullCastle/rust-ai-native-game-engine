//! Path-based creation that refuses reparse points. Windows has no directory sync.
use super::{expected_files, Report};
use crate::authoring_io::{
    absent, directory, error, open_child, read_at, recheck_directory, same_directory, write_new,
};
use std::{
    collections::BTreeSet,
    ffi::{OsStr, OsString},
    fs,
    path::Path,
};

pub(in super::super) fn preflight(output: &Path) -> Result<(), String> {
    let p = output.parent().ok_or("output parent missing")?;
    let fd = directory(p)?;
    let name = output.file_name().ok_or("output filename missing")?;
    let text = name.to_str().ok_or("output filename must be Unicode")?;
    // `:` names an alternate stream and Win32 drops trailing dots and spaces.
    if text.contains(':') || text.ends_with(['.', ' ']) {
        return Err("output filename is not a plain Windows folder name".into());
    }
    absent(&fd, name)?;
    recheck_directory(p, &fd)
}
pub(super) fn publish_with(
    output: &Path,
    files: &[(String, Vec<u8>)],
    mut checkpoint: impl FnMut(&str, usize, &Path) -> Result<(), String>,
) -> Result<Report, String> {
    let expected = expected_files(files)?;
    preflight(output)?;
    let parent_path = output.parent().ok_or("output parent missing")?;
    let name = output
        .file_name()
        .and_then(OsStr::to_str)
        .ok_or("output filename missing")?;
    let parent = directory(parent_path)?;
    checkpoint("before-create", 0, output)?;
    recheck_directory(parent_path, &parent)?;
    fs::create_dir(output).map_err(error)?;
    let result = (|| -> Result<(), String> {
        let dir = open_child(&parent, name)?;
        for (index, (file, bytes)) in files.iter().enumerate() {
            write_new(&dir, file, bytes)?;
            checkpoint("file-written", index, output)?;
        }
        checkpoint("before-verify", 0, output)?;
        recheck_directory(parent_path, &parent)?;
        if !same_directory(&open_child(&parent, name)?, &dir)? {
            return Err("output directory identity changed".into());
        }
        let observed: BTreeSet<_> = fs::read_dir(output)
            .map_err(error)?
            .map(|entry| entry.map(|e| e.file_name()))
            .collect::<Result<_, _>>()
            .map_err(error)?;
        let expected_os: BTreeSet<_> = expected.iter().map(OsString::from).collect();
        if observed != expected_os {
            return Err("output file inventory changed".into());
        }
        for (file, bytes) in files {
            if read_at(&dir, OsStr::new(file), bytes.len())? != *bytes {
                return Err("output bytes changed".into());
            }
        }
        recheck_directory(output, &dir)
    })();
    if let Err(e) = result {
        return Err(format!("{e}; claimed partial output may remain: inspect manually, no retry/overwrite; no files were removed"));
    }
    // Only the injected checkpoints can fail here: each file was synced as it was written.
    let sync = (|| -> Result<(), String> {
        checkpoint("before-directory-sync", 0, output)?;
        checkpoint("before-parent-sync", 0, output)
    })();
    Ok(Report {
        output: output.to_owned(),
        durability_warning: sync.err(),
    })
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn junction_parents_stream_names_and_existing_folders_are_refused() {
        let t = tempfile::tempdir().unwrap();
        let real = t.path().join("real folder");
        fs::create_dir(&real).unwrap();
        let link = t.path().join("link");
        let made = std::process::Command::new("cmd")
            .args(["/C", "mklink", "/J"])
            .arg(&link)
            .arg(&real)
            .output()
            .unwrap();
        assert!(made.status.success(), "{made:?}");
        assert!(preflight(&real.join("bank")).is_ok());
        assert!(preflight(&link.join("bank")).is_err());
        assert!(preflight(&link).is_err());
        assert!(preflight(&real).is_err());
        assert!(preflight(&real.join("bank:stream")).is_err());
        assert!(preflight(&real.join("bank.")).is_err());
        assert_eq!(fs::read_dir(&real).unwrap().count(), 0);
    }
}
