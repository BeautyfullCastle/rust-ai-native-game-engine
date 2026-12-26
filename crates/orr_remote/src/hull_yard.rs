//! The ERP host of `HullYard`: the editor's scene for bodies with convex hull colliders.
//! It takes no input; the physics system collides with `orr_games::hull_yard_game::hulls`.

use std::path::PathBuf;

use orr_edit::{EditError, EditorDoc};
use orr_reflect::TypeRegistry;
use orr_sample::hull_yard_game::{build_id, register_reflect, HullYard, TICK_RATE};
use orr_sim::Simulation;

use crate::yard3d::{YARD_PLAYERS, YARD_SEED};
use crate::{GameHooks, HostLimits, LocalHost, ServerConfig};

/// Types registered by `HullYard`: its `Collider` can name a hull.
pub fn hull_yard_types() -> TypeRegistry {
    let mut types = TypeRegistry::new();
    register_reflect(&mut types);
    types
}

/// Loads an authored scene with the types, bake hooks and seed of `HullYard`. The supplied
/// scene is authoritative; game setup is not run.
pub fn hull_yard_doc_from_yaml(yaml: &str) -> Result<EditorDoc, EditError> {
    EditorDoc::from_yaml(yaml, hull_yard_types(), Simulation::<HullYard>::build_registry(), YARD_SEED)
}

/// Configures the ERP host machinery for the `HullYard` vocabulary.
pub fn configure_hull_yard(limits: &mut HostLimits) {
    limits.player_count = YARD_PLAYERS;
    limits.tick_rate = TICK_RATE;
    limits.build_id = build_id();
    limits.game = GameHooks::new("HullYard");
}

/// Reads a scene file on this host and starts its local `HullYard` authority. The same path
/// becomes the default save destination.
pub fn spawn_hull_yard_scene_host(path: PathBuf, mut cfg: ServerConfig) -> Result<LocalHost, String> {
    let yaml = std::fs::read_to_string(&path).map_err(|e| format!("cannot read {}: {e}", path.display()))?;
    cfg.limits.scene_path = Some(path);
    LocalHost::spawn::<HullYard>(move || {
        let doc = hull_yard_doc_from_yaml(&yaml).map_err(|e| match &cfg.limits.scene_path {
            Some(path) => format!("{}: {e}", path.display()),
            None => e.to_string(),
        })?;
        configure_hull_yard(&mut cfg.limits);
        Ok((doc, cfg))
    })
}
