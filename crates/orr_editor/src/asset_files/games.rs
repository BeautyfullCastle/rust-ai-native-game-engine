//! Which games of this build can open a listed scene, and how to start an
//! editor window for one.

use std::ffi::OsString;
use std::path::{Path, PathBuf};
use std::sync::Arc;

use orr_reflect::{Scene, TypeRegistry};

use super::find_project_root;
use crate::game::EditorGame;

/// Larger scenes are not parsed and stay in the list.
const PARSE_LIMIT: u64 = 8 * 1024 * 1024;

/// What opening a listed scene means for this window.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum SceneUse {
    Here,
    /// Other games read it, never empty.
    Elsewhere(Vec<EditorGame>),
    /// No game of this build reads it, with the first error.
    Unreadable(String),
    /// The connected game reads it, but its host opens only the levels of this folder.
    NotALevel(PathBuf),
}

/// The levels a connected game lets this window open.
#[derive(Clone)]
pub(crate) struct Levels {
    pub(crate) folder: PathBuf,
    /// The types of the game. `None` when the editor could not read all of them: its levels are
    /// then not checked, because the host may read what the editor cannot.
    pub(crate) types: Option<Arc<TypeRegistry>>,
}

impl Levels {
    /// The rule of the host for a `path` of `scene.load`.
    fn contains(&self, path: &Path) -> bool {
        let name = path.file_name().unwrap_or_default().to_string_lossy();
        let is_level = name.strip_suffix(".scene.yaml").is_some_and(|stem| !stem.is_empty());
        is_level && path.parent() == Some(&self.folder)
    }
}

/// The games `--game` or a project option can start. Project games come last.
fn known_games() -> Vec<EditorGame> {
    vec![
        EditorGame::PhysGame,
        EditorGame::Arena,
        EditorGame::Yard3D,
        EditorGame::ViewYard3D,
        EditorGame::HullYard,
        #[cfg(feature = "terrain-physics")]
        EditorGame::TerrainYard3D,
        #[cfg(feature = "navigation")]
        EditorGame::NavigationYard3D,
        #[cfg(feature = "mesh-navigation")]
        EditorGame::MeshNavigation,
        #[cfg(feature = "mesh-hazards")]
        EditorGame::MeshHazardsV1,
        #[cfg(feature = "collect-dodge")]
        EditorGame::CollectDodge,
        #[cfg(feature = "room-project")]
        EditorGame::RoomEscape,
    ]
}

/// The type registries of one scan.
pub(super) struct Readers {
    here: EditorGame,
    open_scene: PathBuf,
    games: Vec<(EditorGame, Arc<TypeRegistry>)>,
    levels: Option<Levels>,
}

impl Readers {
    pub(super) fn new(here: EditorGame, open_scene: &Path, levels: Option<Levels>) -> Readers {
        let mut games = known_games();
        if !games.contains(&here) && !here.is_hosted() {
            games.push(here);
        }
        let mut games: Vec<_> =
            games.into_iter().map(|game| (game, Arc::new(game.types()))).collect();
        if let Some(types) = levels.as_ref().and_then(|levels| levels.types.clone()) {
            games.push((here, types));
        }
        Readers {
            here,
            open_scene: open_scene.to_path_buf(),
            games,
            levels,
        }
    }

    pub(super) fn classify(&self, path: &Path, bytes: u64) -> SceneUse {
        let outside = self.levels.as_ref().filter(|levels| !levels.contains(path));
        let here = || match outside {
            Some(levels) => SceneUse::NotALevel(levels.folder.clone()),
            None => SceneUse::Here,
        };
        let unchecked = self.levels.as_ref().is_some_and(|levels| levels.types.is_none());
        if bytes > PARSE_LIMIT || (unchecked && outside.is_none()) {
            return here();
        }
        let text = match std::fs::read_to_string(path) {
            Ok(text) => text,
            Err(error) => return SceneUse::Unreadable(error.to_string()),
        };
        let mut readers = Vec::new();
        // The error of the game that came closest to reading it.
        let mut closest: Option<(usize, String)> = None;
        for (game, types) in &self.games {
            match reads(*game, types, &text) {
                Ok(()) => readers.push(*game),
                // The error of the connected game says more than one of a game it is not.
                Err((_, error)) if game.is_hosted() => closest = Some((0, error)),
                Err(error) if closest.as_ref().is_none_or(|best| error.0 < best.0) => {
                    closest = Some(error);
                }
                Err(_) => {}
            }
        }
        // A terrain or navigation host stays on the scene it started with.
        let pinned = self.here.has_pinned_scene() && path != self.open_scene;
        // A new window of this game comes first when this game reads it.
        if let Some(at) = readers.iter().position(|game| *game == self.here) {
            readers.swap(0, at);
        }
        if readers.first() == Some(&self.here) && !pinned {
            here()
        } else if readers.is_empty() {
            SceneUse::Unreadable(closest.map_or_else(String::new, |(_, error)| error))
        } else {
            SceneUse::Elsewhere(readers)
        }
    }
}

/// The check of `scene.load`, plus what a host's admission asks of the text alone.
/// An error carries the number of problems.
fn reads(game: EditorGame, types: &TypeRegistry, text: &str) -> Result<(), (usize, String)> {
    let scene = Scene::parse(text, types).map_err(|error| {
        let first = error.first();
        let message = format!("line {}: {}", first.pos.line, first.message);
        (error.diagnostics().len(), message)
    })?;
    let refusal = if game.is_terrain()
        && !scene.singletons.iter().any(|(name, _)| name == "TerrainScenePin")
    {
        Some("a TerrainScenePin is required")
    } else if game.has_mesh_view() && !scene.entities.is_empty() {
        Some("a mesh scene has no authored entities")
    } else if game.is_navigation()
        && !scene.entities.values().all(|entity| {
            let mut names = entity.components.iter().map(|(name, _)| name.as_str());
            names.clone().any(|name| name == "orr_gfx::Transform3")
                && names.all(|name| name.starts_with("orr_gfx::"))
        })
    {
        Some("a navigation scene holds only render entities")
    } else {
        None
    };
    refusal.map_or(Ok(()), |reason| Err((0, reason.to_owned())))
}

/// The folder a project game opens, when `scene` is that project's entry scene.
fn project_of(game: EditorGame, scene: &Path) -> Option<PathBuf> {
    let root = find_project_root(scene)?;
    let text = std::fs::read(root.join(super::PROJECT_MANIFEST)).ok()?;
    let manifest: serde_json::Value = serde_json::from_slice(&text).ok()?;
    let entry = manifest.get("entry")?;
    let same_game = entry.get("game")?.as_str()? == game.local_name()?;
    let same_scene = root.join(entry.get("scene")?.as_str()?) == scene;
    (same_game && same_scene).then_some(root)
}

/// The command line of an editor window that opens `scene` as `game`, or why there is none.
pub(crate) fn window_args(game: EditorGame, scene: &Path) -> Result<Vec<OsString>, String> {
    let project_option = if game.is_room() {
        Some("--room-project")
    } else if game.is_collect() {
        Some("--collect-project")
    } else {
        None
    };
    if let Some(option) = project_option {
        let root = project_of(game, scene).ok_or_else(|| {
            format!(
                "{} scenes open from their project folder ({option}). This file is not the entry scene of one.",
                game.name()
            )
        })?;
        return Ok(vec![option.into(), root.into()]);
    }
    let name = game
        .local_name()
        .ok_or_else(|| format!("{} cannot be started from here.", game.name()))?;
    Ok(vec![
        "--game".into(),
        name.into(),
        "--scene".into(),
        scene.into(),
    ])
}

#[cfg(test)]
mod tests;
