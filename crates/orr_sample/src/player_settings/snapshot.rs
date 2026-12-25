//! What one stored file holds, and which settings a primary and backup pair yields.
//! Platform transports read the bytes and share these decisions.
use super::*;

#[derive(Debug, PartialEq, Eq)]
pub(super) enum Snapshot {
    Missing,
    Valid {
        settings: PlayerSettingsV1,
        bytes: Vec<u8>,
    },
    Unsupported(String),
    Malformed {
        reason: String,
        bytes: Vec<u8>,
    },
}

// Probe only discriminators before strict v1 decoding. Future schemas may
// add fields or use new binding representations. They are preserved even
// when their other fields are not understood or a valid v1 backup exists.
#[derive(Deserialize)]
struct Envelope {
    schema: Option<serde_json::Value>,
    profile: Option<serde_json::Value>,
}

pub(super) fn decode(bytes: Vec<u8>) -> Snapshot {
    let envelope: Envelope = match serde_json::from_slice(&bytes) {
        Ok(value) => value,
        Err(error) => {
            return Snapshot::Malformed {
                reason: format!("invalid settings JSON: {error}"),
                bytes,
            };
        }
    };
    // Do not narrow the discriminator to u32: a newer writer may have a
    // larger integer version. serde_json represents integers beyond u64 as
    // f64; those are also conservatively protected, never treated as v1.
    let unsupported_schema = envelope.schema.as_ref().is_some_and(|schema| {
        schema
            .as_u64()
            .is_some_and(|schema| schema != u64::from(SCHEMA))
            || schema
                .as_f64()
                .is_some_and(|schema| schema > f64::from(u32::MAX))
    });
    if unsupported_schema
        || envelope
            .profile
            .as_ref()
            .and_then(serde_json::Value::as_str)
            .is_some_and(|profile| profile != PROFILE)
    {
        return Snapshot::Unsupported(
            "unsupported settings schema or profile; existing files preserved read-only".into(),
        );
    }
    match serde_json::from_slice::<PlayerSettingsV1>(&bytes) {
        Ok(settings) => match settings.action_map() {
            Ok(_) => Snapshot::Valid { settings, bytes },
            Err(reason) => Snapshot::Malformed { reason, bytes },
        },
        Err(error) => Snapshot::Malformed {
            reason: format!("invalid settings: {error}"),
            bytes,
        },
    }
}

pub(super) fn error(error: impl std::fmt::Display) -> String {
    error.to_string()
}

pub(super) fn encode(settings: &PlayerSettingsV1) -> Result<Vec<u8>, String> {
    settings.action_map()?;
    let mut bytes = serde_json::to_vec_pretty(settings).map_err(error)?;
    bytes.push(b'\n');
    if bytes.len() > MAX_SETTINGS_BYTES {
        return Err("serialized settings exceed limit".into());
    }
    Ok(bytes)
}

/// The bytes to stage as the new backup. `None` keeps the existing backup:
/// during recovery the known-good backup is preserved byte-for-byte.
pub(super) fn backup_bytes<'a>(
    primary: &'a Snapshot,
    backup: &Snapshot,
    published: &'a [u8],
) -> Option<&'a [u8]> {
    match (primary, backup) {
        (Snapshot::Valid { bytes, .. }, _) => Some(bytes.as_slice()),
        (_, Snapshot::Valid { .. }) => None,
        _ => Some(published),
    }
}

pub(super) fn loaded(primary: &Snapshot, backup: &Snapshot) -> LoadedSettings {
    let current = match primary {
        Snapshot::Valid { settings, .. } => settings.clone(),
        _ => PlayerSettingsV1::default(),
    };
    if let Snapshot::Unsupported(reason) = primary {
        return LoadedSettings::read_only(reason.clone());
    }
    if let Snapshot::Unsupported(reason) = backup {
        return LoadedSettings {
            settings: current,
            state: LoadState::ReadOnly,
            notice: Some(format!("Backup: {reason}")),
        };
    }
    if matches!(primary, Snapshot::Valid { .. }) {
        return LoadedSettings {
            settings: current,
            state: LoadState::Primary,
            notice: None,
        };
    }
    if let Snapshot::Valid { settings, .. } = backup {
        return LoadedSettings { settings: settings.clone(), state: LoadState::RecoveredBackup,
            notice: Some("Primary settings are missing or invalid; recovered the valid backup. Apply to save this choice.".into()) };
    }
    if matches!((primary, backup), (Snapshot::Missing, Snapshot::Missing)) {
        return LoadedSettings {
            settings: current,
            state: LoadState::Missing,
            notice: None,
        };
    }
    let reason = match primary {
        Snapshot::Malformed { reason, .. } => reason.as_str(),
        _ => "backup settings are invalid",
    };
    LoadedSettings {
        settings: current,
        state: LoadState::Defaults,
        notice: Some(format!(
            "Using defaults because {reason}; existing files remain unchanged until Apply."
        )),
    }
}
