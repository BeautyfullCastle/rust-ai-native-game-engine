//! A connected 2D game: a marker per entity with a position, picked and dragged in the viewport.
// Screen positions are view code.
#![allow(clippy::float_arithmetic)]

use super::*;
use egui_kittest::Harness;
use orr_editor::{EditorApp, Target};

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Reflect)]
struct Pos {
    #[reflect(range = "-5..=5")]
    pub x: FP,
    pub y: FP,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Reflect)]
struct Cell {
    pub x: i32,
    pub y: i32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Reflect)]
struct Coin {
    pub worth: u32,
}

struct Board;

impl Game for Board {
    type Input = u32;
    type Command = ();
    type Event = ();
    type Config = ();

    fn register(builder: &mut ComponentRegistryBuilder) {
        builder.register_component::<Pos>("Pos");
        builder.register_component::<Cell>("Cell");
        builder.register_component::<Coin>("Coin");
    }

    fn setup(_frame: &mut Frame, _config: &()) {}

    fn systems() -> Vec<Box<dyn System<Self>>> {
        fn_systems([walk])
    }
}

fn walk(ctx: &mut SimContext<Board>) {
    for (_, (pos,)) in ctx.frame.query::<(&mut Pos,)>() {
        pos.y += FP::ONE;
    }
}

fn types() -> TypeRegistry {
    let mut types = TypeRegistry::new();
    types.register_component::<Pos>("Pos");
    types.register_component::<Cell>("Cell");
    types.register_component::<Coin>("Coin");
    types
}

const LEVEL: &str = "schema: orr.scene/1
entities:
  e_00000001:
    name: hero
    Pos: { x: 0, y: 0 }
  e_00000002:
    name: coin
    Pos: { x: 2, y: 1 }
    Coin: { worth: 1 }
  e_00000003:
    name: tile
    Cell: { x: -3, y: 2 }
  e_00000004:
    name: rule
    Coin: { worth: 0 }
singletons: {}
";

fn window(url: &str) -> Harness<'static, EditorApp> {
    let editor = attach(url);
    let mut h = Harness::builder().with_size([1500.0, 900.0]).build_eframe(move |_cc| EditorApp::new(editor, None));
    settle(&mut h);
    h
}

fn settle(h: &mut Harness<'_, EditorApp>) {
    for _ in 0..3 {
        h.state_mut().editor.sync();
        h.run_steps(2);
    }
}

fn on_screen(h: &Harness<'_, EditorApp>, world: [f32; 2]) -> egui::Pos2 {
    let app = h.state();
    let at = app.editor.camera.world_to_screen(world, app.ui.viewport_px);
    app.ui.viewport_rect.expect("a viewport").min + egui::vec2(at[0], at[1]) / h.ctx.pixels_per_point()
}

fn place(h: &Harness<'_, EditorApp>, name: &str) -> Option<[f32; 2]> {
    h.state().editor.body_pos(&target_named(&h.state().editor, name))
}

fn drag(h: &mut Harness<'_, EditorApp>, from: [f32; 2], to: [f32; 2]) {
    let (from, to) = (on_screen(h, from), on_screen(h, to));
    h.drag_at(from);
    h.run_steps(2);
    for step in 1..=4 {
        h.hover_at(from + (to - from) * (step as f32 / 4.0));
        h.run_steps(2);
    }
    h.drop_at(to);
    settle(h);
}

fn near(at: Option<[f32; 2]>, want: [f32; 2]) -> bool {
    at.is_some_and(|at| (at[0] - want[0]).abs() < 0.05 && (at[1] - want[1]).abs() < 0.05)
}

#[test]
fn markers_are_picked_dragged_undone_and_saved() {
    let (_host, url, scene) = serve::<Board>("Board", LEVEL, types, "hosted_flat.scene.yaml");
    let mut h = window(&url);
    assert!(!h.state().editor.game().is_3d());
    assert_eq!(place(&h, "hero"), Some([0.0, 0.0]));
    assert_eq!(place(&h, "coin"), Some([2.0, 1.0]));
    assert_eq!(place(&h, "tile"), Some([-3.0, 2.0]));
    assert_eq!(place(&h, "rule"), None, "it has no position");

    // Every marker is on screen, and an empty spot is no marker.
    let rect = h.state().ui.viewport_rect.unwrap();
    for world in [[0.0, 0.0], [2.0, 1.0], [-3.0, 2.0]] {
        assert!(rect.contains(on_screen(&h, world)));
    }
    assert_eq!(h.state().editor.pick([1.0, -1.0]), None);
    let rule = target_named(&h.state().editor, "rule");
    h.state_mut().editor.select(Some(rule));
    settle(&mut h);
    assert!(!h.state_mut().editor.move_selected([1.0, 1.0]), "nothing to move");

    // One drag of two fields is one undo step.
    drag(&mut h, [2.0, 1.0], [-1.0, -2.0]);
    let coin: Target = target_named(&h.state().editor, "coin");
    assert_eq!(h.state().editor.selection(), Some(&coin));
    assert!(near(place(&h, "coin"), [-1.0, -2.0]), "{:?} {:?}", place(&h, "coin"), errors(&h.state().editor));
    assert_eq!(h.state().editor.history().entries.len(), 1);
    assert!(h.state_mut().editor.undo());
    settle(&mut h);
    assert_eq!(place(&h, "coin"), Some([2.0, 1.0]));

    // A grid cell takes whole numbers, and a limit of the type holds the marker back.
    drag(&mut h, [-3.0, 2.0], [-1.2, 0.8]);
    assert_eq!(place(&h, "tile"), Some([-1.0, 1.0]), "{:?}", errors(&h.state().editor));
    let hero = target_named(&h.state().editor, "hero");
    h.state_mut().editor.select(Some(hero));
    settle(&mut h);
    assert!(h.state_mut().editor.move_selected([9.0, 3.0]), "{:?}", errors(&h.state().editor));
    settle(&mut h);
    assert_eq!(place(&h, "hero"), Some([5.0, 3.0]));

    assert_eq!(errors(&h.state().editor), Vec::<&str>::new());
    assert!(h.state_mut().editor.save());
    let text = std::fs::read_to_string(&scene).unwrap();
    assert!(text.contains("Cell: { x: -1, y: 1 }") && text.contains("Pos: { x: 5, y: 3 }"), "{text}");
}

#[test]
fn markers_keep_their_size_on_screen_and_follow_the_running_game() {
    let (_host, url, _scene) = serve::<Board>("Board", LEVEL, types, "hosted_flat_play.scene.yaml");
    let mut h = window(&url);
    let reach = |h: &Harness<'_, EditorApp>| {
        let app = h.state();
        let step = 1.0 / app.editor.camera.pixels_per_unit(app.ui.viewport_px.0, app.ui.viewport_px.1);
        (0..40).take_while(|px| app.editor.pick([*px as f32 * step, 0.0]).is_some()).count()
    };
    let before = reach(&h);
    assert!((6..=14).contains(&before), "{before} pixels");
    h.state_mut().editor.camera.half_extent *= 8.0;
    h.run_steps(2);
    assert!(reach(&h).abs_diff(before) <= 1, "{} after {before}", reach(&h));

    h.state_mut().editor.step(3);
    settle(&mut h);
    assert_eq!(h.state().editor.mode(), Mode::Play);
    assert_eq!(place(&h, "hero"), Some([0.0, 3.0]));
    assert_eq!(place(&h, "tile"), Some([-3.0, 2.0]));
    h.state_mut().editor.stop();
    settle(&mut h);
    assert_eq!(place(&h, "hero"), Some([0.0, 0.0]));
}

#[test]
fn opening_another_level_shows_all_of_it() {
    let folder = tempfile::tempdir().unwrap();
    let far = folder.path().join("far.scene.yaml");
    std::fs::write(&far, LEVEL.replace("{ x: -3, y: 2 }", "{ x: 400, y: 300 }")).unwrap();
    let (_host, url, _) = serve_file::<Board>("Board", LEVEL, types, folder.path().join("level.scene.yaml"), true);
    let mut h = window(&url);
    assert!(h.state_mut().editor.open_path(&far));
    settle(&mut h);
    assert!(h.state().ui.viewport_rect.unwrap().contains(on_screen(&h, [400.0, 300.0])));
    // A later edit leaves the camera where the person put it.
    h.state_mut().editor.camera.center = [7.0, 7.0];
    assert!(h.state_mut().editor.spawn_entity());
    settle(&mut h);
    assert_eq!(h.state().editor.camera.center, [7.0, 7.0]);
}

/// A game without any position keeps the note that points to its own window.
#[test]
fn a_game_without_positions_has_no_2d_view() {
    let (_host, url, _scene) = serve::<Custom>("Custom", CUSTOM_LEVEL, custom_types, "hosted_no_flat.scene.yaml");
    let h = window(&url);
    use egui_kittest::kittest::Queryable;
    assert!(h.query_by_label_contains("no component with a 2D position").is_some());
}

/// Where the preview draws its markers, from left to right. `None` without a preview.
fn staged(h: &Harness<'_, EditorApp>) -> Option<Vec<[f32; 2]>> {
    let mut at: Vec<[f32; 2]> = h.state().editor.preview_bodies()?.iter().map(|body| body.pos).collect();
    at.sort_by(|a, b| a.partial_cmp(b).unwrap());
    Some(at)
}

#[test]
fn a_proposal_is_previewed_as_markers_and_follows_the_agent() {
    use egui_kittest::kittest::Queryable;
    use orr_editor::agent_ui::LBL_PREVIEW;
    let (_host, url, _scene) = serve::<Board>("Board", LEVEL, types, "hosted_flat_preview.scene.yaml");
    let mut agent = ErpClient::connect(&url, None).unwrap();
    let mut h = window(&url);
    let guid = |h: &Harness<'_, EditorApp>, name: &str| common::guid_named(&h.state().editor, name).to_string();
    let (hero, coin) = (guid(&h, "hero"), guid(&h, "coin"));
    let id = agent.call("proposal.begin", json!({"label": "tidy"})).unwrap()["id"].as_str().unwrap().to_string();
    let mut stage = |op: J| agent.call("proposal.apply", json!({"id": id, "ops": [op]})).unwrap();
    stage(json!({"op": "patch", "entity": hero, "component": "Pos", "path": "x", "value": 4}));
    settle(&mut h);
    h.get_by_label("Agent").click();
    h.run_steps(3);
    h.get_by_label(LBL_PREVIEW).click();
    settle(&mut h);
    assert_eq!(h.state().editor.previewing(), Some(id.as_str()), "{:?}", errors(&h.state().editor));
    assert_eq!(staged(&h), Some(vec![[-3.0, 2.0], [2.0, 1.0], [4.0, 0.0]]));
    assert_eq!(place(&h, "hero"), Some([0.0, 0.0]), "the level itself is unchanged");

    // The change is marked: more lines than the same markers without a preview.
    let lines = |h: &Harness<'_, EditorApp>| h.state().editor.viewport_list(h.state().ui.viewport_px, &[]).lines.len();
    let shown = lines(&h);

    // The markers of the preview keep their size on screen too.
    let radius = |h: &Harness<'_, EditorApp>| h.state().editor.preview_bodies().unwrap()[0].style.size;
    let before = radius(&h);
    h.state_mut().editor.camera.half_extent *= 4.0;
    h.run_steps(2);
    assert!((radius(&h) / before - 4.0).abs() < 0.01);

    // A drag in the viewport edits nothing while the picture is not the level.
    drag(&mut h, [2.0, 1.0], [0.0, -2.0]);
    assert_eq!(place(&h, "coin"), Some([2.0, 1.0]));
    assert!(h.state().editor.history().entries.is_empty());

    // The agent goes on: the picture follows without another click.
    stage(json!({"op": "despawn", "entity": coin}));
    settle(&mut h);
    assert_eq!(staged(&h), Some(vec![[-3.0, 2.0], [4.0, 0.0]]));

    h.get_by_label(LBL_PREVIEW).click();
    settle(&mut h);
    assert_eq!(staged(&h), None);
    assert!(lines(&h) < shown);

    // Accepting it takes the preview away and leaves its result in the level.
    h.get_by_label(LBL_PREVIEW).click();
    settle(&mut h);
    assert!(staged(&h).is_some());
    agent.call("proposal.accept", json!({"id": id})).unwrap();
    settle(&mut h);
    assert_eq!(h.state().editor.previewing(), None);
    assert_eq!(place(&h, "hero"), Some([4.0, 0.0]));
    assert!(h.state().editor.rows().iter().all(|row| row.name.as_deref() != Some("coin")));
    assert_eq!(errors(&h.state().editor), Vec::<&str>::new());
}

/// Play hides the preview; a change made meanwhile is in the picture after Stop.
#[test]
fn a_preview_comes_back_after_play() {
    let (_host, url, _scene) = serve::<Board>("Board", LEVEL, types, "hosted_flat_preview_play.scene.yaml");
    let mut agent = ErpClient::connect(&url, None).unwrap();
    let mut h = window(&url);
    let hero = common::guid_named(&h.state().editor, "hero").to_string();
    let id = agent.call("proposal.begin", json!({"label": "lift"})).unwrap()["id"].as_str().unwrap().to_string();
    let mut stage = |y: i32| agent.call("proposal.apply", json!({"id": id, "ops": [{"op": "patch", "entity": hero, "component": "Pos", "path": "y", "value": y}]})).unwrap();
    stage(3);
    settle(&mut h);
    assert!(h.state_mut().editor.set_preview(Some(id.clone())), "{:?}", errors(&h.state().editor));
    settle(&mut h);
    assert!(staged(&h).unwrap().contains(&[0.0, 3.0]));
    h.state_mut().editor.step(1);
    settle(&mut h);
    assert_eq!(h.state().editor.previewing(), None);
    stage(4);
    settle(&mut h);
    h.state_mut().editor.stop();
    settle(&mut h);
    assert_eq!(h.state().editor.previewing(), Some(id.as_str()));
    assert!(staged(&h).unwrap().contains(&[0.0, 4.0]));
    assert_eq!(errors(&h.state().editor), Vec::<&str>::new());
}

/// A user's 2D physics game, with one thing that is no body.
struct Pit;

impl Game for Pit {
    type Input = u32;
    type Command = ();
    type Event = ();
    type Config = ();

    fn register(builder: &mut ComponentRegistryBuilder) {
        builder.register_component::<Pos>("Pos");
        orr_physics::register(builder);
        orr_physics::register_joints(builder);
    }

    fn setup(_frame: &mut Frame, _config: &()) {}

    fn systems() -> Vec<Box<dyn System<Self>>> {
        vec![Box::new(orr_physics::PhysicsSystem::new(|_| ()))]
    }
}

fn pit_types() -> TypeRegistry {
    let mut types = TypeRegistry::new();
    types.register_component::<Pos>("Pos");
    orr_physics::register_reflect(&mut types);
    orr_physics::register_joints_reflect(&mut types);
    types
}

/// The crate stands on end, so its shape is 1 wide and 3 high. It also has the game's own `Pos`.
fn pit_level() -> String {
    let body = |pos: &str, angle: &str, kind: &str| {
        let mass = if kind == "dynamic" { 1 } else { 0 };
        format!("{{ pos: {pos}, angle: {angle}, vel: [0, 0], omega: 0, inv_mass: {mass}, inv_inertia: {mass}, linear_damping: 0, angular_damping: 0, kind: {kind} }}")
    };
    let collider = |shape: &str| format!("{{ shape: {shape}, friction: 0.5, restitution: 0, flags: [], layer: 1, mask: 4294967295 }}");
    format!(
        "schema: orr.scene/1
entities:
  e_00000001:
    name: crate
    Pos: {{ x: -4, y: -4 }}
    orr_physics::Body: {}
    orr_physics::Collider: {}
  e_00000002:
    name: pebble
    orr_physics::Body: {}
    orr_physics::Collider: {}
  e_00000003:
    name: floor
    orr_physics::Body: {}
    orr_physics::Collider: {}
  e_00000004:
    name: goal
    Pos: {{ x: 4, y: 0 }}
  e_00000005:
    name: rod
    orr_physics::Joint: {{ a: e_00000003, b: e_00000001, anchor_a: [0, 0.5], anchor_b: [1, 0], length: 5.5, kind: rod, flags: [], lower: 0, upper: 0, motor_speed: 0, max_motor_torque: 0 }}
singletons: {{}}
",
        body("[0, 4]", "1.5708", "dynamic"),
        collider("{ kind: box, half_extents: [1.5, 0.5] }"),
        body("[3, 4]", "0", "dynamic"),
        collider("{ kind: circle, radius: 0.05 }"),
        body("[0, -1]", "0", "static"),
        collider("{ kind: box, half_extents: [12, 0.5] }"),
    )
}

#[test]
fn physics_bodies_are_drawn_as_their_colliders() {
    use egui_kittest::kittest::Queryable;
    use orr_sample::editor_view::Outline;
    let (_host, url, _scene) = serve::<Pit>("Pit", &pit_level(), pit_types, "hosted_pit.scene.yaml");
    let mut h = window(&url);
    assert!(!h.state().editor.game().is_3d());
    assert_eq!(errors(&h.state().editor), Vec::<&str>::new());
    let outline = |h: &Harness<'_, EditorApp>, name: &str| {
        let ed = &h.state().editor;
        let entity = ed.row_of(&target_named(ed, name)).unwrap().entity;
        ed.bodies().iter().find(|body| body.entity == entity).unwrap().outline.clone()
    };
    let picked = |h: &Harness<'_, EditorApp>, at: [f32; 2]| h.state().editor.pick(at).map(|target| h.state().editor.row_of(&target).unwrap().name.clone().unwrap());

    // The whole floor is on screen, not only its center.
    let rect = h.state().ui.viewport_rect.unwrap();
    for x in [-12.0, 12.0] {
        assert!(rect.contains(on_screen(&h, [x, -1.0])));
    }
    // The body places the crate, not the `Pos` next to it, and its angle counts.
    assert_eq!(place(&h, "crate"), Some([0.0, 4.0]));
    assert!(matches!(outline(&h, "crate"), Outline::Polygon(points) if points.len() == 4));
    assert_eq!(picked(&h, [0.0, 5.4]).as_deref(), Some("crate"));
    assert_eq!(picked(&h, [1.2, 4.0]), None);
    assert_eq!(picked(&h, [-11.5, -1.0]).as_deref(), Some("floor"));

    // A collider too small to see is a marker, until the camera is near enough.
    assert!(matches!(outline(&h, "pebble"), Outline::Circle { radius } if radius > 0.1), "{:?}", outline(&h, "pebble"));
    let whole = h.state().editor.camera;
    h.state_mut().editor.camera.half_extent = 0.2;
    h.run_steps(2);
    assert!(matches!(outline(&h, "pebble"), Outline::Circle { radius } if (radius - 0.05).abs() < 0.001));
    h.state_mut().editor.camera = whole;
    h.run_steps(2);
    assert!(matches!(outline(&h, "pebble"), Outline::Circle { radius } if radius > 0.1));
    assert!(matches!(outline(&h, "goal"), Outline::Circle { .. }));

    // The joint goes from the top of the floor to the upper half of the crate.
    let joint = h.state().editor.joints()[0];
    let close = |a: [f32; 2], b: [f32; 2]| (a[0] - b[0]).abs() < 0.01 && (a[1] - b[1]).abs() < 0.01;
    assert!(close(joint.a, [0.0, -0.5]) && close(joint.b, [0.0, 5.0]), "{joint:?}");
    let rod = target_named(&h.state().editor, "rod");
    h.state_mut().editor.select(Some(rod));
    settle(&mut h);
    drag(&mut h, [0.0, -0.5], [2.0, -0.5]);
    assert!(close(h.state().editor.joints()[0].a, [2.0, -0.5]), "{:?} {:?}", h.state().editor.joints(), errors(&h.state().editor));
    let joint = h.state().editor.joints()[0];
    assert!((joint.length.unwrap() - 2.0_f32.hypot(5.5)).abs() < 0.001, "the rod still fits: {joint:?}");
    assert_eq!(h.state().editor.history().entries.len(), 1);

    // A press anywhere on the shape drags the body.
    drag(&mut h, [0.0, 3.0], [-2.0, 4.0]);
    assert!(near(place(&h, "crate"), [-2.0, 5.0]), "{:?} {:?}", place(&h, "crate"), errors(&h.state().editor));
    assert_eq!(h.state().editor.history().entries.len(), 2);

    // The picture follows the running game.
    h.state_mut().editor.step(20);
    settle(&mut h);
    assert_eq!(h.state().editor.mode(), Mode::Play);
    assert!(place(&h, "pebble").unwrap()[1] < 3.9, "{:?}", place(&h, "pebble"));
    assert_eq!(h.state().editor.joints().len(), 1);
    h.state_mut().editor.stop();
    settle(&mut h);
    assert_eq!(place(&h, "pebble"), Some([3.0, 4.0]));

    // A proposal is drawn the same way: a wider crate and no pebble.
    let mut agent = ErpClient::connect(&url, None).unwrap();
    let guid = |h: &Harness<'_, EditorApp>, name: &str| common::guid_named(&h.state().editor, name).to_string();
    let (block, pebble) = (guid(&h, "crate"), guid(&h, "pebble"));
    let id = agent.call("proposal.begin", json!({"label": "widen"})).unwrap()["id"].as_str().unwrap().to_string();
    let ops = json!([
        {"op": "patch", "entity": block, "component": "orr_physics::Collider", "path": "shape", "value": {"kind": "circle", "radius": 2}},
        {"op": "despawn", "entity": pebble},
        {"op": "patch", "entity": guid(&h, "rod"), "component": "orr_physics::Joint", "path": "anchor_a", "value": [-3, 0.5]},
    ]);
    agent.call("proposal.apply", json!({"id": id, "ops": ops})).unwrap();
    settle(&mut h);
    h.get_by_label("Agent").click();
    h.run_steps(3);
    h.get_by_label(orr_editor::agent_ui::LBL_PREVIEW).click();
    settle(&mut h);
    let staged = h.state().editor.preview_bodies().expect("a preview").to_vec();
    assert_eq!(staged.len(), 3);
    assert!(staged.iter().any(|body| matches!(body.outline, Outline::Circle { radius } if (radius - 2.0).abs() < 0.001)));
    // The joint too: at its staged place, with a ghost at the one it has now.
    let (now, staged) = (h.state().editor.joints()[0], h.state().editor.preview_joints().expect("a preview")[0]);
    assert!(close(now.a, [2.0, -0.5]) && close(staged.a, [-3.0, -0.5]) && close(staged.b, now.b), "{now:?} {staged:?}");
    let list = h.state().editor.viewport_list((800, 600), &[]);
    let colors = |joint: &orr_editor::game::JointView| -> Vec<[f32; 4]> { list.lines.iter().filter(|line| line.a == joint.a && line.b == joint.b).map(|line| line.color).collect() };
    assert_eq!(colors(&staged), [orr_editor::viewport::PREVIEW_CHANGED]);
    assert_eq!(colors(&now), [orr_editor::viewport::PREVIEW_GHOST]);
    assert_eq!(errors(&h.state().editor), Vec::<&str>::new());
}
