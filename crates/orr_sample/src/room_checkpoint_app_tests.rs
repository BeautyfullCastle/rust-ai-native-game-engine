//! Production App with a real external checkpoint store, injected so tests do
//! not touch process-global XDG/HOME.
use super::*;
use crate::game_progress::{
    room_checkpoint::{RoomCheckpointKey, RoomCheckpointStore},
    ProgressPaths,
};
use crate::room_checkpoint::CheckpointSession;
use std::fs;

const ID: &str = "12345678-1234-4234-9234-123456789abc";
const CAPS: crate::room_project::RoomProjectCapabilities =
    crate::room_project::RoomProjectCapabilities { character: false };

fn create(temp: &tempfile::TempDir) -> PathBuf {
    let root = temp.path().join("project");
    crate::project_create::create(&crate::project_create::CreateOptions {
        output: root.clone(),
        template: crate::project_create::ROOM_UI_TEMPLATE.into(),
        seed: "room-checkpoint-app".into(),
    })
    .unwrap();
    root
}
fn declare(root: &Path, profile: &str) {
    let path = root.join("orr.project.json");
    let mut manifest: serde_json::Value = serde_json::from_slice(&fs::read(&path).unwrap()).unwrap();
    manifest["schema"] = 3.into();
    manifest["progress"] = serde_json::json!({"schema":1,"game_id":ID,"profile":profile});
    fs::write(&path, serde_json::to_vec_pretty(&manifest).unwrap()).unwrap();
}
fn open(root: &Path, support: crate::room_project::ProgressSupport) -> Result<PreparedProject, String> {
    PreparedProject::open_with_ui(root, CAPS, support, true)
}
fn key(project: &PreparedProject) -> RoomCheckpointKey {
    RoomCheckpointKey {
        game_id: project.checkpoint().unwrap().game_id_bytes().unwrap(),
        challenge: crate::room_progress_digest::challenge_digest(project),
    }
}
fn store(path: &Path, key: RoomCheckpointKey) -> RoomCheckpointStore {
    RoomCheckpointStore::open(ProgressPaths::from_directory(path.to_owned()).unwrap(), key).unwrap()
}
fn app(root: &Path, directory: &Path) -> App {
    let project = open(root, crate::room_project::ProgressSupport::WithCheckpoint).unwrap();
    let key = key(&project);
    let mut app = App::new(project).unwrap();
    app.checkpoint = Some(CheckpointSession::from_store(Ok(store(directory, key))));
    app
}
fn run(app: &App) -> RoomRun {
    *app.sim.frame().singleton::<RoomRun>()
}
/// Same scripted route as the clear-record tests: take the key at spawn.
fn take_key(app: &mut App) {
    app.step_authoritative(RoomInput { buttons: INTERACT, ..Default::default() }).unwrap();
    assert_eq!(run(app).key_collected, 1);
}

#[test]
fn checkpoint_admission_needs_explicit_checkpoint_consumer_and_never_feeds_clear_record() {
    let temp = tempfile::tempdir().unwrap();
    let root = create(&temp);
    declare(&root, "room-key-checkpoint-v1");
    for support in [
        crate::room_project::ProgressSupport::Unsupported,
        crate::room_project::ProgressSupport::MetadataOnly,
    ] {
        let error = open(&root, support).err().expect("checkpoint needs WithCheckpoint");
        assert!(error.contains("explicitly supported Room progress"), "{error}");
    }
    let error = PreparedProject::open_with_ui(&root, CAPS, crate::room_project::ProgressSupport::WithCheckpoint, false)
        .err()
        .expect("checkpoint cannot grant UI support");
    assert!(error.contains("UI only with explicit UI consumer support"), "{error}");
    let project = open(&root, crate::room_project::ProgressSupport::WithCheckpoint).unwrap();
    assert_eq!(project.checkpoint().unwrap().game_id, ID);
    assert!(project.clear_record().is_none());
    // The clear-record session must ignore a checkpoint identity.
    let app = App::new(project).unwrap();
    assert!(app.progress.status().contains("no authored identity"));
    assert!(app.checkpoint.is_none(), "App::new never opens storage");

    // A clear-record project is still admitted by both progress consumers.
    declare(&root, "room-escape-clear-v1");
    for support in [
        crate::room_project::ProgressSupport::MetadataOnly,
        crate::room_project::ProgressSupport::WithCheckpoint,
    ] {
        let project = open(&root, support).unwrap();
        assert!(project.checkpoint().is_none());
        assert_eq!(project.clear_record().unwrap().game_id, ID);
    }
}

#[test]
fn key_is_saved_once_and_resume_restores_only_the_key_at_spawn() {
    let temp = tempfile::tempdir().unwrap();
    let root = create(&temp);
    declare(&root, "room-key-checkpoint-v1");
    let directory = temp.path().join("external-checkpoint");
    let project_before = fs::read(root.join("orr.project.json")).unwrap();
    let mut first = app(&root, &directory);
    let checkpoint = first.checkpoint.as_ref().unwrap();
    assert!(!checkpoint.available());
    assert_eq!(checkpoint.status(), "No key checkpoint");
    assert!(!directory.exists(), "open must be read-only");
    // Walking without the key saves nothing.
    for _ in 0..10 {
        first.step_authoritative(RoomInput { move_x: 1, ..Default::default() }).unwrap();
    }
    assert!(!directory.exists());
    first.restart().unwrap();
    take_key(&mut first);
    assert_eq!(first.checkpoint.as_ref().unwrap().status(), "Key checkpoint saved");
    let saved = fs::read(directory.join("checkpoint.json")).unwrap();
    for _ in 0..60 {
        first.step_authoritative(RoomInput::default()).unwrap();
    }
    assert_eq!(fs::read(directory.join("checkpoint.json")).unwrap(), saved);

    // A new process: Resume rebuilds the authored scene and adds only the key.
    let mut second = app(&root, &directory);
    assert!(second.checkpoint.as_ref().unwrap().available());
    assert_eq!(run(&second), RoomRun::default());
    let spawn = second.project.scene().simulation().unwrap();
    second.apply_checkpoint_action(CheckpointAction::Resume).unwrap();
    assert_eq!(run(&second), RoomRun { key_collected: 1, ..RoomRun::default() });
    let mut expected = second.project.scene().simulation().unwrap();
    expected.frame_mut().set_singleton(RoomRun { key_collected: 1, ..RoomRun::default() });
    assert_eq!(second.sim.frame().to_bytes(), expected.frame().to_bytes());
    assert_eq!(second.sim.tick(), spawn.tick());
    assert_eq!(second.ui.as_ref().unwrap().screen(), crate::authored_ui::Screen::Playing);
    // Holding the restored key does not rewrite the store.
    second.step_authoritative(RoomInput::default()).unwrap();
    assert_eq!(fs::read(directory.join("checkpoint.json")).unwrap(), saved);
    assert_eq!(fs::read(root.join("orr.project.json")).unwrap(), project_before);
}

#[test]
fn new_game_clears_the_key_and_restart_keeps_it() {
    let temp = tempfile::tempdir().unwrap();
    let root = create(&temp);
    declare(&root, "room-key-checkpoint-v1");
    let directory = temp.path().join("external-checkpoint");
    let mut app = app(&root, &directory);
    take_key(&mut app);
    app.apply_checkpoint_action(CheckpointAction::Restart).unwrap();
    assert_eq!(run(&app), RoomRun::default());
    assert!(app.checkpoint.as_ref().unwrap().available(), "restart keeps the checkpoint");
    app.apply_checkpoint_action(CheckpointAction::Resume).unwrap();
    assert_eq!(run(&app).key_collected, 1);

    app.apply_checkpoint_action(CheckpointAction::NewGame).unwrap();
    assert_eq!(run(&app), RoomRun::default());
    let checkpoint = app.checkpoint.as_ref().unwrap();
    assert!(!checkpoint.available());
    assert_eq!(checkpoint.status(), "New Game: checkpoint cleared");
    assert!(!store(&directory, key(&app.project)).key_collected());
    // Resume is refused without a saved key and leaves the run alone.
    app.step_authoritative(RoomInput { move_x: 1, ..Default::default() }).unwrap();
    let before = app.sim.frame().to_bytes();
    app.apply_checkpoint_action(CheckpointAction::Resume).unwrap();
    assert_eq!(app.sim.frame().to_bytes(), before);
    // The next pickup saves again.
    app.restart().unwrap();
    take_key(&mut app);
    assert!(store(&directory, key(&app.project)).key_collected());
}

#[test]
fn failed_new_game_reset_keeps_current_run_and_checkpoint() {
    let temp = tempfile::tempdir().unwrap();
    let root = create(&temp);
    declare(&root, "room-key-checkpoint-v1");
    let directory = temp.path().join("external-checkpoint");
    let mut app = app(&root, &directory);
    take_key(&mut app);
    // Make the store read-only by planting a foreign-identity primary.
    let path = directory.join("checkpoint.json");
    let text = String::from_utf8(fs::read(&path).unwrap()).unwrap();
    fs::write(&path, text.replace("\"challenge\":\"", "\"challenge\":\"ff")).unwrap();
    let project = open(&root, crate::room_project::ProgressSupport::WithCheckpoint).unwrap();
    let key = key(&project);
    let mut reopened = App::new(project).unwrap();
    reopened.checkpoint = Some(CheckpointSession::from_store(Ok(store(&directory, key))));
    take_key(&mut reopened);
    let before = reopened.sim.frame().to_bytes();
    reopened.apply_checkpoint_action(CheckpointAction::NewGame).unwrap();
    assert_eq!(reopened.sim.frame().to_bytes(), before, "run is kept when reset fails");
    assert!(reopened.checkpoint.as_ref().unwrap().status().starts_with("Checkpoint not saved"));
}

#[test]
fn headless_route_never_opens_checkpoint_storage() {
    let temp = tempfile::tempdir().unwrap();
    let root = create(&temp);
    declare(&root, "room-key-checkpoint-v1");
    let project = open(&root, crate::room_project::ProgressSupport::WithCheckpoint).unwrap();
    let before: Vec<_> = fs::read_dir(temp.path()).unwrap().map(|e| e.unwrap().file_name()).collect();
    headless(&project, 30, RoomInput { buttons: INTERACT, ..Default::default() }, None).unwrap();
    let after: Vec<_> = fs::read_dir(temp.path()).unwrap().map(|e| e.unwrap().file_name()).collect();
    assert_eq!(before, after);
}

#[test]
fn title_and_menu_show_the_checkpoint_chooser_without_acting() {
    let temp = tempfile::tempdir().unwrap();
    let root = create(&temp);
    declare(&root, "room-key-checkpoint-v1");
    let directory = temp.path().join("external-checkpoint");
    let mut app = app(&root, &directory);
    let input = || egui::RawInput {
        screen_rect: Some(egui::Rect::from_min_size(egui::Pos2::ZERO, egui::vec2(1024.0, 768.0))),
        ..Default::default()
    };
    assert_eq!(app.ui.as_ref().unwrap().screen(), crate::authored_ui::Screen::Title);
    for _ in 0..3 {
        let outputs = app.ui_frame(input()).unwrap();
        assert_eq!(outputs.len(), 1);
        assert!(!outputs[0].shapes.is_empty(), "chooser is painted");
    }
    assert_eq!(app.ui.as_ref().unwrap().screen(), crate::authored_ui::Screen::Title);
    assert_eq!(run(&app), RoomRun::default());
    assert!(!directory.exists());
    app.apply_checkpoint_action(CheckpointAction::Restart).unwrap();
    assert_eq!(app.ui.as_ref().unwrap().screen(), crate::authored_ui::Screen::Playing);
    // Playing draws the authored HUD, not the chooser.
    assert_eq!(app.ui_frame(input()).unwrap().len(), 1);
    app.apply_checkpoint_action(CheckpointAction::Quit).unwrap();
    assert!(app.quit);
}
