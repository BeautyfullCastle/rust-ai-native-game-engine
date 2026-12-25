//! Views reuse the file system answer about the scene of the bindings for a short time.
use super::*;

/// Longer than the recheck interval of the model panel.
const PAST_RECHECK: Duration = Duration::from_millis(400);

fn bound(scene: &Path) -> Harness<'static, EditorApp> {
    let mut h = headless(scene);
    assert!(h.state_mut().editor.select_named("box_right"));
    settle(&mut h);
    assign_direct(h.state_mut());
    h
}

fn drawn(h: &Harness<'_, EditorApp>) -> usize {
    let app = h.state();
    app.models.placements(&app.editor).len()
}

#[test]
fn a_rename_outside_the_editor_shows_after_the_recheck_interval() {
    let temp = tempfile::tempdir().unwrap();
    let scene = install_and_scene(temp.path());
    let h = bound(&scene);
    assert_eq!(drawn(&h), 1);
    let away = scene.with_extension("away");
    std::fs::rename(&scene, &away).unwrap();
    std::thread::sleep(PAST_RECHECK);
    assert_eq!(drawn(&h), 0);
    std::fs::rename(&away, &scene).unwrap();
    let app = h.state();
    assert!(app.models.scene_matches(&app.editor), "actions ask the file system");
    assert_eq!(drawn(&h), 1, "a fresh answer reaches the views at once");
}

#[test]
fn another_scene_or_other_bindings_answer_at_once() {
    let temp = tempfile::tempdir().unwrap();
    let scene = install_and_scene(temp.path());
    let other = temp.path().join("other.scene.yaml");
    std::fs::copy(&scene, &other).unwrap();
    let mut h = bound(&scene);
    assert_eq!(drawn(&h), 1);
    assert!(h.state_mut().editor.open_path(&other));
    settle(&mut h);
    assert_eq!(drawn(&h), 0);
    assert!(h.state_mut().editor.open_path(&scene));
    settle(&mut h);
    assert_eq!(drawn(&h), 1);
    h.state_mut().models.bindings = None;
    assert_eq!(drawn(&h), 0);
}
