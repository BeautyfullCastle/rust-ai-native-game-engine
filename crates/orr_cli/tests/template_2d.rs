//! The rules of the 2D template of `orr new`, run on its level without a window.
// Test harness: the clippy rules of sim code do not apply.
#![allow(clippy::disallowed_types)]
// The view half of the template uses floats.
#![allow(clippy::float_arithmetic)]

/// The `src/main.rs` of a new 2D project.
#[path = "../templates/new_game/src/main.rs"]
#[allow(dead_code)]
mod game;

use std::cell::RefCell;
use std::path::Path;
use std::rc::Rc;

use game::{Coin, Collect, Move, Picked, Pos, Score};
use orr_app::{
    Action, AudioConfig, Bus, Clip, InputContext, Listener, OfflineAudio, Overlay, PadAxis, PadEvent, SaveStore, Screen, Screens, SoundHandle, SoundOut,
    Views,
};
use orr_bridge::{Bridge, BridgeConfig, InProc, PlayConfig, PlayHost, PlaySession};
use orr_reflect::{Scene, TypeRegistry};
use orr_sim::{fp, Frame, PlayerSlot, Simulation, TickInputs};

fn start() -> Simulation<Collect> {
    let mut types = TypeRegistry::new();
    types.register_component::<Pos>("Pos");
    types.register_component::<Score>("Score");
    types.register_component::<Coin>("Coin");
    let scene = Scene::parse(include_str!("../templates/new_game/scenes/level.scene.yaml"), &types).expect("the level parses");
    Simulation::with_setup(60, 42, 0, |frame| {
        scene.bake(&types, frame).expect("the level bakes");
    })
}

/// Steps once and returns the events for the window.
fn tick(sim: &mut Simulation<Collect>, input: Move) -> Vec<Picked> {
    let mut inputs = TickInputs::<Move, ()>::new(sim.tick() + 1, 1);
    inputs.set_input(PlayerSlot(0), input);
    sim.step(&inputs).into_iter().map(|event| event.payload).collect()
}

fn points(sim: &Simulation<Collect>) -> u32 {
    sim.frame().dense::<Score>().1.iter().map(|score| score.points).sum()
}

/// The keys that head for the first coin in the frame.
fn toward_a_coin(sim: &Simulation<Collect>) -> Move {
    let frame = sim.frame();
    let at = |entity| *frame.get::<Pos>(entity).unwrap();
    let player = at(frame.dense::<Score>().0[0]);
    let Some(&coin) = frame.dense::<Coin>().0.first() else { return Move::default() };
    let key = |d| i32::from(d > fp!(0.2)) - i32::from(d < fp!(-0.2));
    Move { dx: key(at(coin).x - player.x), dy: key(at(coin).y - player.y) }
}

#[test]
fn every_point_of_the_score_comes_with_one_event() {
    let mut sim = start();
    let mut heard = Vec::new();
    for _ in 0..600 {
        let keys = toward_a_coin(&sim);
        heard.extend(tick(&mut sim, keys));
        assert_eq!(u64::from(points(&sim)), heard.iter().map(|picked| picked.value).sum::<u64>());
    }
    assert!(heard.len() > 3, "{heard:?}");
}

#[test]
fn the_same_keys_give_the_same_checksum() {
    let run = |dx: i32| {
        let mut sim = start();
        for _ in 0..180 {
            tick(&mut sim, Move { dx, dy: 1 });
        }
        sim.checksum()
    };
    assert_eq!(run(1), run(1));
    assert_ne!(run(1), run(-1));
}

#[test]
fn the_left_stick_moves_the_player_like_the_keys() {
    let mut keys = InputContext::default();
    assert_eq!(game::read_input(&keys), Move::default());
    keys.apply_pad(PadEvent::Axis { pad: 0, axis: PadAxis::LeftX, value: -1.0 });
    keys.apply_pad(PadEvent::Axis { pad: 0, axis: PadAxis::LeftY, value: 1.0 });
    assert_eq!(game::read_input(&keys), Move { dx: -1, dy: 1 });
    let mut sim = start();
    tick(&mut sim, game::read_input(&keys));
    assert!(sim.frame().dense::<Pos>().1.iter().any(|pos| pos.x == fp!(-0.1) && pos.y == fp!(0.1)));
}

#[test]
fn the_pause_screen_opens_the_keys_of_the_game() {
    let screens = game::screens();
    assert!(!screens.act(Action::Keys), "not while the game runs");
    assert!(screens.pause() && screens.act(Action::Keys));
    assert_eq!(screens.screen(), Screen::Keys);
    let mut overlay = Overlay::default();
    overlay.set_screen_size([1280.0, 720.0]);
    screens.draw(&mut overlay);
    let words: Vec<&str> = overlay.texts().iter().flat_map(|item| item.text.split_whitespace()).collect();
    let rows: Vec<&str> = "UP W DOWN S LEFT A RIGHT D PAUSE P".split(' ').collect();
    assert!(words.windows(rows.len()).any(|part| part == rows), "{words:?}");
}

/// A new run of the window half of the game, without a window: the HUD with its screens, and save slots in `folder`.
fn run_from(first: &Frame, screens: &Screens, folder: &Path) -> (Run, Views<Collect>) {
    let mut views = Views::<Collect>::new();
    views.enable_saves(SaveStore::at(folder, "game", 1).unwrap(), 1, 60);
    views.scene_view(game::Hud(screens.clone()));
    (bridge(PlaySession::from_frame(PlayConfig::new(1, 42, 60), first).unwrap()), views)
}

type Run = InProc<Collect, PlayHost<Collect>>;

fn bridge(session: PlaySession<Collect>) -> Run {
    InProc::new(PlayHost::new(session, PlayerSlot(0)), BridgeConfig::default())
}

/// Shows `ticks` frames, as the app does. A load that the player asked for replaces the run.
fn show(run: &mut Run, views: &mut Views<Collect>, ticks: u32, input: Move) {
    for _ in 0..ticks {
        run.set_input(PlayerSlot(0), input).unwrap();
        run.step(1);
        let update = run.poll_view();
        views.dispatch(run, &update, &[]);
        if let Some(save) = views.take_load() {
            *run = bridge(save.into_session::<Collect>(42).unwrap());
            views.session_replaced();
        }
    }
}

#[test]
fn the_pause_screen_saves_the_game_and_loads_it_again() {
    let folder = tempfile::tempdir().unwrap();
    let screens = game::screens();
    let (mut run, mut views) = run_from(start().frame(), &screens, folder.path());
    let player = |run: &Run| {
        let snapshot = run.snapshot().unwrap();
        let frame = snapshot.verified().unwrap();
        let at = frame.iter::<Score>().map(|(entity, _)| frame.get::<Pos>(entity).unwrap().x).next().unwrap();
        at
    };
    let right = Move { dx: 1, dy: 0 };
    show(&mut run, &mut views, 10, right);

    assert!(screens.pause() && screens.act(Action::Save));
    show(&mut run, &mut views, 1, Move::default());
    assert!(screens.act(Action::Confirm), "into the first slot");
    show(&mut run, &mut views, 1, Move::default());
    let saves = SaveStore::at(folder.path(), "game", 1).unwrap().list().unwrap();
    assert_eq!(saves.iter().map(|save| save.slot.as_str()).collect::<Vec<_>>(), ["slot1"]);
    assert_eq!(saves[0].info.as_ref().unwrap().label, "SCORE 0");
    let saved_at = player(&run);

    screens.resume();
    show(&mut run, &mut views, 10, right);
    assert!(player(&run) > saved_at);
    assert!(screens.pause() && screens.act(Action::Load));
    show(&mut run, &mut views, 1, Move::default());
    assert!(screens.act(Action::Confirm));
    show(&mut run, &mut views, 2, Move::default());
    assert_eq!(player(&run), saved_at);
    assert_eq!(screens.screen(), Screen::Playing, "the menu is closed");
}

/// An output that counts what the game starts and stops.
struct Counted {
    out: OfflineAudio,
    started: u32,
    stopped: u32,
}

impl Counted {
    /// The loudest sample of the next half second.
    fn loudest(&mut self) -> f32 {
        let mut heard = vec![0.0; 44_100];
        self.out.render(&mut heard).unwrap();
        heard.iter().fold(0.0, |top, sample| sample.abs().max(top))
    }
}

impl SoundOut for Counted {
    fn play(&mut self, clip: &Clip) -> Option<SoundHandle> {
        self.started += 1;
        SoundOut::play(&mut self.out, clip)
    }
    fn stop(&mut self, handle: SoundHandle) {
        self.stopped += 1;
        SoundOut::stop(&mut self.out, handle);
    }
    fn is_playing(&self, handle: SoundHandle) -> bool {
        SoundOut::is_playing(&self.out, handle)
    }
    fn set_bus_volume(&mut self, bus: Bus, volume: f32) {
        SoundOut::set_bus_volume(&mut self.out, bus, volume);
    }
    fn set_listener(&mut self, listener: Listener) {
        SoundOut::set_listener(&mut self.out, listener);
    }
}

#[test]
fn the_music_starts_once_repeats_and_follows_its_volume() {
    let folder = tempfile::tempdir().unwrap();
    let screens = game::screens();
    let (mut run, mut views) = run_from(start().frame(), &screens, folder.path());
    let out = OfflineAudio::new_offline(AudioConfig::default(), 44_100).unwrap();
    let sound = Rc::new(RefCell::new(Counted { out, started: 0, stopped: 0 }));
    views.set_sound_out(sound.clone());
    views.sound("theme", orr_app::clip_from_ogg(include_bytes!("../templates/theme.ogg")).unwrap());
    views.music(|_frame| Some("theme")); // as in `main`

    show(&mut run, &mut views, 5, Move::default());
    assert!(sound.borrow_mut().loudest() > 0.05);
    // Another session, as after a restart or a load, and the pause screen.
    run = bridge(PlaySession::from_frame(PlayConfig::new(1, 42, 60), start().frame()).unwrap());
    views.session_replaced();
    assert!(screens.pause());
    show(&mut run, &mut views, 5, Move::default());
    for half_second in 0..40 {
        assert!(sound.borrow_mut().loudest() > 0.05, "silent at {half_second}, the music is 32 half seconds long");
    }
    assert_eq!((sound.borrow().started, sound.borrow().stopped), (1, 0));

    views.bus_volume(Bus::Music, 0.0);
    sound.borrow_mut().loudest(); // the change fades
    assert_eq!(sound.borrow_mut().loudest(), 0.0);
}

#[test]
fn the_sound_screen_has_a_row_for_the_music_and_one_for_the_effects() {
    let folder = tempfile::tempdir().unwrap();
    let screens = game::screens();
    let (mut run, mut views) = run_from(start().frame(), &screens, folder.path());
    show(&mut run, &mut views, 1, Move::default());
    assert!(screens.pause() && screens.act(Action::Sound));
    let mut overlay = Overlay::default();
    overlay.set_screen_size([1280.0, 720.0]);
    screens.draw(&mut overlay);
    for row in ["ALL", "MUSIC", "EFFECTS"] {
        assert!(overlay.texts().iter().any(|item| item.text.split_whitespace().any(|word| word == row)), "{row}");
    }
}
