//! `--host` and `--connect` with a scene file: the join code of the app against a server on this PC.

use std::collections::BTreeMap;
use std::time::Instant;

use bytemuck::{Pod, Zeroable};
use orr_bridge::Bridge;
use orr_reflect::{Reflect, TypeRegistry};
use orr_sim::{fn_systems, ComponentRegistryBuilder, Frame, SimContext, System};
use orr_testgame::roster::RosterInput;

use super::*;
use crate::app::SceneSource;

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Reflect)]
struct Dot {
    x: i32,
}

struct Dots;

impl Game for Dots {
    type Input = RosterInput;
    type Command = ();
    type Event = ();
    type Config = ();

    fn register(builder: &mut ComponentRegistryBuilder) {
        builder.register_component::<Dot>("Dot");
        orr_sim::level::register(builder);
    }

    fn setup(_frame: &mut Frame, _config: &()) {}

    fn systems() -> Vec<Box<dyn System<Self>>> {
        fn_systems![walk]
    }
}

/// Moves every dot by what the two players press, so both inputs show in the checksum. At 100 the next level starts.
fn walk(ctx: &mut SimContext<Dots>) {
    let dx = ctx.inputs.input(PlayerSlot(0)).dx + ctx.inputs.input(PlayerSlot(1)).dx;
    for (_, (dot,)) in ctx.frame.query::<(&mut Dot,)>() {
        dot.x += dx;
    }
    if ctx.frame.dense::<Dot>().1.iter().any(|dot| dot.x >= 100) {
        let next = orr_sim::level::current(ctx.frame) + 1;
        orr_sim::level::enter(ctx.frame, next);
    }
}

fn types(types: &mut TypeRegistry) {
    types.register_component::<Dot>("Dot");
}

const LEVEL: &str = "schema: orr.scene/1\nentities:\n  e_00000001:\n    name: a\n    Dot: { x: 10 }\n  e_00000002:\n    name: b\n    Dot: { x: 20 }\n";

/// The next level, which is far from its end.
const NEXT: &str = "schema: orr.scene/1\nentities:\n  e_00000001:\n    Dot: { x: -100000 }\n  e_00000002:\n    Dot: { x: -200000 }\n";

fn scene(text: &str) -> NetScene {
    scenes(text, NEXT)
}

fn scenes(text: &str, next: &str) -> NetScene {
    let folder = tempfile::tempdir().unwrap();
    let (path, other) = (folder.path().join("level.scene.yaml"), folder.path().join("next.scene.yaml"));
    std::fs::write(&path, text).unwrap();
    std::fs::write(&other, next).unwrap();
    NetScene::load::<Dots>(&SceneSource { path, register: types, levels: vec![other] }).unwrap()
}

fn server(min_to_start: u8) -> Hosted {
    let mut room = room_config::<Dots>(2, 60, 7, Some(&scene(LEVEL)));
    room.min_players_to_start = min_to_start;
    Hosted::start("127.0.0.1:0".parse().unwrap(), room, 7).unwrap()
}

fn enter(server: &Hosted, slot: u8, token: u64, level: &str) -> Result<Joined<Dots>, String> {
    let join_as = Join { addr: server.client_address(), slot: Some(slot), token, player_data: Vec::new() };
    join::<Dots>(join_as, (), Some(scene(level)), None, None, &Watch::default())
}

/// Verified tick to frame checksum, as one window saw them.
type Seen = BTreeMap<u64, u64>;

fn play(windows: &mut [(&mut Joined<Dots>, &mut Seen)], ms: u64) {
    let end = Instant::now() + Duration::from_millis(ms);
    while Instant::now() < end {
        for (window, seen) in windows.iter_mut() {
            let slot = window.bridge.local_slot();
            let _ = window.bridge.set_input(slot, RosterInput { dx: 1 });
            let _ = window.bridge.drain_events();
            let Some(snapshot) = window.bridge.snapshot() else { continue };
            if let Some(frame) = snapshot.verified() {
                assert_eq!(frame.count::<Dot>(), 2, "the scene's entities");
                seen.insert(snapshot.verified_tick(), frame.checksum());
            }
        }
        std::thread::sleep(Duration::from_millis(5));
    }
}

fn assert_same(a: &Seen, b: &Seen) {
    let common: Vec<_> = a.iter().filter_map(|(tick, sum)| b.get(tick).map(|other| (*tick, *sum, *other))).collect();
    assert!(common.len() > 5, "{} common ticks", common.len());
    assert!(common.iter().all(|(_, sum, other)| sum == other), "{common:?}");
}

#[test]
fn comments_and_line_endings_do_not_change_the_build_id() {
    let id = |text: &str| build_id::<Dots>(Some(&scene(text)));
    let dressed = format!("# a level\r\n{}", LEVEL.replace('\n', "\r\n"));
    assert_eq!(id(LEVEL), id(&dressed));
    assert_ne!(id(LEVEL), id(&LEVEL.replace("x: 10", "x: 11")));
    assert_ne!(id(LEVEL), build_id::<Dots>(None));
    let other = build_id::<Dots>(Some(&scenes(LEVEL, &NEXT.replace("-200000", "-200001"))));
    assert_ne!(id(LEVEL), other, "a later level counts too");
}

#[test]
fn two_windows_start_from_the_scene_and_agree_also_after_a_rejoin() {
    let server = server(2);
    let (mut a, mut b) = std::thread::scope(|scope| {
        let first = scope.spawn(|| enter(&server, 0, 0, LEVEL).unwrap());
        let second = enter(&server, 1, 0, LEVEL).unwrap();
        (first.join().unwrap(), second)
    });
    let (mut seen_a, mut seen_b) = (Seen::new(), Seen::new());
    play(&mut [(&mut a, &mut seen_a), (&mut b, &mut seen_b)], 1500);
    assert_same(&seen_a, &seen_b);

    // Window B closes and comes back with its token: it gets a snapshot of the running game.
    let token = b.token;
    drop(b);
    play(&mut [(&mut a, &mut seen_a)], 700);
    let mut b = enter(&server, 1, token, LEVEL).unwrap();
    let mut seen_b = Seen::new();
    play(&mut [(&mut a, &mut seen_a), (&mut b, &mut seen_b)], 1500);
    assert_same(&seen_a, &seen_b);
}

#[test]
fn a_late_joiner_gets_the_running_game() {
    let server = server(1);
    let mut a = enter(&server, 0, 0, LEVEL).unwrap();
    let mut seen_a = Seen::new();
    play(&mut [(&mut a, &mut seen_a)], 1500);
    assert_eq!(a.bridge.snapshot().unwrap().predicted().level(), 1, "the game went on to the next level");
    let mut b = enter(&server, 1, 0, LEVEL).unwrap();
    let mut seen_b = Seen::new();
    play(&mut [(&mut a, &mut seen_a), (&mut b, &mut seen_b)], 1500);
    assert_same(&seen_a, &seen_b);
    assert_eq!(b.bridge.snapshot().unwrap().predicted().level(), 1);
}

#[test]
fn another_scene_is_refused_with_the_reason() {
    let server = server(1);
    let error = enter(&server, 0, 0, &LEVEL.replace("x: 20", "x: 21")).err().unwrap();
    assert!(error.contains("the scene files differ"), "{error}");
}
