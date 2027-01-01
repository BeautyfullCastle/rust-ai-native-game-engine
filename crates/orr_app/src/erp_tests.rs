//! `--erp`: a user's game with its own components, reached over a loopback socket the way `orr` does.

use std::path::{Path, PathBuf};
use std::time::{Duration, Instant};

use bytemuck::{Pod, Zeroable};
use orr_bridge::Bridge;
use orr_reflect::{Reflect, TypeRegistry};
use orr_remote::ErpClient;
use orr_session::{ControlOp, PlayConfig, PlaySession};
use orr_sim::{fn_systems, player_signals, ComponentRegistryBuilder, Frame, Game, PlayerSignal, PlayerSlot, Players, SimContext, System};
use serde_json::{json, Value as J};

use crate::app::{read_scene, App, SceneSource};
use crate::cli::Args;
use crate::erp::Tools;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Reflect)]
struct Walker {
    x: i32,
    step: i32,
}

#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug, Pod, Zeroable)]
struct Push {
    dx: i32,
}

struct Walk;

impl Game for Walk {
    type Input = Push;
    type Command = ();
    type Event = ();
    type Config = ();

    fn register(builder: &mut ComponentRegistryBuilder) {
        builder.register_component::<Walker>("Walker");
    }

    fn setup(_frame: &mut Frame, _config: &()) {}

    fn systems() -> Vec<Box<dyn System<Self>>> {
        let mut systems = vec![player_signals::<Self>()];
        systems.extend(fn_systems![walk]);
        systems
    }
}

/// An announced player gets a walker, so that a missing announcement shows in the entities.
impl Players for Walk {
    type Player = u32;

    fn on_player(frame: &mut Frame, signal: PlayerSignal<u32>) {
        if let PlayerSignal::Added { .. } = signal {
            let e = frame.spawn();
            frame.add(e, Walker { x: 1000, step: 0 });
        }
    }
}

fn walk(ctx: &mut SimContext<Walk>) {
    let dx = ctx.inputs.input(PlayerSlot(0)).dx;
    for (_, (walker,)) in ctx.frame.query::<(&mut Walker,)>() {
        walker.x += walker.step + dx;
    }
}

fn types(types: &mut TypeRegistry) {
    types.register_component::<Walker>("Walker");
}

const LEVEL: &str = "# my level\nschema: orr.scene/1\nentities:\n  e_00000001:\n    name: hero\n    Walker: { x: 10, step: 1 }\n";

fn level() -> (tempfile::TempDir, PathBuf) {
    write_level(LEVEL)
}

fn write_level(text: &str) -> (tempfile::TempDir, PathBuf) {
    let folder = tempfile::tempdir().unwrap();
    let path = folder.path().join("level.scene.yaml");
    std::fs::write(&path, text).unwrap();
    (folder, path)
}

fn start(path: &Path, line: &str) -> Result<Tools<Walk>, String> {
    let args = Args::parse(line.split_whitespace().map(String::from)).unwrap();
    App::<Walk>::new().scene(path, types).build_tools(&args).map_err(|e| e.to_string())
}

/// Waits for the window's side to see what `ready` asks for.
fn wait(tools: &mut Tools<Walk>, ready: impl Fn(&orr_bridge::Snapshot) -> bool) -> orr_bridge::Snapshot {
    let end = Instant::now() + Duration::from_secs(10);
    loop {
        tools.report().unwrap();
        if let Some(snapshot) = tools.snapshot().filter(|s| ready(s)) {
            return snapshot;
        }
        assert!(Instant::now() < end, "the window did not get the frame");
        std::thread::sleep(Duration::from_millis(2));
    }
}

fn playing(s: &orr_bridge::Snapshot) -> bool {
    s.timeline().is_some_and(|t| t.playing)
}

fn client(tools: &Tools<Walk>) -> ErpClient {
    ErpClient::connect(tools.url(), None).unwrap()
}

fn walker_x(c: &mut ErpClient) -> i64 {
    c.call("world.get", json!({"entity": "e_00000001", "component": "Walker", "path": "x"})).unwrap()["value"].as_i64().unwrap()
}

#[test]
fn a_running_game_is_read_changed_saved_and_reopened() {
    let (_folder, path) = level();
    let mut tools = start(&path, "--erp 127.0.0.1:0 --erp-dev").unwrap();
    assert!(tools.url().starts_with("ws://127.0.0.1:"), "{}", tools.url());
    wait(&mut tools, |s| playing(s) && s.tick() > 2);
    let mut c = client(&tools);
    let found = c.call("world.query", json!({"with": ["Walker"]})).unwrap();
    // The level's walker and the one of the announced player.
    assert_eq!(found["total"], 2, "{found}");
    assert_eq!(c.call("rpc.discover", J::Null).unwrap()["engine"]["game"], "Walk");

    // While it plays the level cannot change; stopped, the window shows the level.
    assert!(c.call_err("tx.begin", json!({"label": "x"})).message.contains("sim.stop"));
    c.call("sim.stop", J::Null).unwrap();
    wait(&mut tools, |s| s.timeline().is_none());
    assert!(!tools.has_unsaved_edits());
    c.call("world.patch", json!({"entity": "e_00000001", "component": "Walker", "path": "x", "value": 77})).unwrap();
    assert_eq!(walker_x(&mut c), 77);
    assert!(tools.has_unsaved_edits());
    c.call("history.undo", J::Null).unwrap();
    assert_eq!(walker_x(&mut c), 10);
    c.call("history.redo", J::Null).unwrap();
    let saved = c.call("scene.save", json!({"write": true})).unwrap();
    assert_eq!(saved["dirty"], false);
    assert!(!tools.has_unsaved_edits());
    let text = std::fs::read_to_string(&path).unwrap();
    assert!(text.contains("# my level") && text.contains("x: 77"), "{text}");
    drop(tools);

    let mut again = start(&path, "--erp 127.0.0.1:0 --erp-dev").unwrap();
    wait(&mut again, playing);
    let mut c = client(&again);
    c.call("sim.stop", J::Null).unwrap();
    assert_eq!(walker_x(&mut c), 77);
}

#[test]
fn a_tool_saves_a_second_level_and_the_game_runs_it() {
    let (folder, path) = level();
    let mut tools = start(&path, "--erp 127.0.0.1:0 --erp-dev").unwrap();
    wait(&mut tools, playing);
    let mut c = client(&tools);
    c.call("sim.stop", J::Null).unwrap();
    c.call("world.patch", json!({"entity": "e_00000001", "component": "Walker", "path": "x", "value": 500})).unwrap();
    c.call("scene.save", json!({"write": true, "path": "second.scene.yaml"})).unwrap();
    assert!(!tools.has_unsaved_edits());
    assert_eq!(std::fs::read_to_string(&path).unwrap(), LEVEL);
    let second = folder.path().join("second.scene.yaml");
    let text = std::fs::read_to_string(&second).unwrap();
    assert!(text.contains("x: 500"), "{text}");

    c.call("scene.load", json!({"text": LEVEL, "path": path.display().to_string()})).unwrap();
    assert_eq!(walker_x(&mut c), 10);
    c.call("scene.load", json!({"text": text, "path": second.display().to_string()})).unwrap();
    c.call("sim.start", json!({"run": true})).unwrap();
    wait(&mut tools, |s| playing(s) && s.tick() > 2);
    assert!(walker_x(&mut c) > 500);

    // Not for a client that cannot edit, and not at all for a host other machines reach.
    let open = start(&path, "--erp 0.0.0.0:0 --erp-token bob:s3cret:all").unwrap();
    let port = open.url().rsplit(':').next().unwrap().to_string();
    let mut bob = ErpClient::connect(&format!("ws://127.0.0.1:{port}"), Some("s3cret")).unwrap();
    assert!(bob.call("sim.state", J::Null).unwrap().get("scene_folder").is_none());
}

#[test]
fn play_pause_and_step_run_the_same_game_as_an_offline_run() {
    let (_folder, path) = level();
    let mut tools = start(&path, "--erp 127.0.0.1:0 --erp-dev").unwrap();
    wait(&mut tools, playing);
    let mut c = client(&tools);
    c.call("sim.stop", J::Null).unwrap();
    c.call("sim.start", J::Null).unwrap();
    let state = c.call("sim.step", json!({"n": 40})).unwrap();

    let (scene, registry) = read_scene::<Walk>(&SceneSource { path: path.clone(), register: types, levels: Vec::new() }).unwrap();
    let mut offline = PlaySession::<Walk>::from_setup(PlayConfig::new(1, 42, 60), |frame| {
        scene.bake(&registry, frame).unwrap();
    });
    offline.announce_players_with(|_| Vec::new()).unwrap();
    offline.control(ControlOp::Step(40));
    assert_eq!(state["checksum"], format!("0x{:016x}", offline.frame().checksum()));

    // Paused: the window's input waits for the next tick.
    let before = walker_x(&mut c);
    wait(&mut tools, |s| s.tick() == 40 && !playing(s));
    tools.set_input(PlayerSlot(0), Push { dx: 5 }).unwrap();
    let end = Instant::now() + Duration::from_secs(10);
    while walker_x(&mut c) - before <= 1 {
        c.call("sim.step", J::Null).unwrap();
        assert!(Instant::now() < end, "the input did not arrive");
    }
    c.call("sim.play", J::Null).unwrap();
    wait(&mut tools, playing);
    assert!(tools.set_paused(true));
    wait(&mut tools, |s| !playing(s));
}

/// A game with physics bodies, as the 3D template of `orr new` has.
struct Fall;

impl Game for Fall {
    type Input = Push;
    type Command = ();
    type Event = ();
    type Config = ();

    fn register(builder: &mut ComponentRegistryBuilder) {
        orr_physics3d::register(builder);
    }

    fn setup(_frame: &mut Frame, _config: &()) {}

    fn systems() -> Vec<Box<dyn System<Self>>> {
        vec![Box::new(orr_physics3d::PhysicsSystem::new())]
    }
}

const BALL: &str = "schema: orr.scene/1\nentities:\n  e_00000001:\n    name: ball\n    orr_physics3d::Body: { pos: [0, 3, 0], rot: { kind: unit, x: 0, y: 0, z: 0, w: 1 }, vel: [0, 0, 0], omega: [0, 0, 0], inv_mass: 1, inv_inertia: [10, 10, 10], linear_damping: 0, angular_damping: 0, kind: dynamic }\n    orr_physics3d::Collider: { shape: { kind: sphere, radius: 0.5 }, restitution: 0, friction: 0.5, layer: 1, mask: 4294967295 }\n";

#[test]
fn a_physics_level_runs_and_replays_as_it_does_offline() {
    let (_folder, path) = write_level(BALL);
    let args = Args::parse(["--erp", "127.0.0.1:0", "--erp-dev"].map(String::from)).unwrap();
    let tools = App::<Fall>::new().scene(&path, orr_physics3d::register_reflect).build_tools(&args).unwrap();
    let mut c = ErpClient::connect(tools.url(), None).unwrap();
    // A session that the window started may not be there yet.
    let _ = c.call("sim.stop", J::Null);
    c.call("sim.start", J::Null).unwrap();
    let state = c.call("sim.step", json!({"n": 90})).unwrap();

    let (scene, registry) = read_scene::<Fall>(&SceneSource { path: path.clone(), register: orr_physics3d::register_reflect, levels: Vec::new() }).unwrap();
    let mut offline = PlaySession::<Fall>::from_setup(PlayConfig::new(1, 42, 60), |frame| {
        scene.bake(&registry, frame).unwrap();
    });
    offline.announce_players_with(|_| Vec::new()).unwrap();
    offline.control(ControlOp::Step(90));
    assert_eq!(state["checksum"], format!("0x{:016x}", offline.frame().checksum()));

    c.call("sim.stop", J::Null).unwrap();
    let report = c.call("verify.self", json!({"inputs": {"kind": "last_play"}, "checks": ["recording_matches"]})).unwrap();
    assert_eq!(report["passed"], true, "{report}");
}

#[test]
fn a_tool_that_leaves_a_transaction_open_changes_nothing() {
    let (_folder, path) = level();
    let mut tools = start(&path, "--erp 127.0.0.1:0 --erp-dev").unwrap();
    wait(&mut tools, playing);
    let mut leaver = client(&tools);
    leaver.call("sim.stop", J::Null).unwrap();
    leaver.call("tx.begin", json!({"label": "half"})).unwrap();
    leaver.call("world.patch", json!({"entity": "e_00000001", "component": "Walker", "path": "x", "value": 500})).unwrap();
    drop(leaver);
    let mut c = client(&tools);
    let end = Instant::now() + Duration::from_secs(10);
    while c.call("sim.state", J::Null).unwrap()["in_tx"] == true {
        assert!(Instant::now() < end);
        std::thread::sleep(Duration::from_millis(5));
    }
    assert_eq!(walker_x(&mut c), 10);
    assert_eq!(c.call("history.list", J::Null).unwrap()["entries"], json!([]));
}

#[test]
fn tokens_and_the_loopback_rule_are_those_of_the_other_hosts() {
    let (_folder, path) = level();
    let refused = |line: &str| start(&path, line).err().expect("must be refused");
    assert!(refused("--erp 0.0.0.0:0 --erp-dev").contains("only allowed on a loopback address"));
    assert!(refused("--erp 127.0.0.1:0 --erp-token nonsense").contains("name:token:caps"));
    let args = Args::parse(["--erp", "--erp-dev"].map(String::from)).unwrap();
    let no_level = App::<Walk>::new().build_tools(&args).err().expect("no level").to_string();
    assert!(no_level.contains(".scene("), "{no_level}");

    let tools = start(&path, "--erp 127.0.0.1:0 --erp-token reader:s3cret:read").unwrap();
    assert!(ErpClient::connect(tools.url(), None).and_then(|mut c| c.call("world.query", J::Null)).is_err());
    let mut reader = ErpClient::connect(tools.url(), Some("s3cret")).unwrap();
    reader.call("world.query", J::Null).unwrap();
    assert_eq!(reader.call_err("sim.stop", J::Null).data.as_ref().unwrap()["required"], "sim_control");
    assert_eq!(reader.call_err("scene.save", json!({"write": true})).data.as_ref().unwrap()["required"], "scene_edit");
}

/// A key held while a tool stops and starts the game still moves the player of the new session.
#[test]
fn a_held_input_reaches_the_session_that_a_tool_starts_again() {
    // The level's walker does not move by itself, so that every step is the input.
    let (_folder, path) = write_level(&LEVEL.replace("step: 1", "step: 0"));
    let mut tools = start(&path, "--erp 127.0.0.1:0 --erp-dev").unwrap();
    wait(&mut tools, playing);
    let mut c = client(&tools);
    tools.set_input(PlayerSlot(0), Push { dx: 5 }).unwrap();
    let end = Instant::now() + Duration::from_secs(10);
    while walker_x(&mut c) == 10 {
        assert!(Instant::now() < end, "the first input did not arrive");
    }

    // At once, as a script does: the window may see no frame of the stopped game.
    c.call("sim.pause", J::Null).unwrap();
    wait(&mut tools, |s| !playing(s) && s.tick() > 0);
    let before = tools.sessions();
    c.call("sim.stop", J::Null).unwrap();
    c.call("sim.start", J::Null).unwrap();
    assert_eq!(walker_x(&mut c), 10);
    let end = Instant::now() + Duration::from_secs(10);
    while tools.sessions() == before || !tools.snapshot().is_some_and(|s| s.timeline().is_some_and(|t| t.tick == 0)) {
        assert!(Instant::now() < end, "the window did not notice the new session");
        std::thread::sleep(Duration::from_millis(2));
    }

    // What the window does then: it sends the held input again.
    tools.set_input(PlayerSlot(0), Push { dx: 5 }).unwrap();
    let end = Instant::now() + Duration::from_secs(5);
    while walker_x(&mut c) == 10 {
        c.call("sim.step", J::Null).unwrap();
        assert!(Instant::now() < end, "the held input did not reach the new session");
    }
    tools.report().unwrap();
}
