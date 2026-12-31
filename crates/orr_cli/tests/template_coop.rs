//! The two-player template of `orr new`, without a window: its rules, its input, its screens, and two clients of a
//! relay server on a simulated network with delay and loss.
// Test harness: the clippy rules of sim code do not apply.
#![allow(clippy::disallowed_types)]
// The view half of the template uses floats.
#![allow(clippy::float_arithmetic)]

/// The `src/main.rs` of a new project of this template.
#[path = "../templates/new_game_coop/src/main.rs"]
#[allow(dead_code)]
mod game;

use std::cell::Cell;
use std::collections::BTreeMap;
use std::rc::Rc;
use std::sync::Arc;

use game::{Coin, Hud, Move, NameTag, Picked, Player, Pos, Restart, Together, GOAL};
use orr_app::{Action, InputContext, Overlay, PadAxis, PadEvent, RenderItem, Screen, Screens, Shape, Style, Transform2, Vec2, Views};
use orr_bridge::{Bridge, BridgeConfig, BridgeEvent, InProc, Lifecycle, PlayConfig, PlayHost, PlaySession};
use orr_proto::netsim::{LinkParams, PathParams};
use orr_reflect::{Scene, TypeRegistry};
use orr_server::harness::{ClientSpec, Harness};
use orr_server::RoomConfig;
use orr_sim::{fp, Entity, Frame, PlayerSlot, Simulation, TickInputs, FP};

const ONE: PlayerSlot = PlayerSlot(0);
const TWO: PlayerSlot = PlayerSlot(1);

fn bake_level(frame: &mut Frame) {
    let mut types = TypeRegistry::new();
    game::scene_types(&mut types);
    let scene = Scene::parse(include_str!("../templates/new_game_coop/scenes/level.scene.yaml"), &types).expect("the level parses");
    scene.bake(&types, frame).expect("the level bakes");
}

fn start() -> Simulation<Together> {
    Simulation::with_setup(60, 42, 0, bake_level)
}

/// Steps once and returns the events for the window.
fn tick(sim: &mut Simulation<Together>, inputs: [Move; 2], commands: Vec<(PlayerSlot, Restart)>) -> Vec<Picked> {
    let mut all = TickInputs::<Move, Restart>::new(sim.tick() + 1, 2);
    all.set_input(ONE, inputs[0]);
    all.set_input(TWO, inputs[1]);
    all.set_commands(commands);
    sim.step(&all).into_iter().map(|event| event.payload).collect()
}

fn players(frame: &Frame) -> Vec<(Entity, Player, Pos)> {
    let (entities, players) = frame.dense::<Player>();
    let mut all: Vec<_> = entities.iter().zip(players).map(|(e, player)| (*e, *player, *frame.get::<Pos>(*e).unwrap())).collect();
    all.sort_by_key(|(_, player, _)| player.slot);
    all
}

fn points(frame: &Frame) -> u32 {
    players(frame).iter().map(|(_, player, _)| player.points).sum()
}

fn put(sim: &mut Simulation<Together>, slot: usize, x: FP, y: FP) {
    let player = players(sim.frame())[slot].0;
    *sim.frame_mut().get_mut::<Pos>(player).unwrap() = Pos { x, y };
}

fn coins(frame: &Frame, hands: u32) -> usize {
    frame.dense::<Coin>().1.iter().filter(|coin| coin.hands == hands).count()
}

#[test]
fn a_big_coin_needs_both_players_and_pays_both() {
    let mut sim = start();
    put(&mut sim, 0, fp!(0), fp!(3));
    assert!(tick(&mut sim, [Move::default(); 2], Vec::new()).is_empty(), "one player is not enough");
    assert_eq!((coins(sim.frame(), 2), points(sim.frame())), (1, 0));
    put(&mut sim, 1, fp!(0.5), fp!(3));
    assert_eq!(tick(&mut sim, [Move::default(); 2], Vec::new()), [Picked { at: Pos { x: fp!(0), y: fp!(3) }, value: 3 }]);
    let paid: Vec<u32> = players(sim.frame()).iter().map(|(_, player, _)| player.points).collect();
    assert_eq!((coins(sim.frame(), 2), paid), (0, vec![3, 3]));
}

#[test]
fn a_small_coin_that_both_touch_pays_one_player() {
    let mut sim = start();
    put(&mut sim, 0, fp!(2.5), fp!(-1.5));
    put(&mut sim, 1, fp!(2.5), fp!(-1.5));
    assert_eq!(tick(&mut sim, [Move::default(); 2], Vec::new()), [Picked { at: Pos { x: fp!(2.5), y: fp!(-1.5) }, value: 1 }]);
    assert_eq!(points(sim.frame()), 1);
}

#[test]
fn small_coins_keep_coming_while_a_big_one_waits() {
    let mut sim = start();
    // Both players stand in a corner, where no coin appears close enough.
    let away = [Move { dx: -1, dy: -1 }; 2];
    for _ in 0..1200 {
        tick(&mut sim, away, Vec::new());
    }
    assert_eq!(coins(sim.frame(), 2), 1);
    assert_eq!(coins(sim.frame(), 1), 5);
}

#[test]
fn a_won_round_stops_until_a_player_starts_a_new_one() {
    let mut sim = start();
    let first = players(sim.frame())[0].0;
    sim.frame_mut().get_mut::<Player>(first).unwrap().points = GOAL;
    put(&mut sim, 1, fp!(2.5), fp!(-1.5)); // on a coin
    for _ in 0..240 {
        assert!(tick(&mut sim, [Move::default(); 2], Vec::new()).is_empty());
    }
    assert_eq!(coins(sim.frame(), 1) + coins(sim.frame(), 2), 3, "no new coins either");
    tick(&mut sim, [Move::default(); 2], vec![(TWO, Restart { unused: 0 })]);
    assert_eq!((points(sim.frame()), sim.frame().dense::<Coin>().0.len()), (0, 0));
    for _ in 0..240 {
        tick(&mut sim, [Move::default(); 2], Vec::new());
    }
    assert!(!sim.frame().dense::<Coin>().0.is_empty());
}

#[test]
fn each_player_has_controls_and_one_who_is_alone_has_all_of_them() {
    let read = game::read_input;
    let (right, up) = (Move { dx: 1, dy: 0 }, Move { dx: 0, dy: 1 });
    let mut pads = InputContext::default();
    pads.apply_pad(PadEvent::Axis { pad: 0, axis: PadAxis::LeftX, value: 1.0 });
    pads.apply_pad(PadEvent::Axis { pad: 1, axis: PadAxis::LeftY, value: 1.0 });
    assert_eq!((read(&pads, ONE, false), read(&pads, TWO, false)), (up, right));
    assert_eq!(read(&pads, ONE, true), Move { dx: 1, dy: 1 });
}

type Run = InProc<Together, PlayHost<Together>>;

/// The window half of the game without a window. `change` edits the first frame.
fn window(screens: &Screens, change: impl FnOnce(&mut Frame)) -> (Run, Views<Together>, Rc<Cell<bool>>) {
    let mut first = start().frame().clone();
    change(&mut first);
    let alone = Rc::new(Cell::new(true));
    let mut views = Views::<Together>::new();
    views.scene_view(Hud::new(screens.clone(), alone.clone()));
    let session = PlaySession::from_frame(PlayConfig::new(2, 42, 60), &first).unwrap();
    (InProc::new(PlayHost::new(session, ONE), BridgeConfig::default()), views, alone)
}

fn show(run: &mut Run, views: &mut Views<Together>, ticks: u32) {
    for _ in 0..ticks {
        run.step(1);
        let update = run.poll_view();
        views.dispatch(run, &update, &[]);
    }
}

#[test]
fn the_win_screen_comes_with_the_points_and_goes_with_a_new_round() {
    let screens = game::screens();
    let (mut run, mut views, alone) = window(&screens, |frame| {
        let first = players(frame)[0].0;
        frame.get_mut::<Player>(first).unwrap().points = GOAL;
    });
    show(&mut run, &mut views, 2);
    assert_eq!(screens.screen(), Screen::Win);
    assert!(alone.get(), "this run has one local player, as over the network");

    // The player of this window plays again.
    assert!(screens.act(Action::Restart));
    show(&mut run, &mut views, 3);
    assert_eq!(screens.screen(), Screen::Playing);
    assert_eq!(run.snapshot().unwrap().verified().unwrap().iter::<Player>().map(|(_, player)| player.points).sum::<u32>(), 0);
}

#[test]
fn a_name_stands_over_each_player_where_the_player_is_drawn() {
    let (mut run, _, _) = window(&game::screens(), |_| {});
    let mut views = Views::<Together>::new();
    views.entity_view::<Player>(NameTag::default);
    run.step(1);
    let update = run.poll_view();
    // Drawn between two ticks: not where the frame says.
    let style = Style { shape: Shape::Quad, size: 0.4, half_y: 0.0, color: [1.0; 4] };
    let drawn_at = |(i, (entity, ..)): (usize, &(Entity, Player, Pos))| RenderItem { entity: *entity, transform: Transform2::new(Vec2::new(i as f32 + 0.25, 1.0), 0.0), style };
    let poses: Vec<RenderItem> = players(start().frame()).iter().enumerate().map(drawn_at).collect();
    views.dispatch(&mut run, &update, &poses);
    let mut names: Vec<_> = views.overlay().labels().iter().map(|label| (label.text.as_str(), label.at)).collect();
    names.sort_by_key(|(name, _)| *name);
    assert_eq!(names, [("P2", [1.25, 1.5, 0.0]), ("YOU", [0.25, 1.5, 0.0])], "this window has player 1 only");
}

#[test]
fn a_new_round_of_the_other_player_closes_the_win_screen() {
    let screens = game::screens();
    let (mut run, mut views, _) = window(&screens, |frame| {
        let first = players(frame)[0].0;
        frame.get_mut::<Player>(first).unwrap().points = GOAL;
    });
    show(&mut run, &mut views, 2);
    assert_eq!(screens.screen(), Screen::Win);
    run.send_command(Restart { unused: 0 }).unwrap();
    show(&mut run, &mut views, 3);
    assert_eq!(screens.screen(), Screen::Playing);
    assert!(!screens.take_restart(), "and asks for no second one");
}

#[test]
fn a_window_that_lost_the_host_says_so_in_place_of_its_screens() {
    let screens = game::screens();
    let (mut run, mut views, _) = window(&screens, |_| {});
    views.set_screen_size([900.0, 900.0]);
    let drawn = |views: &Views<Together>, what: &str| views.overlay().texts().iter().any(|item| item.text.contains(what));
    assert!(screens.pause());
    show(&mut run, &mut views, 2);
    assert!(drawn(&views, "PAUSED") && !drawn(&views, "CONNECTION LOST"));

    let mut update = run.poll_view();
    update.events.push(BridgeEvent::Lifecycle(Lifecycle::Disconnected));
    views.dispatch(&mut run, &update, &[]);
    assert!(drawn(&views, "CONNECTION LOST") && drawn(&views, "Escape") && !drawn(&views, "PAUSED"));
    show(&mut run, &mut views, 5);
    assert!(drawn(&views, "CONNECTION LOST"), "and it stays");
    assert!(drawn(&views, "close this window"), "this run has no start menu");
    // The left trigger of a pad works on the pause screen, so that is where the screens stay.
    for action in [Action::Confirm, Action::Sound] {
        screens.act(action);
        show(&mut run, &mut views, 1);
        assert_eq!(screens.screen(), Screen::Paused);
    }

}

#[test]
fn another_game_from_the_start_menu_begins_without_the_screens_of_the_last_one() {
    let screens = game::screens();
    let (mut run, mut views, _) = window(&screens, |_| {});
    show(&mut run, &mut views, 2);
    assert!(screens.pause());
    views.session_replaced();
    show(&mut run, &mut views, 1);
    assert_eq!(screens.screen(), Screen::Playing);
}

#[test]
fn the_pause_screen_lists_the_keys_of_both_players() {
    let screens = game::screens();
    assert!(screens.pause() && screens.act(Action::Keys));
    let mut overlay = Overlay::default();
    overlay.set_screen_size([900.0, 900.0]);
    screens.draw(&mut overlay);
    let text: Vec<&str> = overlay.texts().iter().map(|item| item.text.as_str()).collect();
    assert!(text.iter().any(|t| t.contains("PLAYER 1 UP")), "{text:?}");
    assert!(text.iter().any(|t| t.contains("PLAYER 2 UP")), "{text:?}");
}

/// Two clients of a relay server: 40 ms each way, 6 ms of jitter and 3% loss. Player 2 starts a new round at tick 400.
fn online() -> Harness<Together> {
    let script = Rc::new(|client: usize, tick: u64| {
        let back_and_forth = if tick / 25 % 2 == 0 { 1 } else { -1 };
        let input = if client == 0 { Move { dx: back_and_forth, dy: 0 } } else { Move { dx: 0, dy: -back_and_forth } }; // player 2 meets the coin on the right
        let commands = if client == 1 && tick == 400 { vec![Restart { unused: 0 }] } else { Vec::new() };
        (input, commands)
    });
    let mut room = RoomConfig::new(2, 60, 42, std::mem::size_of::<Move>() as u32);
    room.build_hash = orr_sim::build_hash_of(1, 0);
    let mut net = Harness::<Together>::new(11, room, script, |_| ());
    net.first_frame = Some(Arc::new(bake_level));
    for slot in [ONE, TWO] {
        let link = LinkParams::new(40_000, 6_000).with_loss_ppm(30_000);
        net.add_client(&ClientSpec { want_slot: Some(slot), ..ClientSpec::new(PathParams::symmetric(link)) });
    }
    assert!(net.run_until_all_playing(10_000_000), "both join and the game starts");
    net
}

fn verified(net: &Harness<Together>, client: usize) -> &Frame {
    net.clients[client].client.session().unwrap().verified_frame().unwrap()
}

/// Every checksum that both clients have is the same one. Returns how many there are.
fn assert_agree(net: &Harness<Together>) -> usize {
    let sums = |i: usize| net.clients[i].client.session().unwrap().checksums().iter().copied().collect::<BTreeMap<u64, u64>>();
    let (a, b) = (sums(0), sums(1));
    let shared: Vec<u64> = a.keys().copied().filter(|tick| b.contains_key(tick)).collect();
    for tick in &shared {
        assert_eq!(a[tick], b[tick], "tick {tick}");
    }
    shared.len()
}

#[test]
fn two_windows_over_a_bad_network_play_the_same_game() {
    let mut net = online();
    assert!(net.run_until_tick(380, 60_000_000));
    net.run_for_us(200_000);
    for client in 0..2 {
        let all = players(verified(&net, client));
        let start = [(fp!(-2), fp!(0)), (fp!(2), fp!(0))];
        assert!(all[0].2.x != start[0].0 && all[0].2.y == start[0].1, "client {client}: player 1 moved along x only");
        assert!(all[1].2.x == start[1].0 && all[1].2.y != start[1].1, "client {client}: player 2 moved along y only");
        assert!(all.iter().all(|(_, player, _)| player.away == 0));
    }
    assert!(points(verified(&net, 0)) > 0, "player 2 met a coin before the new round");
    let coins = |net: &Harness<Together>, client: usize| verified(net, client).dense::<Coin>().0.len();
    assert!(coins(&net, 0) > 3, "coins pile up: {}", coins(&net, 0));
    assert!(net.run_until_tick(440, 60_000_000));
    net.run_for_us(300_000);
    for client in 0..2 {
        // The new round took all coins away, and only the ones of ticks 400 and 440 came since.
        assert!(coins(&net, client) <= 2, "client {client} has the new round");
    }
    assert!(assert_agree(&net) > 5);
}

#[test]
fn a_player_without_a_connection_is_away_and_the_other_plays_on() {
    let mut net = online();
    assert!(net.run_until_tick(120, 60_000_000));
    net.cut(1);
    net.run_for_us(4_000_000);
    let gone = players(verified(&net, 0));
    assert_eq!((gone[0].1.away, gone[1].1.away), (0, 1));
    let (tick, x) = (verified(&net, 0).tick(), gone[0].2.x);
    net.run_for_us(200_000);
    let later = players(verified(&net, 0));
    assert!(verified(&net, 0).tick() > tick, "the game goes on");
    assert_ne!(later[0].2.x, x);
    assert_eq!(later[1].2.y, gone[1].2.y, "the square of the other player stands still");
}
