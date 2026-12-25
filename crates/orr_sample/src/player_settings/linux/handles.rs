//! The writer lock and the staged files of one commit.
use super::files::{same_file, stat_regular, FILE_FLAGS};
use crate::player_settings::{snapshot::error, LOCK_NAME};
use rustix::fs::{self, AtFlags, FlockOperation, Mode, OFlags};
use std::{
    fs::File,
    sync::atomic::{AtomicU64, Ordering},
};

static NEXT_STAGE: AtomicU64 = AtomicU64::new(0);

// Closing one descriptor is insufficient if an unrelated process launch
// inherited the same open file description before exec. Keep ownership
// private and explicitly release this commit's lock when its scope ends.
pub(super) struct SettingsLock {
    pub(super) file: File,
}

impl Drop for SettingsLock {
    fn drop(&mut self) {
        // Best effort, like File's close: never panic during unwinding or
        // change an already determined publication/durability outcome.
        // The owned File still closes normally if unlocking fails.
        let _ = fs::flock(&self.file, FlockOperation::Unlock);
    }
}

pub(super) fn lock(directory: &File) -> Result<SettingsLock, String> {
    let old = stat_regular(directory, LOCK_NAME)?;
    if old.as_ref().is_some_and(|stat| stat.st_mode & 0o200 == 0) {
        return Err("settings lock is read-only".into());
    }
    let flags = if old.is_some() {
        OFlags::RDWR | FILE_FLAGS
    } else {
        OFlags::RDWR | OFlags::CREATE | OFlags::EXCL | FILE_FLAGS
    };
    let fd = match fs::openat(directory, LOCK_NAME, flags, Mode::RUSR | Mode::WUSR) {
        Ok(fd) => fd,
        // Another cooperating writer may have created the stable lock.
        Err(rustix::io::Errno::EXIST) if old.is_none() => fs::openat(
            directory,
            LOCK_NAME,
            OFlags::RDWR | FILE_FLAGS,
            Mode::empty(),
        )
        .map_err(error)?,
        Err(failure) => return Err(error(failure)),
    };
    let file = File::from(fd);
    let Some(named) = stat_regular(directory, LOCK_NAME)? else {
        return Err("settings lock disappeared".into());
    };
    if !same_file(&named, &fs::fstat(&file).map_err(error)?) {
        return Err("settings lock changed while opening".into());
    }
    fs::flock(&file, FlockOperation::NonBlockingLockExclusive)
        .map_err(|failure| format!("settings are locked or locking is unavailable: {failure}"))?;
    // Never remove or replace this inode, including on failure.
    Ok(SettingsLock { file })
}

pub(super) struct Stage<'a> {
    directory: &'a File,
    name: String,
    pub(super) file: File,
}
impl Drop for Stage<'_> {
    fn drop(&mut self) {
        let _ = fs::unlinkat(self.directory, self.name.as_str(), AtFlags::empty());
    }
}
impl<'a> Stage<'a> {
    pub(super) fn create(directory: &'a File) -> Result<Self, String> {
        for _ in 0..64 {
            let counter = NEXT_STAGE.fetch_add(1, Ordering::Relaxed);
            let name = format!(".settings-stage-{}-{counter}", std::process::id());
            match fs::openat(
                directory,
                name.as_str(),
                OFlags::WRONLY | OFlags::CREATE | OFlags::EXCL | FILE_FLAGS,
                Mode::RUSR | Mode::WUSR,
            ) {
                Ok(fd) => {
                    return Ok(Self {
                        directory,
                        name,
                        file: File::from(fd),
                    });
                }
                Err(rustix::io::Errno::EXIST) => (),
                Err(failure) => return Err(error(failure)),
            }
        }
        Err("could not allocate a unique settings stage".into())
    }
    pub(super) fn publish(&self, name: &str) -> Result<(), String> {
        fs::renameat(self.directory, self.name.as_str(), self.directory, name).map_err(error)
    }
}
