//! A previewed proposal draws its staged scene: bound models follow it and nothing of the level changes.
use super::*;
use orr_editor::agent_ui::LBL_PREVIEW;
use orr_editor::viewport::{PREVIEW_CHANGED, PREVIEW_GHOST};
use orr_editor::viewport3d::YardFrame;

const BODY: &str = "orr_physics3d::Body";

fn call(h: &mut Harness<'_, EditorApp>, method: &str, params: serde_json::Value) -> serde_json::Value {
    let answer = h.state_mut().editor.agent_client("claude").unwrap().call(method, params).unwrap();
    settle(h);
    answer
}

fn drawn(app: &EditorApp) -> Vec<[f32; 3]> {
    app.models.placements(&app.editor).iter().map(|placement| placement.instance.translation).collect()
}

fn has_shape_at(yard: &YardFrame, at: [f32; 3]) -> bool {
    yard.items.iter().any(|item| item.transform.pos.to_array() == at)
}

fn marks(app: &EditorApp, color: [f32; 4]) -> Vec<[f32; 3]> {
    app.editor.preview_marks3d().iter().filter(|mark| mark.color == color).map(|mark| mark.item.transform.pos.to_array()).collect()
}

/// Runs frames until `done`: the staged frame and its rows come in separate answers.
fn until(h: &mut Harness<'_, EditorApp>, what: &str, done: impl Fn(&EditorApp) -> bool) {
    let end = Instant::now() + Duration::from_secs(5);
    while !done(h.state()) {
        assert!(Instant::now() < end, "{what}: models {:?}, marks {:?}", drawn(h.state()), h.state().editor.preview_marks3d());
        std::thread::sleep(Duration::from_millis(1));
        h.step();
    }
}

#[test]
fn a_bound_model_follows_the_proposal_and_leaves_with_its_entity() {
    let temp = tempfile::tempdir().unwrap();
    let scene = install_and_scene(temp.path());
    let mut h = headless(&scene);
    assert!(h.state_mut().editor.select_named("box_right"));
    settle(&mut h);
    assign_direct(h.state_mut());
    assert_eq!(drawn(h.state()), [[2.0, 3.0, 0.0]]);
    let guid = h.state().editor.selected_guid().unwrap().to_string();
    let checksum = h.state().editor.checksum();

    let id = call(&mut h, "proposal.begin", json!({"label": "move"}))["id"].as_str().unwrap().to_owned();
    call(&mut h, "proposal.apply", json!({"id": id, "ops": [{"op": "patch", "entity": guid, "component": BODY, "path": "pos", "value": [-4, 5, 1]}]}));
    h.get_by_label("Agent").click();
    h.run_steps(3);
    h.get_by_label(LBL_PREVIEW).click();
    until(&mut h, "the moved model", |app| drawn(app) == [[-4.0, 5.0, 1.0]]);
    until(&mut h, "the marks", |app| marks(app, PREVIEW_CHANGED) == [[-4.0, 5.0, 1.0]]);
    let app = h.state();
    assert_eq!(marks(app, PREVIEW_GHOST), [[2.0, 3.0, 0.0]], "a ghost at the old place");
    assert!(has_shape_at(app.editor.shown_yard_frame(), [-4.0, 5.0, 1.0]));
    assert!(has_shape_at(app.editor.yard_frame(), [2.0, 3.0, 0.0]), "the level itself is unchanged");
    assert!(app.editor.staged_yard().unwrap().look.is_some());

    // An entity spawned and one removed in the same step: handles may be reused, the model may not.
    call(&mut h, "proposal.apply", json!({"id": id, "ops": [{"op": "despawn", "entity": guid}, {"op": "spawn", "name": "extra", "components": {}}]}));
    until(&mut h, "the model of the removed entity", |app| app.editor.staged_yard().is_some() && drawn(app).is_empty());
    until(&mut h, "the ghost", |app| marks(app, PREVIEW_GHOST) == [[2.0, 3.0, 0.0]]);

    h.get_by_label(LBL_PREVIEW).click();
    settle(&mut h);
    let app = h.state();
    assert!(app.editor.staged_yard().is_none() && app.editor.preview_marks3d().is_empty());
    assert_eq!(drawn(app), [[2.0, 3.0, 0.0]]);
    assert_eq!(app.editor.checksum(), checksum);
}

#[test]
fn the_viewport_shows_the_proposal_and_then_the_level_again() {
    if !gpu_available() {
        return;
    }
    let temp = tempfile::tempdir().unwrap();
    let scene = install_and_scene(temp.path());
    let level = editor(&scene);
    let mut h = Harness::builder().with_size([1500.0, 900.0]).with_step_dt(1.0 / 60.0).wgpu().build_eframe(move |cc| EditorApp::new(level, cc.wgpu_render_state.clone()));
    assert!(h.state_mut().editor.select_named("box_right"));
    settle(&mut h);
    assign_direct(h.state_mut());
    let guid = h.state().editor.selected_guid().unwrap().to_string();
    let id = call(&mut h, "proposal.begin", json!({"label": "move"}))["id"].as_str().unwrap().to_owned();
    call(&mut h, "proposal.apply", json!({"id": id, "ops": [{"op": "patch", "entity": guid, "component": BODY, "path": "pos", "value": [-1, 3, 3]}]}));
    h.get_by_label("Agent").click();
    h.run_steps(3);
    h.render().unwrap();
    let before = viewport_pixels(&h, "proposal-off");
    h.get_by_label(LBL_PREVIEW).click();
    until(&mut h, "the moved model", |app| drawn(app) == [[-1.0, 3.0, 3.0]]);
    h.run_steps(2);
    h.render().unwrap();
    assert_ne!(viewport_pixels(&h, "proposal-on"), before, "the staged scene is drawn");
    h.get_by_label(LBL_PREVIEW).click();
    settle(&mut h);
    h.render().unwrap();
    assert_eq!(viewport_pixels(&h, "proposal-off-again"), before, "the level is back");
}

/// Syncs until `done`: the host announces a proposal of an agent on its own time.
fn sync_until(editor: &mut Editor, what: &str, done: impl Fn(&Editor) -> bool) {
    let end = Instant::now() + Duration::from_secs(5);
    while !done(editor) {
        assert!(Instant::now() < end, "{what} of {:?}: {:?}, items {:?}", editor.game(), editor.status(), editor.staged_yard().map(|yard| &yard.items));
        editor.sync();
        std::thread::sleep(Duration::from_millis(1));
    }
}

#[test]
fn the_other_3d_yards_draw_their_proposals_too() {
    for game in [EditorGame::ViewYard3D, EditorGame::HullYard] {
        let mut editor = Editor::open_game(&game.default_scene_path(), game).unwrap();
        editor.sync();
        let (guid, entity, old) = editor
            .rows()
            .iter()
            .find_map(|row| {
                let item = editor.yard_frame().items.iter().find(|item| item.entity == row.entity)?;
                Some((row.guid.as_ref()?.to_string(), row.entity, item.transform.pos.to_array()))
            })
            .expect("a drawn entity");
        let agent = editor.agent_client("claude").unwrap();
        let id = agent.call("proposal.begin", json!({"label": "move"})).unwrap()["id"].as_str().unwrap().to_owned();
        agent.call("proposal.apply", json!({"id": id, "ops": [{"op": "patch", "entity": guid, "component": BODY, "path": "pos", "value": [40, 50, 60]}]})).unwrap();
        sync_until(&mut editor, "the proposal", |editor| editor.proposals().iter().any(|p| p.id == id));
        assert!(editor.set_preview(Some(id)), "{game:?}");
        sync_until(&mut editor, "the staged scene", |editor| {
            // A static box is drawn as its top face, so the height may differ from the body's.
            editor.staged_yard().is_some_and(|yard| yard.items.iter().any(|item| (item.transform.pos.x, item.transform.pos.z) == (40.0, 60.0)))
        });
        let live = editor.yard_frame().items.iter().find(|item| item.entity == entity).unwrap();
        assert_eq!(live.transform.pos.to_array(), old, "{game:?}");
    }
}

#[cfg(feature = "room-project")]
fn room() -> Editor {
    use orr_sample::room_project;
    let simulation = orr_sim::Simulation::<orr_sample::room_game::RoomEscapeV1>::new(orr_sample::room_game::RoomConfig, 60, room_project::SEED);
    let text = orr_reflect::Scene::unbake(&room_project::types(), simulation.frame(), None).unwrap().to_yaml();
    let scene = std::env::temp_dir().join("room.scene.yaml");
    Editor::start(&orr_editor::HostSpec::PreparedRoom { scene, text, listen: None, debug_hooks: false }).unwrap()
}

#[cfg(all(feature = "room-project", feature = "navigation", feature = "terrain-physics", feature = "mesh-hazards"))]
#[test]
fn games_without_a_staged_view_say_so_at_the_button() {
    let mut editors = vec![room()];
    for game in [EditorGame::TerrainYard3D, EditorGame::NavigationYard3D, EditorGame::MeshNavigation] {
        editors.push(Editor::open_game(&game.default_scene_path().canonicalize().unwrap(), game).unwrap());
    }
    for mut editor in editors {
        let game = editor.game();
        let begun = editor.agent_client("claude").unwrap().call("proposal.begin", json!({"label": "look"})).unwrap();
        let id = begun["id"].as_str().unwrap().to_owned();
        sync_until(&mut editor, "the proposal", |editor| editor.proposals().iter().any(|p| p.id == id));
        let mut h = Harness::builder().with_size([1500.0, 900.0]).build_eframe(move |_| EditorApp::new(editor, None));
        h.run_steps(3);
        h.get_by_label("Agent").click();
        h.run_steps(3);
        assert!(h.get_by_label(LBL_PREVIEW).accesskit_node().is_disabled(), "{game:?}");
        h.get_by_label(LBL_PREVIEW).hover();
        h.run_steps(60);
        assert!(h.query_by_label_contains("cannot draw proposals of this game yet").is_some(), "{game:?} says why");
        let editor = &mut h.state_mut().editor;
        assert!(!editor.set_preview(Some(id)), "{game:?}");
        assert_eq!(editor.previewing(), None);
    }
}
