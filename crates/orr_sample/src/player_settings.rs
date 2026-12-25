//! Bounded, view-side preferences for the shared Arena controls profile.
//!
//! Schema 1 is the first format. There is deliberately no legacy migration and
//! no project/build identity here. Discovery and loading never create files.
//! The Linux writer uses a stable nonblocking advisory lock and fd-relative,
//! no-follow operations. Cooperating writers serialize commits; files owned by
//! another user, symlinks, hard links and special files are refused.
//!
//! Publication has one commit point: replacing `settings.json`. The old valid
//! primary is staged as a backup before that point, but the backup name is only
//! replaced AFTER it. Thus every prepublication failure preserves both names.
//! A crash after publication leaves a valid new primary and either the existing
//! valid backup or its staged replacement. A postpublication failure must never
//! be treated as permission to blindly retry or retain the old active settings.
use orr_input::{ActionMap, Button, Key};
use serde::{Deserialize, Serialize};
use std::{
    ffi::OsStr,
    path::{Path, PathBuf},
};

#[cfg(target_os = "linux")]
mod linux;
#[cfg(target_os = "linux")]
use linux as platform;
#[cfg(target_os = "linux")]
mod snapshot;

pub const PROFILE: &str = "arena-controls-v1";
pub const SCHEMA: u32 = 1;
pub const MAX_SETTINGS_BYTES: usize = 4096;
pub const PRIMARY_NAME: &str = "settings.json";
pub const BACKUP_NAME: &str = "settings.json.bak";
pub const LOCK_NAME: &str = "settings.lock";

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum FireBinding {
    #[default]
    Space,
    LeftMouse,
}

#[derive(Clone, Debug, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PlayerSettingsV1 {
    pub schema: u32,
    pub profile: String,
    pub fire_binding: FireBinding,
}

impl Default for PlayerSettingsV1 {
    fn default() -> Self {
        Self {
            schema: SCHEMA,
            profile: PROFILE.into(),
            fire_binding: FireBinding::Space,
        }
    }
}

impl PlayerSettingsV1 {
    pub fn validate(&self) -> Result<(), String> {
        if self.schema != SCHEMA {
            return Err(format!(
                "unsupported player settings schema {} (expected {SCHEMA})",
                self.schema
            ));
        }
        if self.profile != PROFILE {
            return Err("unsupported player settings profile".into());
        }
        Ok(())
    }

    /// Build and validate the COMPLETE map, not a patch to an arbitrary map.
    pub fn action_map(&self) -> Result<ActionMap, String> {
        self.validate()?;
        let mut map = crate::arena_input::default_map();
        let fire = map
            .actions
            .iter_mut()
            .find(|action| action.name == "fire")
            .ok_or("default Arena map has no fire action")?;
        fire.bindings = vec![match self.fire_binding {
            FireBinding::Space => Button::Keyboard { key: Key::Space },
            FireBinding::LeftMouse => Button::Mouse { button: 0 },
        }];
        crate::arena_input::validate_map(&map)?;
        Ok(map)
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SettingsPaths {
    directory: PathBuf,
}

impl SettingsPaths {
    /// An explicit external directory; never resolved relative to cwd.
    /// Callers which know project/export roots must exclude those roots.
    pub fn from_directory(directory: impl Into<PathBuf>) -> Result<Self, String> {
        let directory = directory.into();
        validate_directory_path(&directory)?;
        Ok(Self { directory })
    }

    /// Absolute XDG_CONFIG_HOME first, then absolute HOME/.config. No fallback
    /// to cwd, project, export, executable or `.orr` directories is permitted.
    pub fn from_environment() -> Result<Self, String> {
        Self::from_environment_values(
            std::env::var_os("XDG_CONFIG_HOME").as_deref(),
            std::env::var_os("HOME").as_deref(),
        )
    }

    /// Pure resolver also used by sandboxed tests without changing process env.
    pub fn from_environment_values(
        xdg: Option<&OsStr>,
        home: Option<&OsStr>,
    ) -> Result<Self, String> {
        let base = if let Some(path) = xdg.map(Path::new).filter(|path| path.is_absolute()) {
            path.to_path_buf()
        } else if let Some(path) = home.map(Path::new).filter(|path| path.is_absolute()) {
            path.join(".config")
        } else {
            return Err("player settings need an absolute XDG_CONFIG_HOME, absolute HOME, or explicit settings directory".into());
        };
        Self::from_directory(base.join("orrery").join(PROFILE))
    }

    pub fn directory(&self) -> &Path {
        &self.directory
    }
    pub fn primary(&self) -> PathBuf {
        self.directory.join(PRIMARY_NAME)
    }
    pub fn backup(&self) -> PathBuf {
        self.directory.join(BACKUP_NAME)
    }
    pub fn lock(&self) -> PathBuf {
        self.directory.join(LOCK_NAME)
    }
}

fn validate_directory_path(path: &Path) -> Result<(), String> {
    use std::path::Component;
    if !path.is_absolute() || path.parent().is_none() {
        return Err("settings directory must be an absolute non-root path".into());
    }
    if path.components().count() > 128 || path.as_os_str().as_encoded_bytes().len() > 4096 {
        return Err("settings directory path exceeds bounds".into());
    }
    // Path::components normalizes embedded '.', so inspect the original bytes too.
    if path
        .as_os_str()
        .as_encoded_bytes()
        .split(|byte| *byte == b'/')
        .any(|part| part == b"." || part == b".." || part.len() > 255 || part.contains(&0))
        || path
            .components()
            .any(|part| matches!(part, Component::ParentDir | Component::CurDir))
    {
        return Err("settings directory contains an unsafe path component".into());
    }
    Ok(())
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum LoadState {
    Missing,
    Primary,
    RecoveredBackup,
    /// Both usable copies are absent or malformed. Defaults require Apply to save.
    Defaults,
    /// Unsupported data or unsafe/unavailable storage. Never writable this session.
    ReadOnly,
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct LoadedSettings {
    pub settings: PlayerSettingsV1,
    pub state: LoadState,
    pub notice: Option<String>,
}

impl LoadedSettings {
    pub fn writable(&self) -> bool {
        self.state != LoadState::ReadOnly
    }
    pub fn read_only(notice: impl Into<String>) -> Self {
        Self {
            settings: PlayerSettingsV1::default(),
            state: LoadState::ReadOnly,
            notice: Some(notice.into()),
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum CommitOutcome {
    Published,
    /// Neither primary nor backup was replaced. Active settings must not change.
    NotPublished(String),
    /// Primary WAS replaced. Install that value, report uncertainty, do not retry.
    PublishedDurabilityUncertain(String),
}

#[derive(Clone, Debug)]
pub struct SettingsStore {
    paths: SettingsPaths,
}

impl SettingsStore {
    pub fn new(paths: SettingsPaths) -> Self {
        Self { paths }
    }
    pub fn paths(&self) -> &SettingsPaths {
        &self.paths
    }

    pub fn load(&self) -> LoadedSettings {
        #[cfg(target_os = "linux")]
        {
            platform::load(&self.paths)
        }
        #[cfg(not(target_os = "linux"))]
        {
            LoadedSettings::read_only(UNSUPPORTED_PLATFORM)
        }
    }

    pub fn commit(&self, settings: &PlayerSettingsV1) -> CommitOutcome {
        if let Err(error) = settings.action_map() {
            return CommitOutcome::NotPublished(error);
        }
        #[cfg(target_os = "linux")]
        {
            platform::commit(&self.paths, settings, |_| Ok(()))
        }
        #[cfg(not(target_os = "linux"))]
        {
            CommitOutcome::NotPublished(UNSUPPORTED_PLATFORM.into())
        }
    }
}

#[cfg(not(target_os = "linux"))]
const UNSUPPORTED_PLATFORM: &str =
    "persistent player settings are supported only on Linux";

#[cfg(all(test, target_os = "linux"))]
#[path = "player_settings_store_tests.rs"]
mod tests;
