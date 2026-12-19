//! Optional Room key checkpoint. Only the key milestone is persistent; the
//! simulation never reads files and an arbitrary Frame is never restored.
use crate::{
    game_progress::{
        room_checkpoint::{RoomCheckpointKey, RoomCheckpointStore},
        CommitOutcome,
    },
    room_project::PreparedProject,
};
use orr_games::room_escape_game::{RoomEscapeV1, RoomRun};
use orr_sim::Simulation;

/// Recreate the admitted initial scene, then install only the key. No
/// positions, physics caches, won state or prior input edges are loaded.
pub(crate) fn restore(
    project: &PreparedProject,
    key_collected: bool,
) -> Result<Simulation<RoomEscapeV1>, String> {
    let mut simulation = project.scene().simulation()?;
    simulation.frame_mut().set_singleton(RoomRun {
        key_collected: u32::from(key_collected),
        ..RoomRun::default()
    });
    Ok(simulation)
}

pub(crate) struct CheckpointSession {
    store: Option<RoomCheckpointStore>,
    attempted: bool,
    status: String,
}
impl CheckpointSession {
    /// Called only for the normal standalone window. Headless, capture and
    /// export routes never open the store.
    pub(crate) fn open(project: &PreparedProject) -> Option<Self> {
        let identity = project.checkpoint()?;
        let result = (|| {
            let key = RoomCheckpointKey {
                game_id: identity.game_id_bytes()?,
                challenge: crate::room_progress_digest::challenge_digest(project),
            };
            let paths = key.paths_from_environment()?;
            let exe = std::env::current_exe().map_err(|e| e.to_string())?;
            let folder = exe.parent().ok_or("executable has no parent")?;
            let export = if folder.file_name().is_some_and(|n| n == "bin") {
                folder.parent().unwrap_or(folder)
            } else {
                folder
            };
            crate::game_progress::require_external(paths.directory(), &[project.root(), export])?;
            RoomCheckpointStore::open(paths, key)
        })();
        Some(Self::from_store(result))
    }
    pub(crate) fn from_store(result: Result<RoomCheckpointStore, String>) -> Self {
        match result {
            Ok(store) => {
                let status = store.notice().map(str::to_owned).unwrap_or_else(|| {
                    if store.key_collected() {
                        "Key checkpoint available".into()
                    } else {
                        "No key checkpoint".into()
                    }
                });
                Self {
                    store: Some(store),
                    attempted: false,
                    status,
                }
            }
            Err(error) => Self {
                store: None,
                attempted: false,
                status: format!("Checkpoint unavailable: {error}"),
            },
        }
    }
    pub(crate) fn available(&self) -> bool {
        self.store.as_ref().is_some_and(|s| s.key_collected())
    }
    pub(crate) fn status(&self) -> &str {
        &self.status
    }
    /// Called right after every authoritative standalone step. Saves once per
    /// run when the key is first held; a restored key never re-saves.
    pub(crate) fn observe(&mut self, run: RoomRun) {
        if run.key_collected == 0 || self.attempted {
            return;
        }
        self.attempted = true;
        if self.available() {
            return;
        }
        if let Some(store) = &mut self.store {
            let outcome = store.save_key();
            self.report(outcome, "Key checkpoint saved");
        }
    }
    fn report(&mut self, outcome: Result<CommitOutcome, String>, success: &str) -> bool {
        self.status = match outcome {
            Ok(CommitOutcome::DurablySaved) => success.into(),
            Ok(CommitOutcome::DurabilityUncertain(error)) => {
                format!("Checkpoint durability uncertain: {error}")
            }
            Err(error) => format!("Checkpoint not saved: {error}"),
        };
        eprintln!("{}", self.status);
        self.status == success
    }
    /// Only a proven durable reset lets New Game replace the active run.
    pub(crate) fn new_game(&mut self) -> bool {
        let outcome = self
            .store
            .as_mut()
            .ok_or_else(|| "storage unavailable".to_owned())
            .and_then(|s| s.reset());
        let saved = self.report(outcome, "New Game: checkpoint cleared");
        if saved {
            self.attempted = false;
        }
        saved
    }
    /// A restart (without New Game) may save the key again in the new run.
    pub(crate) fn restarted(&mut self) {
        self.attempted = false;
    }
}
