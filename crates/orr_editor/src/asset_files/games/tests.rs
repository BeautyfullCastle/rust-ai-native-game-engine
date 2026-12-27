use std::path::{Path, PathBuf};

use super::*;
use crate::cli::Args;

fn scenes() -> PathBuf {
    // No `..`: terrain scenes refuse it, and only Windows' `absolute` resolves it.
    let crate_dir = Path::new(env!("CARGO_MANIFEST_DIR"));
    crate_dir.ancestors().nth(2).unwrap().join("scenes")
}

/// The first game listed for a scene, seen from a window of `here`.
#[cfg(all(feature = "terrain-physics", feature = "navigation", feature = "collect-dodge"))]
fn game_of(here: EditorGame, scene: &str) -> EditorGame {
    let scene = scenes().join(scene);
    match Readers::new(here, Path::new(""), None).classify(&scene, 0) {
        SceneUse::Here => here,
        SceneUse::Elsewhere(games) => games[0],
        SceneUse::Unreadable(error) => panic!("{}: {error}", scene.display()),
        SceneUse::NotALevel(_) => panic!("{}: no game is connected", scene.display()),
    }
}

#[cfg(all(feature = "terrain-physics", feature = "navigation", feature = "collect-dodge"))]
#[test]
fn every_sample_scene_is_classified_for_a_game_that_opens_it() {
    let expected = [
        ("physics_demo.scene.yaml", "physics"),
        ("joints_2d_demo.scene.yaml", "physics"),
        ("arena_blank.scene.yaml", "arena"),
        ("yard3d_authoring.scene.yaml", "yard3d"),
        ("joints_demo.scene.yaml", "yard3d"),
        ("forest_valley/forest_valley.scene.yaml", "yard3d"),
        ("hull_yard.scene.yaml", "hull-yard"),
        ("terrain_sphere.scene.yaml", "terrain-yard3d"),
        ("terrain_level.scene.yaml", "terrain-yard3d"),
        ("navigation_point.scene.yaml", "navigation-yard3d"),
        ("view_yard3d/view_yard3d.scene.yaml", "view-yard3d"),
        ("collect_dodge_v1.scene.yaml", "collect-dodge-v1"),
    ];
    for (scene, game) in expected {
        let game = EditorGame::from_local_name(game).unwrap();
        // Arena reads none of them but its own.
        let here = EditorGame::Arena;
        assert_eq!(game_of(here, scene), game, "{scene}");
        if !game.is_collect() {
            let opened = crate::editor::Editor::open_game(&scenes().join(scene), game);
            assert!(opened.is_ok(), "{scene}: {:?}", opened.err());
        }
    }
    for blank in ["navigation_blank.scene.yaml", "mesh_navigation_blank.scene.yaml"] {
        let games = Readers::new(EditorGame::Arena, Path::new(""), None);
        assert_eq!(games.classify(&scenes().join(blank), 0), SceneUse::Here, "{blank}");
    }
    // No sample scene is left out of the table above.
    let count = |folder: PathBuf| {
        std::fs::read_dir(folder)
            .unwrap()
            .filter(|entry| {
                let name = entry.as_ref().unwrap().file_name();
                name.to_string_lossy().ends_with(".scene.yaml")
            })
            .count()
    };
    let nested = count(scenes().join("forest_valley")) + count(scenes().join("view_yard3d"));
    assert_eq!(count(scenes()) + nested, expected.len() + 2);
}

#[test]
fn a_broken_scene_gives_its_first_error_and_a_large_one_is_not_checked() {
    let dir = tempfile::tempdir().unwrap();
    let scene = dir.path().join("broken.scene.yaml");
    std::fs::write(&scene, "schema: orr.scene/1\nsingletons:\n  Nope: {}\nentities: {}\n").unwrap();
    let games = Readers::new(EditorGame::Yard3D, Path::new(""), None);
    let SceneUse::Unreadable(error) = games.classify(&scene, 10) else {
        panic!("not unreadable");
    };
    assert!(error.contains("Nope"), "{error}");
    assert_eq!(games.classify(&scene, PARSE_LIMIT + 1), SceneUse::Here);
}

#[test]
fn a_new_window_gets_the_game_and_scene_as_separate_arguments() {
    let scene = scenes().join("arena_blank.scene.yaml");
    let args = window_args(EditorGame::Arena, &scene).unwrap();
    assert_eq!(args[..3], ["--game", "arena", "--scene"]);
    assert_eq!(args[3], scene.as_os_str());
    for game in known_games() {
        if game.is_room() || game.is_collect() {
            continue;
        }
        let spaced = Path::new("C:/my games/한글 scene.scene.yaml");
        let args = window_args(game, spaced).unwrap();
        let parsed = Args::parse(args.iter().map(|a| a.to_string_lossy().into_owned())).unwrap();
        assert_eq!((parsed.game, parsed.scene.as_deref()), (Some(game), Some(spaced)));
    }
}

#[cfg(feature = "collect-dodge")]
#[test]
fn a_project_game_opens_only_from_its_project_folder() {
    let dir = tempfile::tempdir().unwrap();
    let scene = dir.path().join("level.scene.yaml");
    let game = EditorGame::CollectDodge;
    let error = window_args(game, &scene).unwrap_err();
    assert!(error.contains("--collect-project"), "{error}");
    let manifest = r#"{"entry":{"game":"collect-dodge-v1","scene":"level.scene.yaml"}}"#;
    std::fs::write(dir.path().join("orr.project.json"), manifest).unwrap();
    let args = window_args(game, &scene).unwrap();
    assert_eq!(args, ["--collect-project".into(), dir.path().as_os_str().to_owned()]);
    assert!(window_args(game, &dir.path().join("other.scene.yaml")).is_err());
}

#[cfg(feature = "terrain-physics")]
#[test]
fn a_pinned_window_offers_its_own_game_for_another_scene() {
    let games = Readers::new(EditorGame::TerrainYard3D, Path::new(""), None);
    let other = games.classify(&scenes().join("terrain_sphere.scene.yaml"), 0);
    let SceneUse::Elsewhere(offered) = other else {
        panic!("{other:?}");
    };
    assert_eq!(offered[0], EditorGame::TerrainYard3D);
}

#[test]
fn levels_of_a_connected_game_are_the_scene_files_of_one_folder() {
    let here = EditorGame::Hosted { bodies: true };
    let dir = tempfile::tempdir().unwrap();
    let folder = dir.path().to_path_buf();
    let level = std::fs::read(scenes().join("yard3d_authoring.scene.yaml")).unwrap();
    std::fs::create_dir(folder.join("old")).unwrap();
    for name in ["level.scene.yaml", "level.yaml", "old/level.scene.yaml"] {
        std::fs::write(folder.join(name), &level).unwrap();
    }
    std::fs::write(folder.join("bad.scene.yaml"), "nothing").unwrap();
    let uses = |types: Option<Arc<TypeRegistry>>| {
        let levels = Levels { folder: folder.clone(), types };
        let readers = Readers::new(here, &folder.join("level.scene.yaml"), Some(levels));
        let folder = folder.clone();
        move |name: &str, bytes| readers.classify(&folder.join(name), bytes)
    };
    let refused = SceneUse::NotALevel(dir.path().to_path_buf());

    let known = uses(Some(Arc::new(EditorGame::Yard3D.types())));
    assert_eq!(known("level.scene.yaml", 0), SceneUse::Here);
    assert_eq!(known("level.yaml", 0), refused);
    assert_eq!(known("old/level.scene.yaml", 0), refused);
    assert_eq!(known("old/level.scene.yaml", PARSE_LIMIT + 1), refused);
    assert!(matches!(known("bad.scene.yaml", 0), SceneUse::Unreadable(_)));

    // Types the editor could not read: only the host can tell, so nothing is refused here.
    let unknown = uses(None);
    assert_eq!(unknown("bad.scene.yaml", 0), SceneUse::Here);
}
