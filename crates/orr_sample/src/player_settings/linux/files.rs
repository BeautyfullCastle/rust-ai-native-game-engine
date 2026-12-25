//! Descriptor-relative, no-follow access to the settings directory and its files.
use crate::player_settings::{
    snapshot::{decode, error, Snapshot},
    validate_directory_path, SettingsPaths, MAX_SETTINGS_BYTES,
};
use rustix::fs::{self, AtFlags, FileType, Mode, OFlags};
use std::{fs::File, io::Read, os::unix::fs::MetadataExt, path::Component};

const DIRECTORY_FLAGS: OFlags = OFlags::RDONLY
    .union(OFlags::DIRECTORY)
    .union(OFlags::NOFOLLOW)
    .union(OFlags::CLOEXEC);
pub(super) const FILE_FLAGS: OFlags = OFlags::NOFOLLOW
    .union(OFlags::NONBLOCK)
    .union(OFlags::CLOEXEC);

/// Every component is opened relative to its verified parent. Missing reads
/// return None without creating even a lock file. mkdir is commit-only.
pub(super) fn open_directory(paths: &SettingsPaths, create: bool) -> Result<Option<File>, String> {
    validate_directory_path(paths.directory())?;
    let mut directory = File::from(fs::open("/", DIRECTORY_FLAGS, Mode::empty()).map_err(error)?);
    for part in paths.directory().components() {
        let Component::Normal(name) = part else {
            continue;
        };
        let next = match fs::openat(&directory, name, DIRECTORY_FLAGS, Mode::empty()) {
            Ok(next) => next,
            Err(rustix::io::Errno::NOENT) if !create => return Ok(None),
            Err(rustix::io::Errno::NOENT) => {
                if directory.metadata().map_err(error)?.mode() & 0o222 == 0 {
                    return Err("settings parent directory is read-only".into());
                }
                match fs::mkdirat(&directory, name, Mode::RUSR | Mode::WUSR | Mode::XUSR) {
                    Ok(()) => directory.sync_all().map_err(error)?,
                    Err(rustix::io::Errno::EXIST) => (),
                    Err(failure) => return Err(error(failure)),
                }
                fs::openat(&directory, name, DIRECTORY_FLAGS, Mode::empty()).map_err(error)?
            }
            Err(failure) => {
                return Err(format!(
                    "unsafe or unavailable settings directory: {failure}"
                ));
            }
        };
        directory = File::from(next);
    }
    let metadata = directory.metadata().map_err(error)?;
    if metadata.uid() != rustix::process::geteuid().as_raw() || metadata.mode() & 0o022 != 0 {
        return Err(
            "settings directory must be owned by this user and not writable by other users".into(),
        );
    }
    if create && metadata.mode() & 0o200 == 0 {
        return Err("settings directory is read-only".into());
    }
    Ok(Some(directory))
}

pub(super) fn stat_regular(directory: &File, name: &str) -> Result<Option<fs::Stat>, String> {
    let stat = match fs::statat(directory, name, AtFlags::SYMLINK_NOFOLLOW) {
        Ok(stat) => stat,
        Err(rustix::io::Errno::NOENT) => return Ok(None),
        Err(failure) => return Err(error(failure)),
    };
    if FileType::from_raw_mode(stat.st_mode) != FileType::RegularFile
        || stat.st_nlink != 1
        || stat.st_uid != rustix::process::geteuid().as_raw()
    {
        return Err(format!(
            "{name} must be a user-owned regular file without links"
        ));
    }
    Ok(Some(stat))
}

pub(super) fn same_file(a: &fs::Stat, b: &fs::Stat) -> bool {
    a.st_dev == b.st_dev && a.st_ino == b.st_ino
}

pub(super) fn same_identity(a: Option<&fs::Stat>, b: Option<&fs::Stat>) -> bool {
    match (a, b) {
        (None, None) => true,
        (Some(a), Some(b)) => {
            same_file(a, b)
                && a.st_mode == b.st_mode
                && a.st_nlink == b.st_nlink
                && a.st_size == b.st_size
                && a.st_mtime == b.st_mtime
                && a.st_mtime_nsec == b.st_mtime_nsec
                && a.st_ctime == b.st_ctime
                && a.st_ctime_nsec == b.st_ctime_nsec
        }
        _ => false,
    }
}

pub(super) fn read_snapshot(directory: &File, name: &str) -> Result<Snapshot, String> {
    let Some(before) = stat_regular(directory, name)? else {
        return Ok(Snapshot::Missing);
    };
    if before.st_size < 0 || before.st_size as u64 > MAX_SETTINGS_BYTES as u64 {
        return Ok(Snapshot::Unsupported(format!(
            "{name} exceeds {MAX_SETTINGS_BYTES} bytes; preserved read-only"
        )));
    }
    let file = File::from(
        fs::openat(directory, name, OFlags::RDONLY | FILE_FLAGS, Mode::empty()).map_err(error)?,
    );
    let opened = fs::fstat(&file).map_err(error)?;
    if !same_file(&before, &opened)
        || FileType::from_raw_mode(opened.st_mode) != FileType::RegularFile
        || opened.st_nlink != 1
    {
        return Err(format!("{name} changed while opening"));
    }
    let mut bytes = Vec::new();
    (&file)
        .take((MAX_SETTINGS_BYTES + 1) as u64)
        .read_to_end(&mut bytes)
        .map_err(error)?;
    if bytes.len() > MAX_SETTINGS_BYTES {
        return Ok(Snapshot::Unsupported(format!(
            "{name} exceeds {MAX_SETTINGS_BYTES} bytes; preserved read-only"
        )));
    }
    let after = fs::fstat(&file).map_err(error)?;
    if before.st_size != after.st_size
        || before.st_mtime != after.st_mtime
        || before.st_mtime_nsec != after.st_mtime_nsec
        || before.st_ctime != after.st_ctime
        || before.st_ctime_nsec != after.st_ctime_nsec
    {
        return Err(format!("{name} changed while reading"));
    }
    Ok(decode(bytes))
}
