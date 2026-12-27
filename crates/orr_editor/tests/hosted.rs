//! `orr_editor --connect` to a game the editor was not compiled with: the types come from the host,
//! the entities from `world.query`, and every edit goes through the host's document.
#![allow(clippy::disallowed_types)]

mod common;
#[path = "hosted/flat.rs"]
mod flat;
#[path = "hosted/spatial.rs"]
mod spatial;

use std::path::PathBuf;

use bytemuck::{Pod, Zeroable};
use common::{field, fixed, target_named};
use orr_edit::EditorDoc;
use orr_editor::editor::{Editor, Mode};
use orr_editor::Owner;
use orr_fp::{FPQuat, FPVec2, FPVec3, FP};
use orr_physics3d::PhysicsSystem;
use orr_reflect::{Kind, Reflect, TypeRegistry, Value};
use orr_remote::{Auth, ErpClient, GameHooks, LocalHost, ServerConfig};
use orr_sim::{fn_systems, ComponentRegistryBuilder, Entity, Frame, Game, SimContext, Simulation, System};
use serde_json::{json, Value as J};

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Reflect)]
struct Aim {
    pub strength: FP,
    pub bias: i32,
    pub extra: u32,
}

/// Every field kind a user's component can have.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Reflect)]
struct Stats {
    #[reflect(range = "0..=100")]
    pub hp: u32,
    #[reflect(bool)]
    pub armed: u32,
    #[reflect(enumeration = "idle=0,chase=1,flee=2")]
    pub mood: u32,
    #[reflect(flags = "fast=1,flying=4")]
    pub traits: u32,
    #[reflect(range = "0..=20")]
    pub speed: FP,
    pub home: FPVec2,
    pub spot: FPVec3,
    pub route: [FPVec2; 2],
    pub aim: Aim,
    pub target: Entity,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Reflect)]
struct Clock {
    pub ticks: u32,
}

struct Custom;

impl Game for Custom {
    type Input = u32;
    type Command = ();
    type Event = ();
    type Config = ();

    fn register(builder: &mut ComponentRegistryBuilder) {
        builder.register_component::<Stats>("Stats");
        builder.register_component::<Aim>("Aim");
        builder.register_singleton::<Clock>("Clock");
    }

    fn setup(_frame: &mut Frame, _config: &()) {}

    fn systems() -> Vec<Box<dyn System<Self>>> {
        fn_systems([count])
    }
}

fn count(ctx: &mut SimContext<Custom>) {
    ctx.frame.singleton_mut::<Clock>().ticks += 1;
}

fn custom_types() -> TypeRegistry {
    let mut types = TypeRegistry::new();
    types.register_component::<Stats>("Stats");
    types.register_component::<Aim>("Aim");
    types.register_singleton::<Clock>("Clock");
    types
}

/// A user's 3D game: physics bodies, and nothing else the editor knows by name.
struct Rolling;

impl Game for Rolling {
    type Input = u32;
    type Command = ();
    type Event = ();
    type Config = ();

    fn register(builder: &mut ComponentRegistryBuilder) {
        orr_physics3d::register(builder);
        orr_gfx::register(builder);
    }

    fn setup(_frame: &mut Frame, _config: &()) {}

    fn systems() -> Vec<Box<dyn System<Self>>> {
        vec![Box::new(PhysicsSystem::new())]
    }
}

fn rolling_types() -> TypeRegistry {
    let mut types = TypeRegistry::new();
    orr_physics3d::register_reflect(&mut types);
    orr_gfx::register_reflect(&mut types);
    types
}

const CUSTOM_LEVEL: &str = "schema: orr.scene/1
entities:
  e_00000001:
    name: hero
    Stats: { hp: 10, armed: false, mood: idle, traits: [], speed: 1.5, home: [1, 2], spot: [0, 0, 0], route: [[0, 0], [0, 0]], aim: { strength: 0, bias: 0, extra: 0 }, target: null }
  e_00000002:
    name: mark
    Aim: { strength: 2, bias: 0, extra: 0 }
singletons:
  Clock: { ticks: 0 }
";

const ROLLING_LEVEL: &str = "schema: orr.scene/1
entities:
  e_00000001:
    name: floor
    orr_physics3d::Body: { pos: [0, -0.5, 0], rot: { kind: unit, x: 0, y: 0, z: 0, w: 1 }, vel: [0, 0, 0], omega: [0, 0, 0], inv_mass: 0, inv_inertia: [0, 0, 0], linear_damping: 0, angular_damping: 0, kind: static }
    orr_physics3d::Collider: { shape: { kind: box, half_extents: [8, 0.5, 8] }, restitution: 0, friction: 0.5, layer: 1, mask: 4294967295 }
  e_00000002:
    name: crate
    orr_physics3d::Body: { pos: [2, 3, 0], rot: { kind: unit, x: 0, y: 0, z: 0, w: 1 }, vel: [0, 0, 0], omega: [0, 0, 0], inv_mass: 1, inv_inertia: [6, 6, 6], linear_damping: 0, angular_damping: 0, kind: dynamic }
    orr_physics3d::Collider: { shape: { kind: box, half_extents: [0.5, 0.5, 0.5] }, restitution: 0, friction: 0.5, layer: 1, mask: 4294967295 }
";

/// A host like the one of `--erp`: it says it runs its user's own game, under the given name.
fn serve<G: Game + 'static>(name: &'static str, level: &str, types: fn() -> TypeRegistry, file: &str) -> (LocalHost, String, PathBuf) {
    serve_file::<G>(name, level, types, common::temp_path(file), false)
}

/// `folder`: clients may name the other levels next to `scene`.
fn serve_file<G: Game + 'static>(name: &'static str, level: &str, types: fn() -> TypeRegistry, scene: PathBuf, folder: bool) -> (LocalHost, String, PathBuf) {
    std::fs::write(&scene, level).unwrap();
    let path = scene.clone();
    let host = LocalHost::spawn::<G>(move || {
        let mut cfg = ServerConfig::new(Auth::DevNoAuth);
        cfg.limits.scene_path = Some(path.clone());
        cfg.limits.allow_scene_folder = folder;
        cfg.limits.game = GameHooks { user_game: true, ..GameHooks::new(name) };
        let text = std::fs::read_to_string(&path).map_err(|e| e.to_string())?;
        let doc = EditorDoc::from_yaml(&text, types(), Simulation::<G>::build_registry(), 1).map_err(|e| e.to_string())?;
        Ok((doc, cfg))
    })
    .expect("start the host");
    let url = host.url().expect("listening").to_string();
    (host, url, scene)
}

fn attach(url: &str) -> Editor {
    let mut ed = Editor::attach(url, None).expect("attach");
    ed.sync();
    assert_eq!(ed.down(), None);
    ed
}

fn stats(ed: &mut Editor, agent: &mut ErpClient, path: &str) -> J {
    let guid = common::guid_named(ed, "hero").to_string();
    agent.call("world.get", json!({"entity": guid, "component": "Stats", "path": path})).unwrap()["value"].clone()
}

fn errors(ed: &Editor) -> Vec<&str> {
    ed.log().iter().filter(|m| m.error).map(|m| m.text.as_str()).collect()
}

#[test]
fn a_game_of_ones_own_is_read_edited_undone_and_saved() {
    let (_host, url, scene) = serve::<Custom>("Custom", CUSTOM_LEVEL, custom_types, "hosted_edit.scene.yaml");
    let mut agent = ErpClient::connect(&url, None).unwrap();
    let mut ed = attach(&url);
    assert!(ed.game().is_hosted() && !ed.game().is_3d(), "{:?}", ed.game());
    assert_eq!(errors(&ed), Vec::<&str>::new());
    assert_eq!(ed.rows().len(), 2);
    let Kind::Struct { fields, .. } = ed.types().get("Stats").unwrap().desc().kind.clone() else { panic!("Stats is a struct") };
    let kind = |name: &str| fields.iter().find(|f| f.name == name).unwrap_or_else(|| panic!("no field {name}")).ty.kind.clone();
    assert!(matches!(kind("hp"), Kind::Int { range, .. } if range.max == Some(100)));
    assert!(matches!(kind("armed"), Kind::Bool { .. }));
    assert!(matches!(kind("mood"), Kind::Enum { .. }));
    assert!(matches!(kind("traits"), Kind::Flags { .. }));
    assert!(matches!(kind("speed"), Kind::Fixed { .. }));
    assert!(matches!(kind("home"), Kind::Vec2 { .. }));
    assert!(matches!(kind("spot"), Kind::Vec3 { .. }));
    assert!(matches!(kind("route"), Kind::Array { len: 2, .. }));
    assert!(matches!(kind("aim"), Kind::Struct { .. }));
    assert!(matches!(kind("target"), Kind::Entity));

    assert!(ed.select_named("hero"));
    ed.sync();
    let stats_of = Owner::Component("Stats".into());
    let v2 = |x: i32, y: i32| FPVec2::new(FP::from_int(x), FP::from_int(y));
    let mark = common::guid_named(&ed, "mark");
    let edits: [(&str, Value, J); 9] = [
        ("hp", Value::Int(55), json!(55)),
        ("armed", Value::Bool(true), json!(true)),
        ("mood", Value::Enum("flee".into()), json!("flee")),
        ("traits", Value::Flags(vec!["flying".into()]), json!(["flying"])),
        ("speed", fixed(7), json!(7)),
        ("home", Value::Vec2(v2(3, 4)), json!([3, 4])),
        ("spot", Value::Vec3(FPVec3::new(FP::ONE, FP::from_int(2), FP::from_int(3))), json!([1, 2, 3])),
        ("route[1]", Value::Vec2(v2(5, 6)), json!([5, 6])),
        ("aim.bias", Value::Int(-4), json!(-4)),
    ];
    for (path, value, shown) in &edits {
        assert!(ed.set_field(&stats_of, path, value.clone()), "{path}: {:?}", errors(&ed));
        ed.sync();
        assert_eq!(&stats(&mut ed, &mut agent, path), shown, "{path}");
    }
    assert!(ed.set_field(&stats_of, "target", Value::EntityGuid(Some(mark.to_string()))));
    ed.sync();
    assert_eq!(stats(&mut ed, &mut agent, "target"), json!(mark.to_string()));
    let hero = target_named(&ed, "hero");
    assert_eq!(field(&mut ed, &hero, "Stats", "mood"), Value::Enum("flee".into()));

    // The host holds the limits of the type, and the editor shows its refusal.
    assert!(!ed.set_field(&stats_of, "hp", Value::Int(101)));
    assert_eq!(stats(&mut ed, &mut agent, "hp"), json!(55));

    assert!(ed.set_field(&Owner::Singleton("Clock".into()), "ticks", Value::Int(9)), "{:?}", errors(&ed));

    // Components and entities.
    assert!(ed.add_component("Aim"), "{:?}", errors(&ed));
    ed.sync();
    assert!(ed.row_of(&hero).unwrap().components.iter().any(|c| c == "Aim"));
    assert!(ed.remove_component("Aim"), "{:?}", errors(&ed));
    assert!(ed.spawn_entity(), "{:?}", errors(&ed));
    ed.sync();
    assert_eq!(ed.rows().len(), 3);
    assert!(ed.add_component("Stats"), "{:?}", errors(&ed));
    assert!(ed.delete_selected(), "{:?}", errors(&ed));
    ed.sync();
    assert_eq!(ed.rows().len(), 2);
    assert!(ed.undo());
    ed.sync();
    assert_eq!(ed.rows().len(), 3);
    assert!(ed.redo());
    ed.sync();
    assert_eq!(ed.rows().len(), 2);

    // This host keeps to its own level file (an older engine, or a game on another machine).
    assert!(!ed.save_as(&scene.with_extension("other.yaml")));
    assert!(!ed.open_path(&scene.with_extension("other.yaml")));
    assert!(ed.is_dirty());
    assert!(ed.save(), "{:?}", errors(&ed));
    ed.sync();
    assert!(!ed.is_dirty());
    let text = std::fs::read_to_string(&scene).unwrap();
    assert!(text.contains("hp: 55") && text.contains("ticks: 9"), "{text}");
    // A second start reads the saved level.
    let types = custom_types();
    EditorDoc::from_yaml(&text, types, Simulation::<Custom>::build_registry(), 1).expect("the saved level loads");
}

#[test]
fn another_level_of_the_game_is_saved_and_opened() {
    let folder = tempfile::tempdir().unwrap();
    let first = folder.path().join("level.scene.yaml");
    let second = folder.path().join("second.scene.yaml");
    let (_host, url, _) = serve_file::<Custom>("Custom", CUSTOM_LEVEL, custom_types, first.clone(), true);
    let mut ed = attach(&url);
    let stats_of = Owner::Component("Stats".into());
    let hero = target_named(&ed, "hero");
    assert!(ed.select_named("hero"));
    ed.sync();
    assert!(ed.set_field(&stats_of, "hp", Value::Int(55)));

    // A bare name is a level next to the game's own, and Save goes on with it.
    assert!(ed.save_as(std::path::Path::new("second.scene.yaml")), "{:?}", errors(&ed));
    ed.sync();
    assert_eq!(ed.path(), Some(second.clone()));
    assert!(!ed.is_dirty());
    assert!(ed.select_named("hero"));
    ed.sync();
    assert!(ed.set_field(&stats_of, "hp", Value::Int(56)));
    assert!(ed.save(), "{:?}", errors(&ed));
    assert!(std::fs::read_to_string(&second).unwrap().contains("hp: 56"));
    assert_eq!(std::fs::read_to_string(&first).unwrap(), CUSTOM_LEVEL);

    // The first level again: refused over an unsaved edit, then read and written as itself.
    assert!(ed.spawn_entity());
    ed.sync();
    assert!(!ed.open_path(&first));
    assert!(ed.open_path_discarding(&first), "{:?}", errors(&ed));
    ed.sync();
    assert_eq!((ed.path(), ed.rows().len(), ed.is_dirty()), (Some(first.clone()), 2, false));
    assert_eq!(field(&mut ed, &hero, "Stats", "hp"), Value::Int(10));
    assert!(!ed.save_as(&second), "another level is not replaced");
    assert!(std::fs::read_to_string(&second).unwrap().contains("hp: 56"));

    // The game plays the level that is open.
    assert!(ed.open_path(&second), "{:?}", errors(&ed));
    ed.step(3);
    ed.sync();
    assert_eq!(ed.mode(), Mode::Play);
    assert_eq!(field(&mut ed, &hero, "Stats", "hp"), Value::Int(56));
    assert!(!ed.open_path(&first), "not while it plays");
    ed.stop();

    // A file that is no level of this game changes nothing.
    let bad = folder.path().join("bad.scene.yaml");
    std::fs::write(&bad, CUSTOM_LEVEL.replace("Stats:", "Unknown:")).unwrap();
    ed.sync();
    assert!(!ed.open_path(&bad));
    ed.sync();
    assert_eq!((ed.path(), ed.rows().len()), (Some(second), 2));
}

#[test]
fn play_locks_editing_and_shows_the_running_values() {
    let (_host, url, _scene) = serve::<Custom>("Custom", CUSTOM_LEVEL, custom_types, "hosted_play.scene.yaml");
    let mut ed = attach(&url);
    let ticks = |ed: &Editor| match ed.singletons().iter().find(|(n, _)| n == "Clock").map(|(_, v)| v) {
        Some(Value::Struct(fields)) => fields[0].1.clone(),
        other => panic!("no clock: {other:?}"),
    };
    ed.step(5);
    ed.sync();
    assert_eq!(ed.mode(), Mode::Play, "{:?}", errors(&ed));
    assert_eq!(ed.sim().head_tick, 5);
    assert_eq!(ed.timeline().map(|t| t.tick), Some(5));
    assert_eq!(ticks(&ed), Value::Int(5));
    assert!(!ed.spawn_entity());
    ed.play();
    let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while ed.sim().head_tick < 30 {
        assert!(std::time::Instant::now() < end, "the game does not run: {:?}", ed.sim());
        ed.pump();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    ed.pause();
    ed.sync();
    assert_eq!(ticks(&ed), Value::Int(ed.sim().head_tick as i128));
    ed.stop();
    ed.sync();
    assert_eq!(ed.mode(), Mode::Edit, "{:?}", errors(&ed));
    assert_eq!(ticks(&ed), Value::Int(0));
}

#[test]
fn a_game_with_an_engine_name_is_still_read_from_the_host() {
    let (_host, url, _scene) = serve::<Custom>("Arena", CUSTOM_LEVEL, custom_types, "hosted_name.scene.yaml");
    let ed = attach(&url);
    assert!(ed.game().is_hosted());
    assert!(ed.types().get("Stats").is_some());
}

#[test]
fn a_game_with_bodies_is_drawn_and_picked_in_3d() {
    let (_host, url, _scene) = serve::<Rolling>("Rolling", ROLLING_LEVEL, rolling_types, "hosted_3d.scene.yaml");
    let mut ed = attach(&url);
    assert!(ed.game().is_hosted() && ed.game().is_3d(), "{:?}", ed.game());
    assert_eq!(errors(&ed), Vec::<&str>::new());
    let crate_row = ed.rows().iter().find(|r| r.name.as_deref() == Some("crate")).unwrap().entity;
    let pose = |ed: &Editor| ed.yard_frame().poses.iter().find(|p| p.0 == crate_row).map(|p| p.1).expect("the crate has a pose");
    assert_eq!(ed.yard_frame().items.len(), 2);
    assert_eq!(pose(&ed).pos.to_array(), [2.0, 3.0, 0.0]);

    // A click on the crate selects the host's entity.
    let size = (800, 600);
    let at = ed.presentation_camera3d(size).unwrap().world_to_screen(pose(&ed).pos.to_array(), size).expect("on screen");
    assert_eq!(ed.pick3d(at, size), Some(target_named(&ed, "crate")));

    // A move by the gizmo's route is one edit of the document and the picture follows.
    assert!(ed.select_named("crate"));
    ed.sync();
    assert!(ed.set_yard_transform(FPVec3::new(FP::from_int(-2), FP::from_int(3), FP::ONE), [FPQuat::IDENTITY.x, FPQuat::IDENTITY.y, FPQuat::IDENTITY.z, FPQuat::IDENTITY.w]), "{:?}", errors(&ed));
    ed.sync();
    assert_eq!(pose(&ed).pos.to_array(), [-2.0, 3.0, 1.0]);
    assert_eq!(ed.history().entries.len(), 1);

    // While the game runs the picture follows the queried values.
    ed.step(30);
    ed.sync();
    assert!(pose(&ed).pos.y < 3.0, "the crate fell: {:?}", pose(&ed));
    ed.stop();
    ed.sync();
    assert_eq!(pose(&ed).pos.to_array(), [-2.0, 3.0, 1.0]);
}

#[test]
fn a_host_that_goes_away_is_said_once_and_nothing_spins() {
    let (host, url, _scene) = serve::<Custom>("Custom", CUSTOM_LEVEL, custom_types, "hosted_gone.scene.yaml");
    let mut ed = attach(&url);
    drop(host);
    let end = std::time::Instant::now() + std::time::Duration::from_secs(10);
    while ed.down().is_none() {
        assert!(std::time::Instant::now() < end, "the loss was not noticed");
        ed.pump();
        std::thread::sleep(std::time::Duration::from_millis(5));
    }
    for _ in 0..50 {
        ed.pump();
    }
    assert_eq!(errors(&ed).iter().filter(|m| m.contains("disconnected")).count(), 1, "{:?}", errors(&ed));
    assert!(!ed.restart());
    assert!(errors(&ed).iter().any(|m| m.contains("--erp")), "{:?}", errors(&ed));
}
