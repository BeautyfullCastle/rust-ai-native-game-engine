//! The Linux transport: a stable nonblocking advisory lock and fd-relative,
//! no-follow operations.
mod files;
mod handles;

use super::snapshot::{backup_bytes, encode, error, loaded, Snapshot};
use super::*;
use files::{open_directory, read_snapshot, same_file, same_identity, stat_regular};
use handles::{lock, Stage};
use rustix::fs;
use std::{io::Write, os::unix::fs::MetadataExt};

pub(super) fn load(paths: &SettingsPaths) -> LoadedSettings {
    let directory = match open_directory(paths, false) {
        Ok(Some(directory)) => directory,
        Ok(None) => return loaded(&Snapshot::Missing, &Snapshot::Missing),
        Err(failure) => return LoadedSettings::read_only(failure),
    };
    let primary = match read_snapshot(&directory, PRIMARY_NAME) {
        Ok(primary) => primary,
        Err(failure) => return LoadedSettings::read_only(failure),
    };
    let backup = match read_snapshot(&directory, BACKUP_NAME) {
        Ok(backup) => backup,
        Err(failure) => {
            let mut result = loaded(&primary, &Snapshot::Missing);
            result.state = LoadState::ReadOnly;
            result.notice = Some(failure);
            return result;
        }
    };
    let mut result = loaded(&primary, &backup);
    for name in [PRIMARY_NAME, BACKUP_NAME, LOCK_NAME] {
        match stat_regular(&directory, name) {
            Ok(Some(stat)) if stat.st_mode & 0o200 == 0 => {
                result.state = LoadState::ReadOnly;
                result.notice = Some(format!("{name} is read-only; loaded values remain active"));
            }
            Err(failure) => {
                result.state = LoadState::ReadOnly;
                result.notice = Some(failure);
            }
            _ => (),
        }
    }
    if directory
        .metadata()
        .is_ok_and(|metadata| metadata.mode() & 0o200 == 0)
    {
        result.state = LoadState::ReadOnly;
        result.notice = Some("settings directory is read-only; loaded values remain active".into());
    }
    result
}

pub(super) fn commit(
    paths: &SettingsPaths,
    settings: &PlayerSettingsV1,
    mut checkpoint: impl FnMut(&str) -> Result<(), String>,
) -> CommitOutcome {
    let mut published = false;
    let result = (|| -> Result<(), String> {
        let bytes = encode(settings)?;
        let directory = open_directory(paths, true)?.ok_or("settings directory missing")?;
        let _lock = lock(&directory)?;
        for name in [PRIMARY_NAME, BACKUP_NAME] {
            if stat_regular(&directory, name)?.is_some_and(|stat| stat.st_mode & 0o200 == 0) {
                return Err(format!("{name} is read-only"));
            }
        }
        let primary = read_snapshot(&directory, PRIMARY_NAME)?;
        let backup = read_snapshot(&directory, BACKUP_NAME)?;
        let primary_identity = stat_regular(&directory, PRIMARY_NAME)?;
        let backup_identity = stat_regular(&directory, BACKUP_NAME)?;
        let state = loaded(&primary, &backup);
        if !state.writable() {
            return Err(state
                .notice
                .unwrap_or_else(|| "settings are read-only".into()));
        }
        let backup_bytes = backup_bytes(&primary, &backup, &bytes);
        let mut primary_stage = Stage::create(&directory)?;
        checkpoint("primary-write")?;
        primary_stage.file.write_all(&bytes).map_err(error)?;
        checkpoint("primary-sync")?;
        primary_stage.file.sync_all().map_err(error)?;
        let backup_stage = if let Some(backup_bytes) = backup_bytes {
            let mut stage = Stage::create(&directory)?;
            checkpoint("backup-write")?;
            stage.file.write_all(backup_bytes).map_err(error)?;
            checkpoint("backup-sync")?;
            stage.file.sync_all().map_err(error)?;
            Some(stage)
        } else {
            None
        };
        checkpoint("before-publication")?;
        // Recheck all public names immediately before replacing anything.
        // fd-relative operations cannot follow a swapped ancestor symlink.
        let reopened = open_directory(paths, false)?
            .ok_or("settings directory disappeared before publication")?;
        if !same_file(
            &fs::fstat(&directory).map_err(error)?,
            &fs::fstat(&reopened).map_err(error)?,
        ) {
            return Err("settings directory changed before publication".into());
        }
        // A non-cooperating writer may ignore our lock while staging.
        // Re-read BOTH byte snapshots, including malformed bytes, so a
        // newly arrived future document is never silently downgraded.
        for (name, original, identity) in [
            (PRIMARY_NAME, &primary, &primary_identity),
            (BACKUP_NAME, &backup, &backup_identity),
        ] {
            if read_snapshot(&directory, name)? != *original
                || !same_identity(identity.as_ref(), stat_regular(&directory, name)?.as_ref())
            {
                return Err(format!(
                    "{name} changed during staging; settings were not published"
                ));
            }
        }
        let named_lock = stat_regular(&directory, LOCK_NAME)?
            .ok_or("settings lock disappeared before publication")?;
        if !same_file(&named_lock, &fs::fstat(&_lock.file).map_err(error)?) {
            return Err("settings lock changed before publication".into());
        }
        checkpoint("primary-rename")?;
        primary_stage.publish(PRIMARY_NAME)?;
        published = true;
        checkpoint("after-publication")?;
        if let Some(stage) = backup_stage {
            checkpoint("backup-rename")?;
            stage.publish(BACKUP_NAME)?;
        }
        checkpoint("directory-sync")?;
        directory.sync_all().map_err(error)?;
        Ok(())
    })();
    match (published, result) {
        (_, Ok(())) => CommitOutcome::Published,
        (false, Err(failure)) => CommitOutcome::NotPublished(failure),
        (true, Err(failure)) => CommitOutcome::PublishedDurabilityUncertain(format!(
            "settings were published, but backup/durability confirmation failed: {failure}; do not retry automatically"
        )),
    }
}
