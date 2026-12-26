//! Descriptor-relative creation, no-follow reads and directory sync.
use super::{expected_files, Report};
use crate::authoring_io::{directory, error, read_at, recheck_directory, same, DIR_FLAGS};
use rustix::fs::{self as unix, AtFlags, Mode, OFlags};
use std::{
    collections::BTreeSet,
    ffi::OsStr,
    fs::{self, File},
    io::Write,
    path::Path,
};
fn absent(parent: &File, name: &OsStr) -> Result<(), String> {
    match unix::statat(parent, name, AtFlags::SYMLINK_NOFOLLOW) {
        Err(rustix::io::Errno::NOENT) => Ok(()),
        Ok(_) => Err("output already exists; choose a new directory".into()),
        Err(e) => Err(error(e)),
    }
}
pub(in super::super) fn preflight(output: &Path) -> Result<(), String> {
    let p = output.parent().ok_or("output parent missing")?;
    let fd = directory(p)?;
    absent(&fd, output.file_name().ok_or("output filename missing")?)?;
    recheck_directory(p, &fd)
}
pub(super) fn publish_with(
    output: &Path,
    files: &[(String, Vec<u8>)],
    mut checkpoint: impl FnMut(&str, usize, &Path) -> Result<(), String>,
) -> Result<Report, String> {
    let expected = expected_files(files)?;
    let parent_path = output.parent().ok_or("output parent missing")?;
    let name = output.file_name().ok_or("output filename missing")?;
    let parent = directory(parent_path)?;
    absent(&parent, name)?;
    checkpoint("before-create", 0, output)?;
    recheck_directory(parent_path, &parent)?;
    unix::mkdirat(
        &parent,
        name,
        Mode::RUSR | Mode::WUSR | Mode::XUSR | Mode::RGRP | Mode::XGRP | Mode::ROTH | Mode::XOTH,
    )
    .map_err(error)?;
    let result = (|| -> Result<File, String> {
        let dir = File::from(unix::openat(&parent, name, DIR_FLAGS, Mode::empty()).map_err(error)?);
        for (index, (file, bytes)) in files.iter().enumerate() {
            let mut out = File::from(
                unix::openat(
                    &dir,
                    file.as_str(),
                    OFlags::WRONLY
                        | OFlags::CREATE
                        | OFlags::EXCL
                        | OFlags::NOFOLLOW
                        | OFlags::CLOEXEC,
                    Mode::RUSR | Mode::WUSR | Mode::RGRP | Mode::ROTH,
                )
                .map_err(error)?,
            );
            out.write_all(bytes).map_err(error)?;
            out.sync_all().map_err(error)?;
            checkpoint("file-written", index, output)?;
        }
        checkpoint("before-verify", 0, output)?;
        recheck_directory(parent_path, &parent)?;
        let current =
            File::from(unix::openat(&parent, name, DIR_FLAGS, Mode::empty()).map_err(error)?);
        if !same(
            &current.metadata().map_err(error)?,
            &dir.metadata().map_err(error)?,
        ) {
            return Err("output directory identity changed".into());
        }
        // Trusted/quiescent ancestry is required, but even an injected foreign name
        // is not deleted or accepted as this bank's completed file inventory.
        let observed: BTreeSet<_> = fs::read_dir(output)
            .map_err(error)?
            .map(|entry| entry.map(|e| e.file_name()))
            .collect::<Result<_, _>>()
            .map_err(error)?;
        let expected_os: BTreeSet<_> = expected.iter().map(std::ffi::OsString::from).collect();
        if observed != expected_os {
            return Err("output file inventory changed".into());
        }
        for (file, bytes) in files {
            if read_at(&dir, OsStr::new(file), bytes.len())? != *bytes {
                return Err("output bytes changed".into());
            }
        }
        recheck_directory(output, &dir)?;
        Ok(dir)
    })();
    let dir=match result{Ok(v)=>v,Err(e)=>return Err(format!("{e}; claimed partial output may remain: inspect manually, no retry/overwrite; no files were removed"))};
    // All twelve bytes are verified. A later sync error cannot promise absence.
    let sync = (|| -> Result<(), String> {
        checkpoint("before-directory-sync", 0, output)?;
        dir.sync_all().map_err(error)?;
        checkpoint("before-parent-sync", 0, output)?;
        parent.sync_all().map_err(error)
    })();
    Ok(Report {
        output: output.to_owned(),
        durability_warning: sync.err(),
    })
}
