//! The question asked before a path dialog replaces a scene with unsaved edits.
//!
//! A screenshot is written only when `ORR_OPEN_PROMPT_SHOT` names a PNG path.
#![allow(clippy::disallowed_types, clippy::float_arithmetic)]

mod common;

use std::path::{Path, PathBuf};

use common::*;
use egui_kittest::kittest::Queryable;
use egui_kittest::Harness;
use orr_editor::app::{Dialog, DialogKind};
use orr_editor::editor::{default_scene_path, Editor};
#[cfg(feature = "mesh-navigation")]
use orr_editor::game::EditorGame;
use orr_editor::{EditorApp, Owner};
use orr_remote::sample::spawn_phys_host;
use orr_remote::{Auth, LocalHost, ServerConfig};

const SAVE: &str = "Save and open";
const DISCARD: &str = "Open without saving";

struct Scenes {
    _folder: tempfile::TempDir,
    current: PathBuf,
    other: PathBuf,
}

impl Scenes {
    fn new() -> Scenes {
        let folder = tempfile::tempdir().unwrap();
        let current = folder.path().join("current.scene.yaml");
        let other = folder.path().join("other.scene.yaml");
        std::fs::copy(default_scene_path(), &current).unwrap();
        std::fs::copy(default_scene_path(), &other).unwrap();
        Scenes {
            _folder: folder,
            current,
            other,
        }
    }

    fn harness(&self, render: bool) -> Harness<'static, EditorApp> {
        harness_of(Editor::open(&self.current).expect("open the scene"), render)
    }
}

/// An editor attached to a host of its own that runs `scene` and saves to `path`.
fn attached(scene: &Path, path: Option<PathBuf>) -> (LocalHost, Editor) {
    let text = std::fs::read_to_string(scene).unwrap();
    let host = spawn_phys_host(text, path, ServerConfig::new(Auth::DevNoAuth)).expect("start the host");
    let mut editor = Editor::attach(host.url().expect("listening"), None).expect("attach");
    editor.sync();
    (host, editor)
}

fn harness_of(mut editor: Editor, render: bool) -> Harness<'static, EditorApp> {
    editor.sync();
    let builder = Harness::builder()
        .with_size([1100.0, 700.0])
        .with_step_dt(1.0 / 60.0);
    let builder = if render { builder.wgpu() } else { builder };
    let mut h = builder.build_eframe(move |_cc| EditorApp::new(editor, None));
    h.run_steps(2);
    h
}

fn edit_scene(h: &mut Harness<'_, EditorApp>) {
    let editor = &mut h.state_mut().editor;
    assert!(editor.select_named("body_05"));
    editor.sync();
    assert!(editor.set_field(&Owner::Component(BODY.into()), "pos.x", fixed(2)));
    editor.sync();
    assert!(editor.is_dirty());
    h.run_steps(4);
}

fn accept(h: &mut Harness<'_, EditorApp>, kind: DialogKind, path: &Path) {
    h.state_mut().ui.dialog = Some(Dialog {
        kind,
        text: path.display().to_string(),
    });
    h.run_steps(2);
    #[cfg(feature = "mesh-navigation")]
    let action = if kind == DialogKind::NewMesh {
        "Create"
    } else {
        "OK"
    };
    #[cfg(not(feature = "mesh-navigation"))]
    let action = "OK";
    h.get_by_label(action).click();
    h.run_steps(4);
}

fn answer(h: &mut Harness<'_, EditorApp>, button: &str) {
    h.get_by_label(button).click();
    h.run_steps(6);
}

fn asking(h: &Harness<'_, EditorApp>) -> bool {
    h.query_by_label(DISCARD).is_some()
}

fn shows_scene(h: &Harness<'_, EditorApp>, path: &Path) -> bool {
    h.state().editor.path().as_deref() == Some(path)
}

#[test]
fn a_clean_scene_opens_without_a_question() {
    let scenes = Scenes::new();
    let mut h = scenes.harness(false);
    accept(&mut h, DialogKind::Open, &scenes.other);
    assert!(!asking(&h));
    assert!(shows_scene(&h, &scenes.other));
    assert!(h.state().ui.dialog.is_none());
}

/// Without a pump in between: the host's state answer has not been read yet.
#[test]
fn the_opened_path_and_clean_state_show_at_once() {
    let scenes = Scenes::new();
    let mut h = scenes.harness(false);
    edit_scene(&mut h);
    let editor = &mut h.state_mut().editor;
    assert!(editor.open_path_discarding(&scenes.other));
    assert_eq!(editor.path().as_deref(), Some(scenes.other.as_path()));
    assert!(!editor.is_dirty());
    // The host agrees.
    editor.sync();
    assert_eq!(editor.path().as_deref(), Some(scenes.other.as_path()));
    assert!(!editor.is_dirty());
}

/// A host apart from the editor reads the scene text but keeps saving to its own file.
#[test]
fn an_attached_host_keeps_its_own_path_when_a_scene_is_opened() {
    let scenes = Scenes::new();
    let (_host, mut editor) = attached(&scenes.current, Some(scenes.current.clone()));
    assert!(editor.open_path(&scenes.other));
    assert_eq!(editor.path().as_deref(), Some(scenes.current.as_path()));
    assert!(!editor.is_dirty());
    editor.sync();
    assert_eq!(editor.path().as_deref(), Some(scenes.current.as_path()));
    assert!(!editor.is_dirty());
}

#[test]
fn save_and_open_without_a_file_keeps_the_edits_and_does_not_open() {
    let scenes = Scenes::new();
    let (_host, editor) = attached(&scenes.current, None);
    let mut h = harness_of(editor, false);
    edit_scene(&mut h);
    let edited = h.state().editor.checksum();
    accept(&mut h, DialogKind::Open, &scenes.other);
    assert!(asking(&h));
    answer(&mut h, SAVE);
    let editor = &mut h.state_mut().editor;
    let told = editor.log().iter().any(|m| m.error && m.text.contains("has no file yet"));
    assert!(told, "{:?}", editor.log());
    editor.sync();
    assert_eq!(editor.path(), None);
    assert!(editor.is_dirty());
    assert_eq!(editor.checksum(), edited);

    // The path dialog is back, and the other answer still opens.
    assert!(!asking(&h));
    assert!(h.state().ui.dialog.is_some());
    accept(&mut h, DialogKind::Open, &scenes.other);
    answer(&mut h, DISCARD);
    let editor = &mut h.state_mut().editor;
    editor.sync();
    assert!(!editor.is_dirty(), "{:?}", editor.log());
    assert_ne!(editor.checksum(), edited);
}

#[test]
fn cancel_escape_and_the_close_button_keep_the_edits() {
    let scenes = Scenes::new();
    let mut h = scenes.harness(false);
    edit_scene(&mut h);
    for cancel in ["Cancel", "escape", "Close window"] {
        accept(&mut h, DialogKind::Open, &scenes.other);
        assert!(asking(&h), "{cancel}");
        if cancel == "escape" {
            h.key_press(egui::Key::Escape);
            h.run_steps(4);
        } else {
            answer(&mut h, cancel);
        }
        assert!(!asking(&h), "{cancel}");
        assert!(h.state().ui.dialog.is_none(), "{cancel}");
        assert!(shows_scene(&h, &scenes.current), "{cancel}");
        assert!(h.state().editor.is_dirty(), "{cancel}");
    }
}

#[test]
fn enter_accepts_the_path_but_answers_nothing() {
    let scenes = Scenes::new();
    let mut h = scenes.harness(false);
    edit_scene(&mut h);
    h.state_mut().ui.dialog = Some(Dialog {
        kind: DialogKind::Open,
        text: scenes.other.display().to_string(),
    });
    h.run_steps(2);
    h.get_by_label("Scene path").click();
    h.run_steps(2);
    for _ in 0..3 {
        h.key_press(egui::Key::Enter);
        h.run_steps(4);
    }
    assert!(asking(&h));
    assert!(shows_scene(&h, &scenes.current));
    assert!(h.state().editor.is_dirty());
}

#[test]
fn open_without_saving_leaves_the_file_as_it_was() {
    let scenes = Scenes::new();
    let before = std::fs::read(&scenes.current).unwrap();
    let mut h = scenes.harness(false);
    edit_scene(&mut h);
    accept(&mut h, DialogKind::Open, &scenes.other);
    answer(&mut h, DISCARD);
    assert!(shows_scene(&h, &scenes.other));
    assert!(!h.state().editor.is_dirty());
    assert_eq!(std::fs::read(&scenes.current).unwrap(), before);
}

#[test]
fn save_and_open_writes_the_edits_first() {
    let shot = std::env::var_os("ORR_OPEN_PROMPT_SHOT");
    let scenes = Scenes::new();
    let before = std::fs::read(&scenes.current).unwrap();
    let mut h = scenes.harness(shot.is_some());
    edit_scene(&mut h);
    accept(&mut h, DialogKind::Open, &scenes.other);
    assert!(asking(&h));
    if let Some(path) = shot {
        h.render()
            .expect("render the editor window")
            .save(path)
            .expect("write the screenshot");
    }
    answer(&mut h, SAVE);
    assert!(shows_scene(&h, &scenes.other));
    assert_ne!(std::fs::read(&scenes.current).unwrap(), before);
}

#[test]
fn a_failed_save_keeps_the_edits_and_does_not_open() {
    let scenes = Scenes::new();
    let mut h = scenes.harness(false);
    edit_scene(&mut h);
    // A folder where the file was makes the write fail.
    std::fs::remove_file(&scenes.current).unwrap();
    std::fs::create_dir(&scenes.current).unwrap();
    accept(&mut h, DialogKind::Open, &scenes.other);
    answer(&mut h, SAVE);
    assert!(shows_scene(&h, &scenes.current));
    assert!(h.state().editor.is_dirty());
    let log = h.state().editor.log();
    assert!(
        log.iter().any(|m| m.text.contains("was not saved")),
        "{log:?}"
    );
}

#[test]
fn save_as_asks_nothing() {
    let scenes = Scenes::new();
    let mut h = scenes.harness(false);
    edit_scene(&mut h);
    let copy = scenes.current.with_file_name("copy.scene.yaml");
    accept(&mut h, DialogKind::SaveAs, &copy);
    assert!(!asking(&h));
    assert!(shows_scene(&h, &copy));
    assert!(!h.state().editor.is_dirty());
}

/// A mesh workspace host names its scene in canonical form.
#[cfg(feature = "mesh-navigation")]
fn assert_switched_to_mesh(h: &Harness<'_, EditorApp>, path: &Path) {
    let editor = &h.state().editor;
    let shown = editor.path().expect("a scene path");
    assert_eq!(
        std::fs::canonicalize(shown).unwrap(),
        std::fs::canonicalize(path).unwrap(),
        "{:?}",
        editor.log()
    );
    assert_eq!(editor.game(), EditorGame::MeshNavigation);
    assert!(!editor.is_dirty());
}

#[cfg(feature = "mesh-navigation")]
#[test]
fn new_and_open_mesh_scene_ask_too_and_act_on_the_answer() {
    for kind in [DialogKind::NewMesh, DialogKind::OpenMesh] {
        for button in [DISCARD, SAVE] {
            let scenes = Scenes::new();
            let before = std::fs::read(&scenes.current).unwrap();
            let mesh = scenes.current.with_file_name("mesh.scene.yaml");
            if kind == DialogKind::OpenMesh {
                let blank = default_scene_path().with_file_name("mesh_navigation_blank.scene.yaml");
                std::fs::copy(blank, &mesh).unwrap();
            }
            let mut h = scenes.harness(false);
            edit_scene(&mut h);
            accept(&mut h, kind, &mesh);
            assert!(asking(&h), "{kind:?}");
            answer(&mut h, button);
            assert_switched_to_mesh(&h, &mesh);
            let unchanged = std::fs::read(&scenes.current).unwrap() == before;
            assert_eq!(unchanged, button == DISCARD, "{kind:?} {button}");
        }
    }
}

#[test]
fn open_proposals_are_named_before_a_scene_is_opened() {
    let scenes = Scenes::new();
    let other = std::fs::read_to_string(&scenes.other).unwrap().replace("body_05", "body_five");
    std::fs::write(&scenes.other, other).unwrap();
    let mut h = scenes.harness(false);
    let begin = serde_json::json!({"label": "wait"});
    h.state_mut().editor.agent_client("claude").unwrap().call("proposal.begin", begin).unwrap();

    accept(&mut h, DialogKind::Open, &scenes.other);
    assert!(asking(&h));
    assert!(h.query_by_label_contains("1 open proposal(s)").is_some());
    answer(&mut h, "Cancel");
    assert!(shows_scene(&h, &scenes.current));

    accept(&mut h, DialogKind::Open, &scenes.other);
    answer(&mut h, SAVE);
    assert!(shows_scene(&h, &scenes.other), "{:?}", h.state().editor.log());
    let open = h.state_mut().editor.host_call("proposal.list", serde_json::Value::Null).unwrap();
    assert!(open["proposals"].as_array().unwrap().is_empty());
}
