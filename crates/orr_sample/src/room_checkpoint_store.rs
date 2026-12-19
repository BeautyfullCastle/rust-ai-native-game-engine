//! Typed Room key-checkpoint persistence on the shared guarded progress
//! transport. Unlike the clear record this value can go back to 0 (New Game);
//! it never stores a Frame, position, input history, camera or HUD state.
use super::*;

pub const PROFILE: &str = "room-key-checkpoint-v1";
#[derive(Clone, Debug, PartialEq, Eq)]
pub struct RoomCheckpointKey {
    pub game_id: [u8; 16],
    pub challenge: [u8; 32],
}
impl RoomCheckpointKey {
    pub(super) fn validate(&self) -> Result<(), String> {
        if self.game_id[6] >> 4 != 4 || self.game_id[8] >> 6 != 2 {
            return Err("Room checkpoint requires a UUIDv4 game identity".into());
        }
        Ok(())
    }
    pub(super) fn game(&self) -> String {
        let h = hex(&self.game_id);
        format!(
            "{}-{}-{}-{}-{}",
            &h[..8],
            &h[8..12],
            &h[12..16],
            &h[16..20],
            &h[20..]
        )
    }
    pub fn paths_from_environment(&self) -> Result<ProgressPaths, String> {
        let (data, home) = environment_roots();
        self.paths_from_environment_values(data.as_deref(), home.as_deref())
    }
    pub fn paths_from_environment_values(
        &self,
        xdg: Option<&OsStr>,
        home: Option<&OsStr>,
    ) -> Result<ProgressPaths, String> {
        self.validate()?;
        environment_paths(xdg, home, &self.game(), PROFILE, &self.challenge)
    }
}
#[derive(Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub(super) struct CheckpointV1 {
    pub(super) version: u32,
    pub(super) game_id: String,
    pub(super) profile: String,
    pub(super) challenge: String,
    pub(super) key_collected: bool,
}
impl CheckpointV1 {
    pub(super) fn new(key: &RoomCheckpointKey, key_collected: bool) -> Self {
        Self {
            version: 1,
            game_id: key.game(),
            profile: PROFILE.into(),
            challenge: hex(&key.challenge),
            key_collected,
        }
    }
}
#[derive(Debug)]
pub struct RoomCheckpointStore {
    paths: ProgressPaths,
    key: RoomCheckpointKey,
    loaded: Loaded,
}
impl RoomCheckpointStore {
    pub fn open(paths: ProgressPaths, key: RoomCheckpointKey) -> Result<Self, String> {
        key.validate()?;
        #[cfg(any(target_os = "linux", windows))]
        let loaded = platform::load_codec(&paths, StoreCodec::RoomCheckpoint(&key));
        #[cfg(not(any(target_os = "linux", windows)))]
        let loaded = Loaded::readonly(0, "progress persistence is supported only on Linux and Windows");
        if loaded.best > 1 {
            return Err("invalid internal Room checkpoint value".into());
        }
        Ok(Self { paths, key, loaded })
    }
    pub fn key_collected(&self) -> bool {
        self.loaded.best == 1
    }
    pub fn notice(&self) -> Option<&str> {
        self.loaded.notice.as_deref()
    }
    /// Record the key milestone.
    pub fn save_key(&mut self) -> Result<CommitOutcome, String> {
        self.set(true, |_| Ok(()))
    }
    /// Clear the saved key for New Game.
    pub fn reset(&mut self) -> Result<CommitOutcome, String> {
        self.set(false, |_| Ok(()))
    }
    fn set(
        &mut self,
        key_collected: bool,
        checkpoint: impl FnMut(&str) -> Result<(), String>,
    ) -> Result<CommitOutcome, String> {
        if matches!(self.loaded.write_state, WriteState::ReadOnly) {
            return Err(self
                .loaded
                .notice
                .clone()
                .unwrap_or_else(|| "progress is read-only".into()));
        }
        #[cfg(any(target_os = "linux", windows))]
        {
            let (value, outcome) = platform::commit_codec(
                &self.paths,
                StoreCodec::RoomCheckpoint(&self.key),
                u32::from(key_collected),
                checkpoint,
            )?;
            if value > 1 {
                return Err("invalid internal Room checkpoint value".into());
            }
            self.loaded.best = value;
            self.loaded.write_state = WriteState::Ready;
            self.loaded.notice = match &outcome {
                CommitOutcome::DurablySaved => None,
                CommitOutcome::DurabilityUncertain(reason) => Some(reason.clone()),
            };
            if matches!(outcome, CommitOutcome::DurabilityUncertain(_)) {
                self.loaded.write_state = WriteState::ReadOnly;
            }
            Ok(outcome)
        }
        #[cfg(not(any(target_os = "linux", windows)))]
        {
            let _ = checkpoint;
            Err("progress persistence is supported only on Linux and Windows".into())
        }
    }
}

#[cfg(all(test, target_os = "linux"))]
mod tests {
    use super::*;
    use std::fs;
    fn key() -> RoomCheckpointKey {
        let mut game_id = [7; 16];
        game_id[6] = 0x47;
        game_id[8] = 0x87;
        RoomCheckpointKey {
            game_id,
            challenge: [3; 32],
        }
    }
    fn setup() -> (tempfile::TempDir, ProgressPaths) {
        let dir = tempfile::tempdir_in(std::env::temp_dir().canonicalize().unwrap()).unwrap();
        let paths = ProgressPaths::from_directory(dir.path().join("save")).unwrap();
        (dir, paths)
    }
    fn encoded(key_collected: bool) -> Vec<u8> {
        let mut bytes = serde_json::to_vec(&CheckpointV1::new(&key(), key_collected)).unwrap();
        bytes.push(b'\n');
        bytes
    }

    #[test]
    fn save_reset_and_reopen_round_trip_without_touching_other_profiles() {
        let (_dir, paths) = setup();
        let mut store = RoomCheckpointStore::open(paths.clone(), key()).unwrap();
        assert!(!store.key_collected());
        // Discovery is read-only.
        assert!(!paths.directory().exists());
        assert_eq!(store.save_key().unwrap(), CommitOutcome::DurablySaved);
        assert!(store.key_collected());
        assert_eq!(
            fs::read(paths.directory().join("checkpoint.json")).unwrap(),
            encoded(true)
        );
        assert!(!paths.directory().join("completion.json").exists());
        assert!(!paths.directory().join(PRIMARY_NAME).exists());
        assert!(RoomCheckpointStore::open(paths.clone(), key())
            .unwrap()
            .key_collected());
        // New Game must be able to clear a value the clear record could never lower.
        assert_eq!(store.reset().unwrap(), CommitOutcome::DurablySaved);
        assert!(!store.key_collected());
        assert_eq!(
            fs::read(paths.directory().join("checkpoint.json")).unwrap(),
            encoded(false)
        );
        assert!(!RoomCheckpointStore::open(paths.clone(), key())
            .unwrap()
            .key_collected());
        // The previous primary is kept as the backup copy.
        assert_eq!(
            fs::read(paths.directory().join("checkpoint.json.bak")).unwrap(),
            encoded(true)
        );
    }

    #[test]
    fn corrupt_primary_recovers_backup_and_foreign_identity_is_read_only() {
        let (_dir, paths) = setup();
        let mut store = RoomCheckpointStore::open(paths.clone(), key()).unwrap();
        store.save_key().unwrap();
        store.reset().unwrap();
        fs::write(paths.directory().join("checkpoint.json"), b"{not json").unwrap();
        let recovered = RoomCheckpointStore::open(paths.clone(), key()).unwrap();
        assert!(recovered.key_collected());
        assert!(recovered.notice().unwrap().contains("recovered matching backup"));

        let mut other = key();
        other.challenge = [9; 32];
        let primary = paths.directory().join("checkpoint.json");
        fs::write(&primary, {
            let mut b = serde_json::to_vec(&CheckpointV1::new(&other, true)).unwrap();
            b.push(b'\n');
            b
        })
        .unwrap();
        let before = fs::read(&primary).unwrap();
        let mut foreign = RoomCheckpointStore::open(paths.clone(), key()).unwrap();
        assert!(foreign.notice().unwrap().contains("identity mismatch"));
        assert!(foreign.reset().is_err());
        assert_eq!(fs::read(&primary).unwrap(), before);
    }

    #[test]
    fn invalid_identity_and_unknown_fields_are_rejected() {
        let mut bad = key();
        bad.game_id[6] = 0x57;
        let (_dir, paths) = setup();
        assert!(RoomCheckpointStore::open(paths.clone(), bad).is_err());
        let mut store = RoomCheckpointStore::open(paths.clone(), key()).unwrap();
        store.save_key().unwrap();
        let primary = paths.directory().join("checkpoint.json");
        let text = String::from_utf8(fs::read(&primary).unwrap()).unwrap();
        fs::write(&primary, text.replace("\"key_collected\"", "\"extra\":1,\"key_collected\""))
            .unwrap();
        fs::remove_file(paths.directory().join("checkpoint.json.bak")).ok();
        let reopened = RoomCheckpointStore::open(paths, key()).unwrap();
        assert!(!reopened.key_collected());
        assert!(reopened.notice().is_some());
    }
}
