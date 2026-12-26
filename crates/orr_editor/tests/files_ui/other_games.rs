//! Scenes of other games: hidden by default, and opened in a new window only
//! after a question. No window is started here.

use super::*;
use orr_editor::game::EditorGame;

const QUESTION: &str = "Open it in a new editor window?";

fn copy_tree(from: &Path, to: &Path) {
    std::fs::create_dir_all(to).unwrap();
    for entry in std::fs::read_dir(from).unwrap() {
        let entry = entry.unwrap();
        let target = to.join(entry.file_name());
        if entry.file_type().unwrap().is_dir() {
            copy_tree(&entry.path(), &target);
        } else {
            std::fs::copy(entry.path(), target).unwrap();
        }
    }
}

fn says(h: &Harness<'_, EditorApp>, text: &str) -> bool {
    h.query_all_by_label_contains(text).next().is_some()
}

#[cfg(all(feature = "terrain-physics", feature = "navigation", feature = "collect-dodge"))]
#[test]
fn only_scenes_of_this_game_are_listed_until_asked() {
    let shot = std::env::var_os("ORR_OTHER_SHOTS").map(PathBuf::from);
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("scenes");
    copy_tree(&Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scenes"), &root);
    let broken = "schema: orr.scene/1\nsingletons:\n  Nope: {}\nentities: {}\n";
    std::fs::write(root.join("broken.scene.yaml"), broken).unwrap();
    let main = root.join("yard3d_authoring.scene.yaml");
    let mut editor = Editor::open_game(&main, EditorGame::Yard3D).unwrap();
    editor.sync();
    let mut h = harness(editor, shot.is_some());
    let save = |h: &mut Harness<'_, EditorApp>, name: &str| {
        if let Some(folder) = &shot {
            h.run_steps(2);
            h.render().expect("render").save(folder.join(name)).expect("write");
        }
    };
    wait_for(&mut h, "the scan", |h| says(h, "Other games' scenes"));
    assert!(shows(&h, "yard3d_authoring.scene.yaml") && shows(&h, "joints_demo.scene.yaml"));
    assert!(shows(&h, "forest_valley.scene.yaml"));
    for hidden in ["arena_blank", "physics_demo", "terrain_sphere", "collect_dodge", "broken"] {
        assert!(!says(&h, hidden), "{hidden}");
    }
    save(&mut h, "tab_scenes.png");

    h.get_by_label_contains("Other games' scenes").click();
    h.run_steps(4);
    save(&mut h, "tab_other_games.png");
    // The list draws only the rows that fit, so narrow it to the scenes.
    h.get_by_label("Filter").click();
    h.run_steps(2);
    h.get_by_label("Filter").type_text("scene.yaml");
    h.run_steps(3);
    for row in [
        "arena_blank.scene.yaml, Arena",
        "physics_demo.scene.yaml, PhysGame",
        "view_yard3d.scene.yaml, ViewYard3D",
        "broken.scene.yaml, cannot be read",
    ] {
        assert!(shows(&h, row), "{row}");
    }
    save(&mut h, "other_games_scenes.png");
    click_file(&mut h, "broken.scene.yaml, cannot be read");
    h.run_steps(3);
    assert!(says(&h, "Cannot be read:") && says(&h, "Nope"));

    double_click(&mut h, "arena_blank.scene.yaml, Arena");
    assert!(says(&h, QUESTION), "a question in words");
    assert!(shows(&h, "Open in new window"));
    save(&mut h, "question.png");
    h.get_by_label("Cancel").click();
    h.run_steps(4);
    assert!(!says(&h, QUESTION));
    assert_eq!(h.state().editor.path(), Some(main.clone()));
    assert!(h.state().ui.dialog.is_none());

    // The Open button of the details pane asks the same.
    click_file(&mut h, "physics_demo.scene.yaml, PhysGame");
    h.run_steps(3);
    h.get_by_role_and_label(Role::Button, "Open").click();
    h.run_steps(4);
    assert!(says(&h, QUESTION));
    h.key_press(egui::Key::Escape);
    h.run_steps(3);
    assert!(!says(&h, QUESTION));
}
