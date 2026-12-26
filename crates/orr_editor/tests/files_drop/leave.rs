//! Closing the window or opening another scene while a model import is asked or running.

use std::sync::Arc;

use egui::{ViewportCommand, ViewportEvent, ViewportId};
use orr_editor::app::{Dialog, DialogKind};

use super::import::{click, finish, packages, RED};
use super::refusals::{fixture, start_held};
use super::*;

/// Presses the window's close button. True when the editor refused it.
fn close_is_refused(h: &mut App) -> bool {
    let viewport = h.input_mut().viewports.entry(ViewportId::ROOT).or_default();
    viewport.events.push(ViewportEvent::Close);
    h.step();
    let commands = &h.output().viewport_output[&ViewportId::ROOT].commands;
    let refused = commands.contains(&ViewportCommand::CancelClose);
    h.input_mut().viewports.entry(ViewportId::ROOT).or_default().events.clear();
    h.run_steps(2);
    refused
}

/// File > Open scene with `path`, accepted.
fn open_other(h: &mut App, path: &Path) {
    let text = path.display().to_string();
    h.state_mut().ui.dialog = Some(Dialog { kind: DialogKind::Open, text });
    h.run_steps(3);
    click(h, "OK");
    settle(h);
}

#[test]
fn closing_is_free_while_asking_and_refused_while_running() {
    let (_dir, root, _, mut h) = fixture();
    let at = screen(&h, FLOOR);
    drop_on(&mut h, RED, at);
    assert!(!close_is_refused(&mut h), "nothing is installed or edited yet");
    click(&mut h, "Cancel");

    let gate = Arc::default();
    let held = start_held(&mut h, &gate);
    assert!(close_is_refused(&mut h));
    assert!(says(&h, "Close blocked"));
    drop(held);
    finish(&mut h);
    assert_eq!(packages(&root).len(), 1, "{}", message(&h));
}

#[test]
fn another_scene_closes_the_question() {
    let (_dir, root, _, mut h) = fixture();
    let at = screen(&h, FLOOR);
    drop_on(&mut h, RED, at);
    open_other(&mut h, &root.join(OTHER_SCENE));
    assert_eq!(h.state().editor.path(), Some(root.join(OTHER_SCENE)));
    assert!(!says(&h, "Import model"), "it cannot import into the old scene");
    assert!(message(&h).contains("another scene was opened"), "{}", message(&h));
    assert!(!root.join("orr.packages.lock.json").exists());
}

#[test]
fn another_scene_waits_for_a_running_import() {
    let (_dir, root, scene, mut h) = fixture();
    let gate = Arc::default();
    let held = start_held(&mut h, &gate);
    open_other(&mut h, &root.join(OTHER_SCENE));
    assert_eq!(h.state().editor.path(), Some(scene.clone()));
    assert!(message(&h).contains("Wait for the model import"), "{}", message(&h));
    click(&mut h, "Cancel");
    drop(held);
    finish(&mut h);
    assert_eq!(packages(&root).len(), 1, "{}", message(&h));
    assert!(message(&h).contains("Connected") || entities(&h) == 4, "{}", message(&h));
}
