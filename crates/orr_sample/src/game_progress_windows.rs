//! Windows transport of the guarded progress store. It keeps the Linux protocol:
//! read-only discovery, a stable lock that is never replaced, two byte-checked
//! copies (primary and backup), staged files and a publication that never follows a
//! link. Windows has no directory descriptors, so every step re-opens by path and
//! compares the file identity (`windows_store`). Locking is the
//! mandatory share mode of the lock file: a writer opens it with no sharing and a
//! reader opens it with read sharing only. The per-user data directory (by default
//! under `%LOCALAPPDATA%`) is protected by the access list it inherits; this store
//! does not read owners or access lists.
use super::shared::*;
use super::*;
use crate::windows_store::*;

const NOUN: &str = "progress";

/// Every existing component must be a plain directory. Missing ones are created
/// only when `create` is set (commit time). Nothing is created for a read.
fn open_directory(paths: &ProgressPaths, create: bool) -> Result<Option<PathBuf>, String> {
    validate_directory_path(paths.directory())?;
    open_plain_directory(paths.directory(), create, NOUN)
}

fn read_snapshot(
    directory: &Path,
    name: &str,
    codec: StoreCodec<'_>,
) -> Result<Snapshot, String> {
    Ok(match read_bounded(directory, name, MAX_PROGRESS_BYTES)? {
        Bounded::Missing => Snapshot::Missing,
        Bounded::TooLarge => Snapshot::Unsupported(format!(
            "{name} exceeds {MAX_PROGRESS_BYTES} bytes; preserved read-only"
        )),
        Bounded::Bytes(bytes) => decode(bytes, codec),
    })
}

pub(super) fn load(paths: &ProgressPaths, key: &ProgressKey) -> Loaded {
    load_with_checkpoint(paths, key, || {})
}

pub(super) fn load_with_checkpoint(
    paths: &ProgressPaths,
    key: &ProgressKey,
    checkpoint: impl FnOnce(),
) -> Loaded {
    load_codec_with_checkpoint(paths, StoreCodec::Collect(key), checkpoint)
}

#[cfg(feature = "room-progress")]
pub(super) fn load_codec(paths: &ProgressPaths, codec: StoreCodec<'_>) -> Loaded {
    load_codec_with_checkpoint(paths, codec, || {})
}

pub(super) fn load_codec_with_checkpoint(
    paths: &ProgressPaths,
    codec: StoreCodec<'_>,
    checkpoint: impl FnOnce(),
) -> Loaded {
    if let Err(e) = codec.validate() {
        return Loaded::readonly(0, e);
    }
    let names = codec.names();
    let directory = match open_directory(paths, false) {
        Ok(Some(d)) => d,
        Ok(None) => return loaded(&Snapshot::Missing, &Snapshot::Missing),
        Err(e) => return Loaded::readonly(0, e),
    };
    // Reading cooperates with publication. Never create a lock or directory
    // merely to discover saved progress.
    let guard = match read_lock(&directory, names.lock, NOUN) {
        Ok(ReadLock::Busy) => {
            return Loaded::deferred("progress load deferred: another writer holds the lock");
        }
        Ok(guard) => guard,
        Err(e) => return Loaded::readonly(0, e),
    };
    checkpoint();
    let result = load_snapshots(&directory, codec);
    let named = match stat_regular(&directory, names.lock) {
        Ok(named) => named,
        Err(e) => return Loaded::readonly(0, e),
    };
    match guard {
        ReadLock::Missing if named.is_some() => {
            // The first writer creates its permanent lock before any publication.
            Loaded::deferred("progress load deferred: writer lock appeared during discovery")
        }
        ReadLock::Held(file) => match stat_file(&file) {
            Ok(opened) if named.as_ref().is_some_and(|s| same_file(s, &opened)) => result,
            Ok(_) => Loaded::readonly(0, "progress lock changed while loading"),
            Err(e) => Loaded::readonly(0, e),
        },
        ReadLock::Missing => result,
        ReadLock::Busy => unreachable!("busy load returned before reading"),
    }
}

fn load_snapshots(directory: &Path, codec: StoreCodec<'_>) -> Loaded {
    let names = codec.names();
    let primary = match read_snapshot(directory, names.primary, codec) {
        Ok(v) => v,
        Err(e) => return Loaded::readonly(0, e),
    };
    let backup = match read_snapshot(directory, names.backup, codec) {
        Ok(v) => v,
        Err(e) => return Loaded::readonly(loaded(&primary, &Snapshot::Missing).best, e),
    };
    let mut result = loaded(&primary, &backup);
    for name in [names.primary, names.backup, names.lock] {
        let failure = match stat_regular(directory, name) {
            Ok(Some(s)) if s.attributes & FILE_ATTRIBUTE_READONLY != 0 => {
                Some(format!("{name} is read-only"))
            }
            Err(e) => Some(e),
            _ => None,
        };
        if let Some(e) = failure {
            result = Loaded::readonly(result.best, e);
        }
    }
    result
}

pub(super) fn commit(
    paths: &ProgressPaths,
    key: &ProgressKey,
    candidate: u32,
    checkpoint: impl FnMut(&str) -> Result<(), String>,
) -> Result<(u32, CommitOutcome), String> {
    commit_codec(paths, StoreCodec::Collect(key), candidate, checkpoint)
}

pub(super) fn commit_codec(
    paths: &ProgressPaths,
    codec: StoreCodec<'_>,
    candidate: u32,
    mut checkpoint: impl FnMut(&str) -> Result<(), String>,
) -> Result<(u32, CommitOutcome), String> {
    codec.validate()?;
    codec.merge(0, candidate)?;
    let names = codec.names();
    let mut published = false;
    let mut committed_best = 0;
    let result = (|| -> Result<(), String> {
        let directory = open_directory(paths, true)?.ok_or("progress directory missing")?;
        let directory_identity = stat_directory(&directory, NOUN)?;
        let lock_file = lock(&directory, names.lock, NOUN)?;
        for name in [names.primary, names.backup] {
            if stat_regular(&directory, name)?
                .is_some_and(|stat| stat.attributes & FILE_ATTRIBUTE_READONLY != 0)
            {
                return Err(format!("{name} is read-only"));
            }
        }
        let primary = read_snapshot(&directory, names.primary, codec)?;
        let backup = read_snapshot(&directory, names.backup, codec)?;
        let primary_identity = stat_regular(&directory, names.primary)?;
        let backup_identity = stat_regular(&directory, names.backup)?;
        let state = loaded(&primary, &backup);
        if !matches!(state.write_state, WriteState::Ready) {
            return Err(state
                .notice
                .unwrap_or_else(|| "progress are read-only".into()));
        }
        committed_best = codec.merge(state.best, candidate)?;
        let mut bytes = codec.encode(committed_best)?;
        bytes.push(b'\n');
        if bytes.len() > MAX_PROGRESS_BYTES {
            return Err("serialized progress exceeds bounds".into());
        }
        // During recovery, preserve the known-good backup byte-for-byte.
        let backup_bytes = match (&primary, &backup) {
            (Snapshot::Valid { bytes, .. }, _) => Some(bytes.as_slice()),
            (_, Snapshot::Valid { .. }) => None,
            _ => Some(bytes.as_slice()),
        };
        let mut primary_stage = Stage::create(&directory, NOUN)?;
        checkpoint("primary-write")?;
        primary_stage.write_and_sync(&bytes, || checkpoint("primary-sync"))?;
        let backup_stage = if let Some(backup_bytes) = backup_bytes {
            let mut stage = Stage::create(&directory, NOUN)?;
            checkpoint("backup-write")?;
            stage.write_and_sync(backup_bytes, || checkpoint("backup-sync"))?;
            Some(stage)
        } else {
            None
        };
        checkpoint("before-publication")?;
        // Recheck every public name right before replacing anything.
        let reopened = open_directory(paths, false)?
            .ok_or("progress directory disappeared before publication")?;
        if !same_file(&directory_identity, &stat_directory(&reopened, NOUN)?) {
            return Err("progress directory changed before publication".into());
        }
        // A non-cooperating writer may ignore our lock while staging. Re-read both
        // byte snapshots so a newly arrived future document is never downgraded.
        for (name, original, identity) in [
            (names.primary, &primary, &primary_identity),
            (names.backup, &backup, &backup_identity),
        ] {
            if read_snapshot(&directory, name, codec)? != *original
                || !same_identity(identity.as_ref(), stat_regular(&directory, name)?.as_ref())
            {
                return Err(format!(
                    "{name} changed during staging; progress were not published"
                ));
            }
        }
        let named_lock = stat_regular(&directory, names.lock)?
            .ok_or("progress lock disappeared before publication")?;
        if !same_file(&named_lock, &stat_file(&lock_file)?) {
            return Err("progress lock changed before publication".into());
        }
        checkpoint("primary-rename")?;
        primary_stage.publish(names.primary)?;
        published = true;
        checkpoint("after-publication")?;
        if let Some(mut stage) = backup_stage {
            checkpoint("backup-rename")?;
            stage.publish(names.backup)?;
        }
        checkpoint("directory-sync")?;
        Ok(())
    })();
    match (published, result) {
        (_, Ok(())) => Ok((committed_best, CommitOutcome::DurablySaved)),
        (false, Err(failure)) => Err(failure),
        (true, Err(failure)) => Ok((
            committed_best,
            CommitOutcome::DurabilityUncertain(format!(
                "progress were published, but backup/durability confirmation failed: {failure}; do not retry automatically"
            )),
        )),
    }
}
