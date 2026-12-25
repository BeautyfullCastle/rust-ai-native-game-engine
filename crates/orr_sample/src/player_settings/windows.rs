//! The Windows transport. It keeps the Linux protocol with the guarded primitives of
//! `windows_store`: the writer opens the stable lock file with no sharing and a reader
//! with read sharing only, because a file that is open cannot be replaced reliably.
use super::snapshot::{backup_bytes, decode, encode, loaded, Snapshot};
use super::*;
use crate::windows_store::{
    lock, open_plain_directory, read_bounded, read_lock, same_file, same_identity, stat_directory,
    stat_file, stat_regular, Bounded, ReadLock, Stage, Stat, FILE_ATTRIBUTE_READONLY,
};
use std::fs::File;

const NOUN: &str = "settings";
const PUBLIC_NAMES: [&str; 2] = [PRIMARY_NAME, BACKUP_NAME];

/// Nothing is created unless `create` is set.
fn open_directory(paths: &SettingsPaths, create: bool) -> Result<Option<PathBuf>, String> {
    validate_directory_path(paths.directory())?;
    open_plain_directory(paths.directory(), create, NOUN)
}

fn read_snapshot(directory: &Path, name: &str) -> Result<Snapshot, String> {
    Ok(match read_bounded(directory, name, MAX_SETTINGS_BYTES)? {
        Bounded::Missing => Snapshot::Missing,
        Bounded::TooLarge => Snapshot::Unsupported(format!(
            "{name} exceeds {MAX_SETTINGS_BYTES} bytes; preserved read-only"
        )),
        Bounded::Bytes(bytes) => decode(bytes),
    })
}

fn is_read_only(stat: &Stat) -> bool {
    stat.attributes & FILE_ATTRIBUTE_READONLY != 0
}

pub(super) fn load(paths: &SettingsPaths) -> LoadedSettings {
    let directory = match open_directory(paths, false) {
        Ok(Some(directory)) => directory,
        Ok(None) => return loaded(&Snapshot::Missing, &Snapshot::Missing),
        Err(failure) => return LoadedSettings::read_only(failure),
    };
    // Never create a lock or directory merely to discover saved settings.
    let guard = match read_lock(&directory, LOCK_NAME, NOUN) {
        Ok(ReadLock::Busy) => {
            return LoadedSettings::read_only(
                "settings load deferred: another writer holds the lock",
            );
        }
        Ok(guard) => guard,
        Err(failure) => return LoadedSettings::read_only(failure),
    };
    let result = load_snapshots(&directory);
    match confirm_read_lock(&directory, &guard) {
        Ok(()) => result,
        Err(failure) => LoadedSettings::read_only(failure),
    }
}

fn confirm_read_lock(directory: &Path, guard: &ReadLock) -> Result<(), String> {
    let named = stat_regular(directory, LOCK_NAME)?;
    let ReadLock::Held(file) = guard else {
        // The first writer creates its permanent lock before any publication.
        return match named {
            Some(_) => Err("settings load deferred: writer lock appeared during discovery".into()),
            None => Ok(()),
        };
    };
    let opened = stat_file(file)?;
    match named {
        Some(named) if same_file(&named, &opened) => Ok(()),
        _ => Err("settings lock changed while loading".into()),
    }
}

fn load_snapshots(directory: &Path) -> LoadedSettings {
    let primary = match read_snapshot(directory, PRIMARY_NAME) {
        Ok(primary) => primary,
        Err(failure) => return LoadedSettings::read_only(failure),
    };
    let backup = match read_snapshot(directory, BACKUP_NAME) {
        Ok(backup) => backup,
        Err(failure) => {
            return keep_read_only(loaded(&primary, &Snapshot::Missing), failure);
        }
    };
    let mut result = loaded(&primary, &backup);
    for name in [PRIMARY_NAME, BACKUP_NAME, LOCK_NAME] {
        match stat_regular(directory, name) {
            Ok(Some(stat)) if is_read_only(&stat) => {
                let notice = format!("{name} is read-only; loaded values remain active");
                result = keep_read_only(result, notice);
            }
            Err(failure) => result = keep_read_only(result, failure),
            _ => (),
        }
    }
    result
}

fn keep_read_only(mut result: LoadedSettings, notice: String) -> LoadedSettings {
    result.state = LoadState::ReadOnly;
    result.notice = Some(notice);
    result
}

/// What the writer saw under its lock, checked again right before publication.
struct Current {
    primary: Snapshot,
    backup: Snapshot,
    identities: [Option<Stat>; 2],
}

impl Current {
    fn read(directory: &Path) -> Result<Self, String> {
        for name in PUBLIC_NAMES {
            if stat_regular(directory, name)?.is_some_and(|stat| is_read_only(&stat)) {
                return Err(format!("{name} is read-only"));
            }
        }
        let current = Self {
            primary: read_snapshot(directory, PRIMARY_NAME)?,
            backup: read_snapshot(directory, BACKUP_NAME)?,
            identities: [
                stat_regular(directory, PRIMARY_NAME)?,
                stat_regular(directory, BACKUP_NAME)?,
            ],
        };
        let state = loaded(&current.primary, &current.backup);
        if !state.writable() {
            return Err(state
                .notice
                .unwrap_or_else(|| "settings are read-only".into()));
        }
        Ok(current)
    }

    /// A non-cooperating writer may ignore our lock while staging. Re-reading both
    /// byte snapshots means a newly arrived future document is never downgraded.
    fn confirm_unchanged(&self, directory: &Path) -> Result<(), String> {
        let originals = [&self.primary, &self.backup];
        for ((name, original), identity) in PUBLIC_NAMES
            .into_iter()
            .zip(originals)
            .zip(&self.identities)
        {
            if read_snapshot(directory, name)? != *original
                || !same_identity(identity.as_ref(), stat_regular(directory, name)?.as_ref())
            {
                return Err(format!(
                    "{name} changed during staging; settings were not published"
                ));
            }
        }
        Ok(())
    }
}

/// The locked directory of one commit.
struct Writer {
    directory: PathBuf,
    identity: Stat,
    lock: File,
}

impl Writer {
    fn open(paths: &SettingsPaths) -> Result<Self, String> {
        let directory = open_directory(paths, true)?.ok_or("settings directory missing")?;
        let identity = stat_directory(&directory, NOUN)?;
        let lock = lock(&directory, LOCK_NAME, NOUN)?;
        Ok(Self {
            directory,
            identity,
            lock,
        })
    }

    fn confirm_unchanged(&self, paths: &SettingsPaths) -> Result<(), String> {
        let reopened = open_directory(paths, false)?
            .ok_or("settings directory disappeared before publication")?;
        if !same_file(&self.identity, &stat_directory(&reopened, NOUN)?) {
            return Err("settings directory changed before publication".into());
        }
        let named = stat_regular(&self.directory, LOCK_NAME)?
            .ok_or("settings lock disappeared before publication")?;
        if !same_file(&named, &stat_file(&self.lock)?) {
            return Err("settings lock changed before publication".into());
        }
        Ok(())
    }
}

type Checkpoint<'a> = dyn FnMut(&str) -> Result<(), String> + 'a;

fn stage<'a>(
    directory: &'a Path,
    bytes: &[u8],
    points: [&str; 2],
    checkpoint: &mut Checkpoint<'_>,
) -> Result<Stage<'a>, String> {
    let mut stage = Stage::create(directory, NOUN)?;
    let [write, sync] = points;
    checkpoint(write)?;
    stage.write_and_sync(bytes, || checkpoint(sync))?;
    Ok(stage)
}

/// Both files of one commit, written and synced before either name changes.
struct Staged<'a> {
    primary: Stage<'a>,
    backup: Option<Stage<'a>>,
}

impl<'a> Staged<'a> {
    fn write(
        directory: &'a Path,
        current: &Current,
        bytes: &[u8],
        checkpoint: &mut Checkpoint<'_>,
    ) -> Result<Self, String> {
        let points = ["primary-write", "primary-sync"];
        let primary = stage(directory, bytes, points, checkpoint)?;
        let points = ["backup-write", "backup-sync"];
        let backup = backup_bytes(&current.primary, &current.backup, bytes)
            .map(|bytes| stage(directory, bytes, points, checkpoint))
            .transpose()?;
        Ok(Self { primary, backup })
    }

    /// Replacing the primary is the commit point; the backup follows it.
    fn publish(
        mut self,
        published: &mut bool,
        checkpoint: &mut Checkpoint<'_>,
    ) -> Result<(), String> {
        checkpoint("primary-rename")?;
        self.primary.publish(PRIMARY_NAME)?;
        *published = true;
        checkpoint("after-publication")?;
        if let Some(mut backup) = self.backup {
            checkpoint("backup-rename")?;
            backup.publish(BACKUP_NAME)?;
        }
        // Each move is written through, which stands in for a directory sync.
        checkpoint("directory-sync")
    }
}

fn publish(
    paths: &SettingsPaths,
    settings: &PlayerSettingsV1,
    published: &mut bool,
    checkpoint: &mut Checkpoint<'_>,
) -> Result<(), String> {
    let bytes = encode(settings)?;
    let writer = Writer::open(paths)?;
    let current = Current::read(&writer.directory)?;
    let staged = Staged::write(&writer.directory, &current, &bytes, checkpoint)?;
    checkpoint("before-publication")?;
    writer.confirm_unchanged(paths)?;
    current.confirm_unchanged(&writer.directory)?;
    staged.publish(published, checkpoint)
}

pub(super) fn commit(
    paths: &SettingsPaths,
    settings: &PlayerSettingsV1,
    mut checkpoint: impl FnMut(&str) -> Result<(), String>,
) -> CommitOutcome {
    let mut published = false;
    let result = publish(paths, settings, &mut published, &mut checkpoint);
    match (published, result) {
        (_, Ok(())) => CommitOutcome::Published,
        (false, Err(failure)) => CommitOutcome::NotPublished(failure),
        (true, Err(failure)) => CommitOutcome::PublishedDurabilityUncertain(format!(
            "settings were published, but backup/durability confirmation failed: {failure}; do not retry automatically"
        )),
    }
}
