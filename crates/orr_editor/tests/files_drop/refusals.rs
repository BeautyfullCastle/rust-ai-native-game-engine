//! States in which a drop is refused: nothing changes and the reason is shown.

use std::sync::{Arc, Mutex};

use orr_editor::app::{Dialog, DialogKind};
use serde_json::json;

use super::import::{click, drop_outside, finish, packages, review, RED};
use super::*;

/// A spot of the viewport that the import dialog does not cover.
const CLEAR: Pos2 = pos2(360.0, 200.0);
const ARENA: &str = "arena.scene.yaml";

pub(super) fn fixture() -> (tempfile::TempDir, PathBuf, PathBuf, App<'static>) {
    let dir = tempfile::tempdir().unwrap();
    let (root, scene) = project(dir.path());
    let scenes = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scenes/view_yard3d");
    std::fs::copy(scenes.join("red.glb"), root.join(RED)).unwrap();
    std::fs::copy(scenes.join("LICENSE.txt"), root.join("LICENSE.txt")).unwrap();
    let h = open(&scene, false);
    (dir, root, scene, h)
}

/// Nothing was installed or bound, and the scene is as it was.
fn unchanged(h: &App, root: &Path) {
    assert!(untouched(h), "{}", message(h));
    assert!(!root.join("orr.packages.lock.json").exists());
    let mut sidecar = root.join(SCENE).into_os_string();
    sidecar.push(".models.json");
    assert!(!Path::new(&sidecar).exists());
}

fn clear_message(h: &mut App) {
    h.state_mut().editor.info("-");
}

/// Both rows of the Files tab and a `.glb` from outside are refused with `reason`.
fn refuses(h: &mut App, root: &Path, at: Pos2, reason: &str) {
    for name in [RED, OTHER_SCENE] {
        clear_message(h);
        drag(h, name, at);
        assert!(says(h, reason), "no hint for {name}: {reason}");
        release(h, at);
        assert!(message(h).contains(reason), "{name}: {}", message(h));
    }
    clear_message(h);
    drop_outside(h, &[&root.join(RED)]);
    assert!(message(h).contains(reason), "outside: {}", message(h));
    assert_eq!(h.state().editor.path(), Some(root.join(SCENE)));
}

fn agent(h: &mut App, method: &str, params: serde_json::Value) -> serde_json::Value {
    let client = h.state_mut().editor.agent_client("claude").unwrap();
    let answer = client.call(method, params).unwrap();
    settle(h);
    answer
}

#[test]
fn a_proposal_preview_refuses_drops() {
    let (_dir, root, _, mut h) = fixture();
    let begun = agent(&mut h, "proposal.begin", json!({"label": "rename"}));
    let id = begun["id"].as_str().unwrap().to_owned();
    assert!(h.state_mut().editor.set_preview(Some(id)));
    settle(&mut h);
    assert!(h.state().editor.previewing().is_some());
    let at = screen(&h, FLOOR);
    refuses(&mut h, &root, at, "Close the proposal preview first");
    assert!(!says(&h, "Import model"));
    unchanged(&h, &root);
}

#[test]
fn an_open_transaction_refuses_drops() {
    let (_dir, root, _, mut h) = fixture();
    agent(&mut h, "tx.begin", json!({"label": "agent edit"}));
    let at = screen(&h, FLOOR);
    refuses(&mut h, &root, at, "A transaction is open");
    assert!(!says(&h, "Import model"));
    unchanged(&h, &root);
}

/// The editor closes an edit when the button is up, so each one opens while a file is held.
#[test]
fn a_running_edit_refuses_drops_until_it_ends() {
    let (_dir, root, _, mut h) = fixture();
    let at = screen(&h, FLOOR);
    let reason = "Wait for the running edit to finish";
    for (name, outside) in [(RED, false), (OTHER_SCENE, false), (OTHER_SCENE, true)] {
        clear_message(&mut h);
        drag(&mut h, name, at);
        h.state_mut().editor.begin_edit("drag a field");
        h.run_steps(2);
        assert!(h.state().editor.in_gesture() && says(&h, reason), "{name}");
        if outside {
            drop_outside(&mut h, &[&root.join(RED)]);
            assert!(message(&h).contains(reason), "outside: {}", message(&h));
            clear_message(&mut h);
        }
        release(&mut h, at);
        assert!(message(&h).contains(reason), "{name}: {}", message(&h));
        assert!(!says(&h, "Import model") && h.state().ui.dialog.is_none());
        let end = Instant::now() + Duration::from_secs(5);
        while h.state().editor.in_gesture() && Instant::now() < end {
            settle(&mut h);
        }
        assert_eq!(h.state().editor.path(), Some(root.join(SCENE)));
        unchanged(&h, &root);
    }
    drop_on(&mut h, RED, at);
    assert!(says(&h, "Import model"), "{}", message(&h));
}

#[test]
fn play_mode_refuses_models() {
    let (_dir, root, _, mut h) = fixture();
    h.state_mut().editor.play();
    let end = Instant::now() + Duration::from_secs(5);
    while h.state().editor.mode() != Mode::Play && Instant::now() < end {
        settle(&mut h);
    }
    let at = screen(&h, FLOOR);
    refuses(&mut h, &root, at, "Stop Play first");
    assert!(!says(&h, "Import model"));
    h.state_mut().editor.stop();
    let end = Instant::now() + Duration::from_secs(5);
    while h.state().editor.mode() != Mode::Edit && Instant::now() < end {
        settle(&mut h);
    }
    unchanged(&h, &root);
}

#[test]
fn another_open_dialog_refuses_drops() {
    let (_dir, root, _, mut h) = fixture();
    let at = screen(&h, FLOOR);
    h.state_mut().ui.dialog = Some(Dialog { kind: DialogKind::Open, text: String::new() });
    h.run_steps(3);
    refuses(&mut h, &root, CLEAR, "Close the dialog first");
    unchanged(&h, &root);
    click(&mut h, "Cancel");

    let arena = include_str!("../../../../scenes/arena_blank.scene.yaml");
    std::fs::write(root.join(ARENA), arena).unwrap();
    h.get_by_label("Refresh files").click();
    // The rows of the last scan stay until the new one is done.
    let end = Instant::now() + Duration::from_secs(10);
    while !says(&h, "Other games' scenes") && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(5));
        h.step();
    }
    h.get_by_label_contains("Other games' scenes").click();
    h.run_steps(3);
    drop_on(&mut h, &format!("{ARENA}, Arena"), at);
    assert!(says(&h, "Open it in a new editor window?"));
    refuses(&mut h, &root, CLEAR, "Close the dialog first");
    unchanged(&h, &root);
}

#[test]
fn an_open_import_dialog_refuses_drops() {
    let (_dir, root, _, mut h) = fixture();
    let at = screen(&h, FLOOR);
    drop_on(&mut h, RED, at);
    assert!(says(&h, "Import model"));
    refuses(&mut h, &root, CLEAR, "Finish or cancel the model import first");
    assert!(says(&h, "Import model"), "the first import is still asked");
    unchanged(&h, &root);
}

/// Starts an import that stays running while the returned guard is held.
pub(super) fn start_held<'a>(h: &mut App, gate: &'a Arc<Mutex<()>>) -> std::sync::MutexGuard<'a, ()> {
    let held = gate.lock().unwrap();
    let worker = gate.clone();
    h.state_mut().import_hooks.before_import =
        Some(Arc::new(move || drop(worker.lock())));
    let at = screen(h, FLOOR);
    drop_on(h, RED, at);
    review(h);
    click(h, "Import and place");
    assert!(says(h, "Importing and installing"));
    held
}

#[test]
fn a_running_import_refuses_drops() {
    let (_dir, root, _, mut h) = fixture();
    let gate = Arc::default();
    let held = start_held(&mut h, &gate);
    refuses(&mut h, &root, CLEAR, "A model import is running");
    drop_outside(&mut h, &[&root.join("LICENSE.txt")]);
    assert!(message(&h).contains("cannot change after the import started"));
    unchanged(&h, &root);
    drop(held);
    finish(&mut h);
    assert_eq!(packages(&root).len(), 1, "{}", message(&h));
}

#[test]
fn a_remote_host_refuses_a_model_from_outside() {
    let dir = tempfile::tempdir().unwrap();
    let (root, scene) = project(dir.path());
    let scenes = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scenes/view_yard3d");
    std::fs::copy(scenes.join("red.glb"), root.join(RED)).unwrap();
    let mut config = orr_remote::ServerConfig::new(orr_remote::Auth::DevNoAuth);
    config.listen = true;
    let host = orr_remote::yard3d::spawn_yard3d_scene_host(scene.clone(), config).unwrap();
    let mut editor = Editor::attach(host.url().unwrap(), None).unwrap();
    editor.sync();
    assert!(!editor.spec().is_local());
    let entities = editor.rows().len();
    let mut h = Harness::builder()
        .with_size([1400.0, 900.0])
        .build_eframe(move |cc| EditorApp::new(editor, cc.wgpu_render_state.clone()));
    h.run_steps(3);
    drop_outside(&mut h, &[&root.join(RED)]);
    assert!(message(&h).contains("remote or read-only"), "{}", message(&h));
    assert!(!says(&h, "Import model") && h.state().models.bindings.is_none());
    assert_eq!(h.state().editor.rows().len(), entities);
    assert!(!h.state().editor.is_dirty());
    assert!(!root.join("orr.packages.lock.json").exists());
}

#[test]
fn a_scene_of_another_game_refuses_a_model() {
    let dir = tempfile::tempdir().unwrap();
    let (root, _) = project(dir.path());
    let scenes = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scenes/view_yard3d");
    std::fs::copy(scenes.join("red.glb"), root.join(RED)).unwrap();
    for (name, game, yaml, drag_reason, outside_reason) in [
        (
            ARENA,
            EditorGame::Arena,
            include_str!("../../../../scenes/arena_blank.scene.yaml"),
            "Drop it on the 3D viewport of a Yard3D or HullYard scene",
            "require a local Yard3D or HullYard scene",
        ),
        (
            "view.scene.yaml",
            EditorGame::ViewYard3D,
            include_str!("../../../../scenes/view_yard3d/view_yard3d.scene.yaml"),
            "require a local Yard3D or HullYard scene",
            "require a local Yard3D or HullYard scene",
        ),
    ] {
        let scene = root.join(name);
        std::fs::write(&scene, yaml).unwrap();
        let mut h = open_game(&scene, game, false);
        let count = entities(&h);
        let at = h.state().ui.viewport_rect.unwrap().center();
        drag(&mut h, RED, at);
        assert!(says(&h, drag_reason), "{name}");
        release(&mut h, at);
        clear_message(&mut h);
        drop_outside(&mut h, &[&root.join(RED)]);
        assert!(message(&h).contains(outside_reason), "{name}: {}", message(&h));
        assert!(!says(&h, "Import model") && h.state().models.bindings.is_none());
        assert!(!h.state().editor.is_dirty() && entities(&h) == count, "{name}");
        assert!(!root.join("orr.packages.lock.json").exists());
    }
}
