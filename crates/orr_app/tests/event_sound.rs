//! Event sounds (`Views::on_event_sound`) bursts (`Views::on_event_burst`), popups (`Views::on_event_popup`), shakes (`Views::on_event_shake`) and flashes (`Views::on_event_flash`), the audio controls of `ctx.audio()` and WAV clips, against the
//! real mixer. The rollback test runs two prediction sessions on a delayed loopback link, as
//! `tests/views.rs` does, so the bridge itself delivers `Predicted`, `Verified` and `Canceled`.
#![allow(clippy::float_arithmetic)]

use std::cell::RefCell;
use std::collections::{BTreeMap, BTreeSet};
use std::rc::Rc;
use std::time::Duration;

use bytemuck::{Pod, Zeroable};
use orr_app::{self as app, clip_from_wav, AudioConfig, Bus, Clip, EventState, Listener, OfflineAudio, SceneView, SoundAt, SoundHandle, SoundOut, ViewContext, Views};
use orr_bridge::{
    Bridge, BridgeConfig, BridgeEvent, EventKey, EventStatus, InProc, LoopbackPair, PlayConfig, PlayHost, PlaySession, PlayerSlot, ViewResync,
};
use orr_session::SessionConfig;
use orr_sim::{ComponentRegistryBuilder, Frame, Game, SimContext, System};

const ONE_TICK: Duration = Duration::from_nanos(16_666_667);
const RATE: u32 = 44_100;

// ---- a game in which holding the trigger spawns a spark and emits a flash ----

#[repr(C)]
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug, Pod, Zeroable)]
struct Trigger {
    held: u32,
    _pad: u32,
}

#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Debug, Pod, Zeroable)]
struct Spark {
    owner: u32,
    born: u32,
}

#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Debug, Pod, Zeroable)]
struct Flash {
    owner: u32,
    tick: u32,
}

struct Burst;

impl Game for Burst {
    type Input = Trigger;
    type Command = ();
    type Event = Flash;
    type Config = ();

    fn register(builder: &mut ComponentRegistryBuilder) {
        builder.register_component::<Spark>("Spark");
    }

    fn setup(_frame: &mut Frame, _config: &()) {}

    fn systems() -> Vec<Box<dyn System<Self>>> {
        vec![Box::new(Sparks)]
    }
}

struct Sparks;

impl System<Burst> for Sparks {
    fn name(&self) -> &'static str {
        "Sparks"
    }

    fn run(&mut self, ctx: &mut SimContext<Burst>) {
        for owner in 0..2u32 {
            if ctx.inputs.input(PlayerSlot(owner as u8)).held != 0 {
                let spark = ctx.frame.spawn();
                ctx.frame.add(spark, Spark { owner, born: ctx.tick as u32 });
                ctx.emit(Flash { owner, tick: ctx.tick as u32 });
            }
        }
    }
}

// ---- an output that remembers what the app asked of it, and plays it for real ----

#[derive(Default)]
struct Recorder {
    plays: Vec<SoundHandle>,
    stops: Vec<SoundHandle>,
    mixer: Option<OfflineAudio>,
}

impl Recorder {
    fn new() -> Rc<RefCell<Recorder>> {
        Rc::new(RefCell::new(Recorder { mixer: Some(OfflineAudio::new_offline(AudioConfig::default(), RATE).unwrap()), ..Default::default() }))
    }

    fn mixer(&mut self) -> &mut OfflineAudio {
        self.mixer.as_mut().unwrap()
    }
}

impl SoundOut for Recorder {
    fn play(&mut self, clip: &Clip) -> Option<SoundHandle> {
        let handle = self.mixer().play(clip)?;
        self.plays.push(handle);
        Some(handle)
    }
    fn stop(&mut self, handle: SoundHandle) {
        self.stops.push(handle);
        self.mixer().stop(handle);
    }
    fn is_playing(&self, handle: SoundHandle) -> bool {
        self.mixer.as_ref().unwrap().is_playing(handle)
    }
    fn set_volume(&mut self, handle: SoundHandle, volume: f32) {
        self.mixer().set_volume(handle, volume);
    }
    fn set_master_volume(&mut self, volume: f32) {
        self.mixer().set_gain(volume).unwrap();
    }
    fn set_bus_volume(&mut self, bus: Bus, volume: f32) {
        self.mixer().set_bus_volume(bus, volume);
    }
    fn set_listener(&mut self, listener: Listener) {
        self.mixer().set_listener(listener);
    }
}

/// A long sound (9 seconds), so only a stop can end it inside a test.
fn long_clip() -> Clip {
    Clip::from_stereo(22_050, vec![[0.3, 0.3]; 22_050 * 9]).unwrap()
}

fn render(recorder: &Rc<RefCell<Recorder>>, frames: usize) -> Vec<f32> {
    let mut samples = vec![0.0; frames * 2];
    for block in samples.chunks_mut(256) {
        recorder.borrow_mut().mixer().render(block).unwrap();
    }
    samples
}

fn peak(samples: &[f32]) -> f32 {
    samples.iter().fold(0.0f32, |peak, v| peak.max(v.abs()))
}

fn views_with_sound(recorder: &Rc<RefCell<Recorder>>) -> Views<Burst> {
    let mut views = Views::<Burst>::new();
    views.set_sound_out(recorder.clone());
    views.sound("flash", long_clip());
    views.on_event_sound(|_flash: &Flash| Some("flash"));
    views
}

// ---- real rollbacks ----

#[derive(Default)]
struct Log {
    flashes: RefCell<Vec<(Flash, EventState)>>,
}

struct Watch {
    log: Rc<Log>,
}

impl SceneView<Burst> for Watch {
    fn on_event(&mut self, _ctx: &mut ViewContext<'_, Burst>, event: &Flash, state: EventState) {
        self.log.flashes.borrow_mut().push((*event, state));
    }
}

/// Two prediction sessions on a delayed link. Player 1 (remote) holds the trigger for ticks 20..30. The
/// local session repeats the last input it knows of player 1, so it guesses wrong at the end of the hold.
fn rolling_back_bridge() -> InProc<Burst, LoopbackPair<Burst>> {
    let pair = LoopbackPair::new(
        || (),
        SessionConfig::new(2, PlayerSlot(0), 42, 60),
        SessionConfig::new(2, PlayerSlot(1), 42, 60),
        4,
        0,
        777,
        |tick| (Trigger { held: u32::from((20..30).contains(&tick)), _pad: 0 }, Vec::new()),
    );
    InProc::new(pair, BridgeConfig::default())
}

#[test]
fn across_real_rollbacks_every_event_sounds_once_and_every_canceled_one_stops() {
    let recorder = Recorder::new();
    let (mut views, log) = (views_with_sound(&recorder), Rc::new(Log::default()));
    views.scene_view(Watch { log: log.clone() });
    let mut bridge = rolling_back_bridge();
    for _ in 0..120 {
        bridge.update(ONE_TICK);
        let update = bridge.poll_view();
        views.dispatch(&mut bridge, &update, &[]);
        render(&recorder, 735); // one tick of sound time
    }
    let snapshot = bridge.snapshot().unwrap();
    assert!(snapshot.stats().rollbacks >= 2, "the guess was wrong twice (start and end of the hold)");

    let mut states: BTreeMap<(u32, u32), Vec<EventState>> = BTreeMap::new();
    for (flash, state) in log.flashes.borrow().iter() {
        states.entry((flash.owner, flash.tick)).or_default().push(*state);
    }
    let canceled: BTreeSet<(u32, u32)> = states.iter().filter(|(_, seen)| seen.contains(&EventState::Canceled)).map(|(key, _)| *key).collect();
    let surviving = states.len() - canceled.len();
    assert!(!canceled.is_empty(), "the prediction flashed for a trigger nobody held");
    assert_eq!(surviving, 10, "the ten real flashes survive");

    let recorder = recorder.borrow();
    assert_eq!(recorder.plays.len(), states.len(), "one sound for every event, real or guessed, and no second one for a kept event");
    assert_eq!(recorder.stops.len(), canceled.len(), "a stop for every canceled event and for nothing else");
    let stopped: BTreeSet<SoundHandle> = recorder.stops.iter().copied().collect();
    assert_eq!(stopped.len(), recorder.stops.len(), "no sound is stopped twice");
    assert!(stopped.iter().all(|handle| recorder.plays.contains(handle)));
    for handle in &recorder.plays {
        // The clip lasts 9 seconds and the test 2: only a stop can have ended a sound.
        assert_eq!(recorder.mixer.as_ref().unwrap().is_playing(*handle), !stopped.contains(handle), "{handle:?}");
    }
    assert_eq!(recorder.mixer.as_ref().unwrap().voice_count(), surviving);
}

// ---- scripted updates: duplicates, replacement, resync ----

fn offline_bridge() -> InProc<Burst, PlayHost<Burst>> {
    let session = PlaySession::<Burst>::new(PlayConfig::new(2, 42, 60), ());
    let mut bridge = InProc::new(PlayHost::new(session, PlayerSlot(0)), BridgeConfig::default());
    bridge.step(1);
    bridge
}

fn flash(owner: u32) -> Flash {
    Flash { owner, tick: 5 }
}

fn key(seq: u32) -> EventKey {
    EventKey::new(5, 0, seq)
}

fn send(views: &mut Views<Burst>, bridge: &mut impl Bridge<Burst>, events: Vec<(EventKey, EventStatus<Flash>)>) {
    let mut update = bridge.poll_view();
    update.events = events.into_iter().map(|(key, status)| BridgeEvent::Sim { key, status }).collect();
    views.dispatch(bridge, &update, &[]);
}

#[test]
fn an_event_key_starts_one_sound_whatever_the_order_and_repeats_of_its_notices() {
    let recorder = Recorder::new();
    let mut views = views_with_sound(&recorder);
    let mut bridge = offline_bridge();
    let counts = |recorder: &Rc<RefCell<Recorder>>| (recorder.borrow().plays.len(), recorder.borrow().stops.len());

    // Predicted, then Verified: one sound, which goes on.
    send(&mut views, &mut bridge, vec![(key(0), EventStatus::Predicted(flash(0)))]);
    send(&mut views, &mut bridge, vec![(key(0), EventStatus::Verified(flash(0)))]);
    assert_eq!(counts(&recorder), (1, 0));
    // A repeated Predicted or Verified, even after a Canceled that arrives late, changes nothing.
    send(&mut views, &mut bridge, vec![(key(0), EventStatus::Predicted(flash(0))), (key(0), EventStatus::Verified(flash(0))), (key(0), EventStatus::Canceled)]);
    assert_eq!(counts(&recorder), (1, 0));

    // Offline, an event is Verified at once: one sound, and a repeat does not start another.
    send(&mut views, &mut bridge, vec![(key(1), EventStatus::Verified(flash(1))), (key(1), EventStatus::Verified(flash(1)))]);
    assert_eq!(counts(&recorder), (2, 0));

    // Predicted twice: one sound. Canceled: one stop, and a second Canceled stops nothing.
    send(&mut views, &mut bridge, vec![(key(2), EventStatus::Predicted(flash(2))), (key(2), EventStatus::Predicted(flash(2)))]);
    assert_eq!(counts(&recorder), (3, 0));
    send(&mut views, &mut bridge, vec![(key(2), EventStatus::Canceled), (key(2), EventStatus::Canceled)]);
    assert_eq!(counts(&recorder), (3, 1));
    // A Verified that comes after the Cancel is stale: no sound. A new Predicted with the key is a replacement and sounds.
    send(&mut views, &mut bridge, vec![(key(2), EventStatus::Verified(flash(2)))]);
    assert_eq!(counts(&recorder), (3, 1));
    send(&mut views, &mut bridge, vec![(key(2), EventStatus::Predicted(flash(2)))]);
    assert_eq!(counts(&recorder), (4, 1));
    send(&mut views, &mut bridge, vec![(key(2), EventStatus::Verified(flash(2)))]);
    assert_eq!(counts(&recorder), (4, 1), "the replacement is confirmed and keeps its sound");

    // Canceled for an event whose sound was never started (never announced): nothing to stop.
    send(&mut views, &mut bridge, vec![(key(9), EventStatus::Canceled)]);
    assert_eq!(counts(&recorder), (4, 1));
    render(&recorder, 4410);
    assert_eq!(recorder.borrow().mixer.as_ref().unwrap().voice_count(), 3, "sounds of 0, 1 and the replacement of 2 play; the canceled one faded");
}

#[test]
fn a_resync_stops_the_unconfirmed_sounds_and_keeps_the_confirmed_ones() {
    let recorder = Recorder::new();
    let mut views = views_with_sound(&recorder);
    let mut bridge = offline_bridge();
    send(&mut views, &mut bridge, vec![(key(0), EventStatus::Verified(flash(0))), (key(1), EventStatus::Predicted(flash(1)))]);
    assert_eq!((recorder.borrow().plays.len(), recorder.borrow().stops.len()), (2, 0));

    let mut update = bridge.poll_view();
    update.resync = Some(ViewResync { generation: 1, discarded_events: 1, head_tick: 1, verified_tick: 1, disconnected: false, last_desync: None, lifecycle: Vec::new() });
    views.dispatch(&mut bridge, &update, &[]);
    assert_eq!(recorder.borrow().stops.len(), 1, "only the guess stops: no Canceled will come for it");
    render(&recorder, 4410);
    assert_eq!(recorder.borrow().mixer.as_ref().unwrap().voice_count(), 1, "the verified sound goes on");

    // The Canceled of a forgotten guess finds nothing to stop.
    send(&mut views, &mut bridge, vec![(key(7), EventStatus::Canceled)]);
    assert_eq!((recorder.borrow().plays.len(), recorder.borrow().stops.len()), (2, 1));
    // A Verified with the key of the stopped guess starts a fresh, whole sound: its first one was cut.
    send(&mut views, &mut bridge, vec![(key(1), EventStatus::Verified(flash(1)))]);
    assert_eq!((recorder.borrow().plays.len(), recorder.borrow().stops.len()), (3, 1));
}

#[test]
fn a_replaced_session_stops_every_sound_verified_or_not_and_forgets_the_keys() {
    let recorder = Recorder::new();
    let mut views = views_with_sound(&recorder);
    let mut bridge = offline_bridge();
    send(&mut views, &mut bridge, vec![(key(0), EventStatus::Verified(flash(0))), (key(1), EventStatus::Predicted(flash(1)))]);
    views.session_replaced();
    let mut bridge = offline_bridge();
    send(&mut views, &mut bridge, vec![]);
    render(&recorder, 4410);
    assert_eq!(recorder.borrow().mixer.as_ref().unwrap().voice_count(), 0, "a new session stops the verified sound of the old one too, not only the unconfirmed one");
    send(&mut views, &mut bridge, vec![(key(0), EventStatus::Verified(flash(0)))]);
    assert_eq!(recorder.borrow().plays.len(), 3, "the key of the old session sounds again in the new one");
}

// ---- bursts of dots ----

/// Every flash shows one dot that stands at x = owner for five seconds.
fn views_with_bursts() -> Views<Burst> {
    let mut views = Views::<Burst>::new();
    views.on_event_burst(|flash: &Flash| Some(app::Burst::flat([flash.owner as f32, flash.tick as f32], [1.0; 3]).count(1).speed(0.0).seconds(5.0)));
    views
}

fn owners(views: &Views<Burst>) -> Vec<f32> {
    views.overlay().dots().iter().map(|dot| dot.pos[0]).collect()
}

#[test]
fn across_real_rollbacks_only_the_bursts_of_what_happened_stay() {
    let mut views = views_with_bursts();
    let mut bridge = rolling_back_bridge();
    let mut most = 0;
    for _ in 0..120 {
        bridge.update(ONE_TICK);
        let update = bridge.poll_view();
        views.dispatch(&mut bridge, &update, &[]);
        most = most.max(views.overlay().dots().len());
    }
    assert!(bridge.snapshot().unwrap().stats().rollbacks >= 2);
    let ticks: BTreeSet<u32> = views.overlay().dots().iter().map(|dot| dot.pos[1] as u32).collect();
    assert_eq!((views.overlay().dots().len(), ticks.len()), (10, 10), "one for each of the ten real flashes");
    assert!(most > 10, "the guesses showed at once and went away again");
}

#[test]
fn a_burst_starts_once_and_a_cancel_a_resync_and_a_new_session_take_it_away() {
    let mut views = views_with_bursts();
    let mut bridge = offline_bridge();
    send(&mut views, &mut bridge, vec![(key(0), EventStatus::Predicted(flash(0))), (key(0), EventStatus::Predicted(flash(0)))]);
    send(&mut views, &mut bridge, vec![(key(0), EventStatus::Verified(flash(0))), (key(1), EventStatus::Verified(flash(1))), (key(2), EventStatus::Predicted(flash(2)))]);
    assert_eq!(owners(&views), [0.0, 1.0, 2.0]);
    send(&mut views, &mut bridge, vec![(key(2), EventStatus::Canceled), (key(0), EventStatus::Canceled), (key(3), EventStatus::Predicted(flash(3)))]);
    assert_eq!(owners(&views), [0.0, 1.0, 3.0], "a confirmed one stays");

    let mut update = bridge.poll_view();
    update.resync = Some(ViewResync { generation: 1, discarded_events: 1, head_tick: 1, verified_tick: 1, disconnected: false, last_desync: None, lifecycle: Vec::new() });
    views.dispatch(&mut bridge, &update, &[]);
    assert_eq!(owners(&views), [0.0, 1.0], "nothing would cancel the guess any more");

    views.session_replaced();
    send(&mut views, &mut offline_bridge(), vec![]);
    assert!(owners(&views).is_empty());
}

#[test]
fn a_burst_is_as_old_as_its_event_when_many_ticks_run_in_one_frame() {
    let mut views = views_with_bursts();
    let mut bridge = offline_bridge();
    bridge.step(125);
    // Tick 5 is two seconds ago, so two of the five are gone.
    send(&mut views, &mut bridge, vec![(key(0), EventStatus::Verified(flash(0)))]);
    let head = bridge.snapshot().unwrap().tick();
    let left = 1.0 - (head - 5) as f32 / 60.0 / 5.0;
    assert!(head > 100 && (views.overlay().dots()[0].radius - 0.12 * left).abs() < 1e-5);
}

#[test]
fn a_view_starts_a_burst_too_and_a_pause_holds_it() {
    struct Start;
    impl SceneView<Burst> for Start {
        fn on_start(&mut self, ctx: &mut ViewContext<'_, Burst>) {
            ctx.burst(app::Burst::new([1.0, 2.0, 3.0], [1.0; 3]).count(1).seconds(0.1));
        }
    }
    let mut views = Views::<Burst>::new();
    views.scene_view(Start);
    let mut bridge = offline_bridge();
    send(&mut views, &mut bridge, vec![]);
    assert_eq!(views.overlay().dots()[0].pos, [1.0, 2.0, 3.0]);

    send(&mut views, &mut bridge, vec![]);
    let shown = views.overlay().dots().to_vec();
    views.set_game_seconds(0.0);
    for _ in 0..60 {
        send(&mut views, &mut bridge, vec![]);
    }
    assert_eq!(views.overlay().dots(), shown);
    views.set_game_seconds(0.1);
    send(&mut views, &mut bridge, vec![]);
    assert!(views.overlay().dots().is_empty());
}

// ---- a shaking picture ----

fn views_with_shakes() -> Views<Burst> {
    let mut views = Views::<Burst>::new();
    views.on_event_shake(|_: &Flash| Some(app::Shake::new(0.5).seconds(5.0)));
    views
}

#[test]
fn the_picture_shakes_at_a_guess_and_stands_still_when_it_was_wrong() {
    let mut views = views_with_shakes();
    let mut bridge = offline_bridge();
    send(&mut views, &mut bridge, vec![(key(0), EventStatus::Predicted(flash(0)))]);
    send(&mut views, &mut bridge, vec![]);
    let [x, y] = views.overlay().shake();
    assert!(x.hypot(y) > 0.0 && x.hypot(y) <= 0.5);
    send(&mut views, &mut bridge, vec![(key(0), EventStatus::Canceled)]);
    assert_eq!(views.overlay().shake(), [0.0; 2]);

    send(&mut views, &mut bridge, vec![(key(1), EventStatus::Predicted(flash(1)))]);
    send(&mut views, &mut bridge, vec![(key(1), EventStatus::Verified(flash(1)))]);
    let shown = views.overlay().shake();
    assert_ne!(shown, [0.0; 2], "a confirmed one goes on");
    views.set_game_seconds(0.0);
    send(&mut views, &mut bridge, vec![(key(1), EventStatus::Canceled)]);
    assert_eq!(views.overlay().shake(), shown, "it stands still in a pause");

    views.session_replaced();
    send(&mut views, &mut offline_bridge(), vec![]);
    assert_eq!(views.overlay().shake(), [0.0; 2]);
}

#[test]
fn a_view_shakes_the_picture_too() {
    struct Start;
    impl SceneView<Burst> for Start {
        fn on_start(&mut self, ctx: &mut ViewContext<'_, Burst>) {
            ctx.shake(app::Shake::new(0.5));
        }
    }
    let mut views = Views::<Burst>::new();
    views.scene_view(Start);
    let mut bridge = offline_bridge();
    send(&mut views, &mut bridge, vec![]);
    assert_eq!(views.overlay().shake(), [0.0; 2], "it starts at its place");
    send(&mut views, &mut bridge, vec![]);
    assert_ne!(views.overlay().shake(), [0.0; 2]);
}

// ---- a color over the world ----

#[test]
fn a_color_lies_over_the_world_at_a_guess_and_goes_when_it_was_wrong() {
    let mut views = Views::<Burst>::new();
    views.on_event_flash(|flash: &Flash| (flash.owner < 9).then(|| app::Flash::new([1.0, 0.0, 0.0, 0.5]).seconds(5.0)));
    let mut bridge = offline_bridge();
    send(&mut views, &mut bridge, vec![(key(9), EventStatus::Verified(flash(9)))]);
    assert_eq!(views.overlay().flash(), [0.0; 4], "this event has none");
    send(&mut views, &mut bridge, vec![(key(0), EventStatus::Predicted(flash(0)))]);
    let [red, _, _, opacity] = views.overlay().flash();
    assert!(red == 1.0 && opacity > 0.4 && opacity <= 0.5);
    send(&mut views, &mut bridge, vec![(key(0), EventStatus::Canceled)]);
    assert_eq!(views.overlay().flash(), [0.0; 4]);

    send(&mut views, &mut bridge, vec![(key(1), EventStatus::Predicted(flash(1)))]);
    send(&mut views, &mut bridge, vec![(key(1), EventStatus::Verified(flash(1)))]);
    let shown = views.overlay().flash();
    assert!(shown[3] > 0.0, "a confirmed one goes on");
    views.set_game_seconds(0.0);
    send(&mut views, &mut bridge, vec![(key(1), EventStatus::Canceled)]);
    assert_eq!(views.overlay().flash(), shown, "it stands still in a pause");

    views.session_replaced();
    send(&mut views, &mut offline_bridge(), vec![]);
    assert_eq!(views.overlay().flash(), [0.0; 4]);
}

#[test]
fn a_view_lays_a_color_over_the_world_too() {
    struct Start;
    impl SceneView<Burst> for Start {
        fn on_start(&mut self, ctx: &mut ViewContext<'_, Burst>) {
            ctx.flash(app::Flash::new([0.0, 0.0, 0.0, 1.0]));
        }
    }
    let mut views = Views::<Burst>::new();
    views.scene_view(Start);
    let mut bridge = offline_bridge();
    send(&mut views, &mut bridge, vec![]);
    assert_eq!(views.overlay().flash(), [0.0, 0.0, 0.0, 1.0]);
    send(&mut views, &mut bridge, vec![]);
    assert!((0.0..1.0).contains(&views.overlay().flash()[3]));
}

// ---- rising texts ----

/// Every flash writes its tick for five seconds.
fn views_with_popups() -> Views<Burst> {
    let mut views = Views::<Burst>::new();
    views.on_event_popup(|flash: &Flash| Some(app::Popup::flat([flash.owner as f32, 0.0], [1.0; 3], flash.tick.to_string()).seconds(5.0)));
    views
}

#[test]
fn across_real_rollbacks_only_the_popups_of_what_happened_stay() {
    let mut views = views_with_popups();
    let mut bridge = rolling_back_bridge();
    let mut most = 0;
    for _ in 0..120 {
        bridge.update(ONE_TICK);
        let update = bridge.poll_view();
        views.dispatch(&mut bridge, &update, &[]);
        most = most.max(views.overlay().labels().len());
    }
    assert!(bridge.snapshot().unwrap().stats().rollbacks >= 2);
    let texts: BTreeSet<&str> = views.overlay().labels().iter().map(|label| label.text.as_str()).collect();
    assert_eq!((views.overlay().labels().len(), texts.len()), (10, 10), "one for each of the ten real flashes");
    assert!(most > 10, "the guesses showed at once and went away again");
}

#[test]
fn a_popup_grows_with_the_window_stands_still_in_a_pause_and_a_view_starts_one_too() {
    struct Start;
    impl SceneView<Burst> for Start {
        fn on_start(&mut self, ctx: &mut ViewContext<'_, Burst>) {
            ctx.popup(app::Popup::new([1.0, 2.0, 3.0], [1.0; 3], "GO").size(10.0).seconds(1.0));
        }
    }
    let mut views = views_with_popups();
    views.scene_view(Start);
    views.set_screen_size([1920.0, 1080.0]);
    let mut bridge = offline_bridge();
    send(&mut views, &mut bridge, vec![]);
    let label = &views.overlay().labels()[0];
    assert_eq!((label.at, label.size, label.text.as_str()), ([1.0, 2.0, 3.0], 15.0, "GO"));

    send(&mut views, &mut bridge, vec![]);
    let shown = views.overlay().labels().to_vec();
    assert!(shown[0].at[1] > 2.0);
    views.set_game_seconds(0.0);
    send(&mut views, &mut bridge, vec![]);
    assert_eq!(views.overlay().labels(), shown);

    views.session_replaced();
    send(&mut views, &mut offline_bridge(), vec![]);
    assert!(views.overlay().labels().is_empty(), "a new game starts without the texts of the old one");
}

type Run = (Rc<RefCell<Recorder>>, Views<Burst>, InProc<Burst, PlayHost<Burst>>);

/// One event with a sound (owner 1, key 0), then more silent events (owner 0) than the record holds.
fn sound_then_silent_events_past_the_record() -> Run {
    let recorder = Recorder::new();
    let mut views = Views::<Burst>::new();
    views.set_sound_out(recorder.clone());
    views.sound("flash", long_clip());
    views.on_event_sound(|flash: &Flash| (flash.owner == 1).then_some("flash"));
    let mut bridge = offline_bridge();
    send(&mut views, &mut bridge, vec![(key(0), EventStatus::Predicted(flash(1)))]);
    let silent = (1..=600).map(|seq| (key(seq), EventStatus::Predicted(flash(0)))).collect();
    send(&mut views, &mut bridge, silent);
    assert_eq!((recorder.borrow().plays.len(), recorder.borrow().stops.len()), (1, 0));
    (recorder, views, bridge)
}

#[test]
fn a_predicted_sound_still_stops_on_cancel_after_silent_events_filled_the_record() {
    let (recorder, mut views, mut bridge) = sound_then_silent_events_past_the_record();
    send(&mut views, &mut bridge, vec![(key(0), EventStatus::Canceled)]);
    assert_eq!((recorder.borrow().plays.len(), recorder.borrow().stops.len()), (1, 1), "the cancel finds the handle of its sound");
    assert_eq!(recorder.borrow().stops[0], recorder.borrow().plays[0], "and stops that sound only");
}

#[test]
fn a_predicted_sound_is_not_played_again_on_verify_after_silent_events_filled_the_record() {
    let (recorder, mut views, mut bridge) = sound_then_silent_events_past_the_record();
    send(&mut views, &mut bridge, vec![(key(0), EventStatus::Verified(flash(1)))]);
    assert_eq!((recorder.borrow().plays.len(), recorder.borrow().stops.len()), (1, 0), "the guess came true: its sound goes on, no second one");
    render(&recorder, 4410);
    assert_eq!(recorder.borrow().mixer.as_ref().unwrap().voice_count(), 1);
}

#[test]
fn a_binding_that_names_no_sound_or_an_unknown_one_plays_nothing_and_a_run_without_output_is_silent() {
    let recorder = Recorder::new();
    let mut views = Views::<Burst>::new();
    views.set_sound_out(recorder.clone());
    views.sound("flash", long_clip());
    views.on_event_sound(|flash: &Flash| (flash.owner == 1).then_some("flash"));
    views.on_event_sound(|_flash: &Flash| Some("not-registered"));
    let mut bridge = offline_bridge();
    send(&mut views, &mut bridge, vec![(key(0), EventStatus::Verified(flash(0))), (key(1), EventStatus::Verified(flash(1)))]);
    assert_eq!(recorder.borrow().plays.len(), 1, "owner 1 only; the unknown name is skipped");

    let mut silent = Views::<Burst>::new();
    silent.sound("flash", long_clip());
    silent.on_event_sound(|_flash: &Flash| Some("flash"));
    send(&mut silent, &mut bridge, vec![(key(0), EventStatus::Predicted(flash(0))), (key(0), EventStatus::Canceled)]);
}

#[test]
fn a_sound_with_a_place_follows_rollbacks_and_comes_from_its_side() {
    let recorder = Recorder::new();
    let mut views = Views::<Burst>::new();
    views.set_sound_out(recorder.clone());
    views.sound("flash", long_clip());
    // Owner 1 is on the right, owner 0 has no sound.
    views.on_event_sound_at(|flash: &Flash| (flash.owner == 1).then(|| SoundAt::new([4.0, 0.0, 0.0], "flash").reach(10.0, 20.0)));
    let mut bridge = offline_bridge();
    send(&mut views, &mut bridge, vec![(key(0), EventStatus::Verified(flash(0))), (key(1), EventStatus::Predicted(flash(1)))]);
    send(&mut views, &mut bridge, vec![(key(1), EventStatus::Predicted(flash(1)))]);
    assert_eq!(recorder.borrow().plays.len(), 1);
    let samples = render(&recorder, 4410);
    let side = |side: usize| samples[samples.len() - 2000..].iter().skip(side).step_by(2).fold(0.0f32, |peak, v| peak.max(v.abs()));
    assert!(side(1) > 0.2 && side(0) < 0.01, "{} {}", side(0), side(1));
    send(&mut views, &mut bridge, vec![(key(1), EventStatus::Canceled)]);
    assert_eq!(recorder.borrow().stops, recorder.borrow().plays, "the guess was wrong");
}

// ---- the controls of ctx.audio() ----

type ProbeFn = Box<dyn FnMut(&mut ViewContext<'_, Burst>)>;

struct Probe {
    run: ProbeFn,
}

impl SceneView<Burst> for Probe {
    fn on_update(&mut self, ctx: &mut ViewContext<'_, Burst>) {
        (self.run)(ctx);
    }
}

fn flat_clip(frames: usize) -> Clip {
    Clip::from_stereo(RATE, vec![[0.5, 0.5]; frames]).unwrap()
}

#[test]
fn the_audio_of_a_view_plays_loops_changes_volume_and_has_a_master_volume() {
    let recorder = Recorder::new();
    let mut views = Views::<Burst>::new();
    views.set_sound_out(recorder.clone());
    views.sound("hum", flat_clip(2205));
    let handles = Rc::new(RefCell::new(Vec::new()));
    let for_probe = handles.clone();
    views.scene_view(Probe {
        run: Box::new(move |ctx| {
            if !for_probe.borrow().is_empty() {
                return;
            }
            assert!(ctx.audio().has_sound("hum") && !ctx.audio().has_sound("nope"));
            let looped = ctx.audio().play_named_with("hum", 1.0, true).unwrap();
            let quiet = ctx.audio().play_named_with("hum", 0.2, false).unwrap();
            let plain = ctx.audio().play_named("hum").unwrap();
            for_probe.borrow_mut().extend([looped, quiet, plain]);
        }),
    });
    let mut bridge = offline_bridge();
    send(&mut views, &mut bridge, vec![]);
    let [looped, quiet, plain] = <[SoundHandle; 3]>::try_from(handles.borrow().clone()).unwrap();
    render(&recorder, 22_050); // half a second: the 50 ms clips ended, the loop did not
    assert!(!recorder.borrow().is_playing(plain) && !recorder.borrow().is_playing(quiet));
    assert!(recorder.borrow().is_playing(looped));

    // The loop is the only voice; its volume follows set_volume, and the master volume scales it.
    let level = |recorder: &Rc<RefCell<Recorder>>| {
        let samples = render(recorder, 4410);
        peak(&samples[samples.len() - 2000..])
    };
    assert!((level(&recorder) - 0.5).abs() < 0.01);
    let mut probe_views = views;
    probe_views.scene_view(Probe {
        run: Box::new(move |ctx| {
            ctx.audio().set_volume(looped, 0.5);
            ctx.audio().set_master_volume(0.5);
            assert_eq!(ctx.audio().master_volume(), 0.5);
        }),
    });
    send(&mut probe_views, &mut bridge, vec![]);
    assert!((level(&recorder) - 0.125).abs() < 0.01, "0.5 x 0.5 x 0.5");
}

#[test]
fn a_view_turns_the_music_down_and_mutes_it_without_touching_the_effects() {
    let recorder = Recorder::new();
    let mut views = Views::<Burst>::new();
    // The bus is named before the clip, and the volume is set before the output is there.
    views.sound_bus("theme", Bus::Music);
    views.sound("theme", flat_clip(2205));
    views.sound("hum", flat_clip(2205));
    let step = Rc::new(RefCell::new(0));
    let now = step.clone();
    views.scene_view(Probe {
        run: Box::new(move |ctx| {
            let audio = ctx.audio();
            match *now.borrow() {
                0 => audio.set_bus_volume(Bus::Music, 0.5),
                1 => {
                    audio.play_named_with("theme", 1.0, true).unwrap();
                }
                2 => {
                    audio.set_bus_muted(Bus::Music, true);
                    assert!(audio.is_bus_muted(Bus::Music) && !audio.is_bus_muted(Bus::Effects));
                    audio.set_bus_volume(Bus::Music, 0.2); // changed while muted: still silent
                    assert_eq!(audio.bus_volume(Bus::Music), 0.2);
                }
                3 => {
                    audio.play_named_with("hum", 1.0, true).unwrap();
                }
                4 => {
                    audio.set_bus_volume(Bus::Effects, f32::NAN);
                    audio.set_bus_muted(Bus::Music, false);
                }
                _ => {}
            }
        }),
    });
    let mut bridge = offline_bridge();
    send(&mut views, &mut bridge, vec![]);
    views.set_sound_out(recorder.clone());
    for (at, level) in [(1, 0.25), (2, 0.0), (3, 0.5), (4, 0.1)] {
        *step.borrow_mut() = at;
        send(&mut views, &mut bridge, vec![]);
        let samples = render(&recorder, 4410);
        let heard = peak(&samples[samples.len() - 2000..]);
        assert!((heard - level).abs() < 0.01, "step {at}: heard {heard}, expected {level}");
    }
}

#[test]
fn the_volumes_that_a_player_chose_are_heard_in_the_next_run() {
    let dir = std::env::temp_dir().join(format!("orr_app_event_sound_volumes_{}", std::process::id()));
    let _ = std::fs::remove_dir_all(&dir);
    let file = dir.join("audio.txt");
    // Each run is a new game: its default music volume is 0.5. `chosen` is what the player does in the menu.
    let run = |chosen: fn(&mut orr_app::Audio)| {
        let recorder = Recorder::new();
        let mut views = Views::<Burst>::new();
        views.sound_bus("theme", Bus::Music);
        views.sound("theme", flat_clip(2205));
        views.bus_volume(Bus::Music, 0.5);
        views.remember_audio(&file);
        views.set_sound_out(recorder.clone());
        views.scene_view(Probe {
            run: Box::new(move |ctx| {
                chosen(ctx.audio());
                ctx.audio().play_named_with("theme", 1.0, true).unwrap();
            }),
        });
        send(&mut views, &mut offline_bridge(), vec![]);
        views.store_audio();
        let samples = render(&recorder, 4410);
        peak(&samples[samples.len() - 2000..])
    };
    let near = |heard: f32, level: f32| assert!((heard - level).abs() < 0.01, "heard {heard}, expected {level}");
    // The clip is recorded at 0.5.
    near(run(|_| {}), 0.25);
    assert!(!file.exists(), "nothing was chosen, so nothing is written");
    near(run(|audio| audio.set_bus_volume(Bus::Music, 0.2)), 0.1);
    near(run(|_| {}), 0.1);
    near(run(|audio| audio.set_bus_muted(Bus::Music, true)), 0.0);
    near(run(|_| {}), 0.0);
    near(run(|audio| audio.set_bus_muted(Bus::Music, false)), 0.1);
    near(run(|audio| audio.set_master_volume(0.5)), 0.05);
    near(run(|_| {}), 0.05);
    let _ = std::fs::remove_dir_all(dir);
}

// ---- the music that the state of the game chooses ----

/// A game whose music is the name in `track`: `calm` is heard on the left side only and `fight` on the right.
struct Tuned {
    recorder: Rc<RefCell<Recorder>>,
    views: Views<Burst>,
    bridge: InProc<Burst, PlayHost<Burst>>,
    track: Rc<RefCell<Option<&'static str>>>,
}

impl Tuned {
    fn new() -> Self {
        let (recorder, track) = (Recorder::new(), Rc::new(RefCell::new(Some("calm"))));
        let mut views = Views::<Burst>::new();
        views.set_sound_out(recorder.clone());
        let side = |left, right| Clip::from_stereo(RATE, vec![[left, right]; 2205]).unwrap();
        views.sound("calm", side(0.4, 0.0));
        views.sound("fight", side(0.0, 0.8).volume(0.5));
        let now = track.clone();
        views.music(move |_frame| *now.borrow());
        Self { recorder, views, bridge: offline_bridge(), track }
    }

    /// Plays `track` for `pictures` 60ths of a second. How loud the left and the right side are at the end.
    fn play(&mut self, track: Option<&'static str>, pictures: usize) -> [f32; 2] {
        *self.track.borrow_mut() = track;
        let mut last = Vec::new();
        for _ in 0..pictures {
            send(&mut self.views, &mut self.bridge, vec![]);
            last = render(&self.recorder, 735);
        }
        [0, 1].map(|side| last[last.len() - 100..].iter().skip(side).step_by(2).fold(0.0f32, |peak, v| peak.max(v.abs())))
    }

    #[track_caller]
    fn hears(&mut self, track: Option<&'static str>, pictures: usize, expected: [f32; 2]) {
        let heard = self.play(track, pictures);
        assert!(heard.iter().zip(expected).all(|(heard, expected)| (heard - expected).abs() < 0.03), "heard {heard:?}, expected {expected:?}");
    }

    fn counts(&self) -> (usize, usize) {
        (self.recorder.borrow().plays.len(), self.recorder.borrow().stops.len())
    }
}

#[test]
fn the_music_goes_over_into_the_track_that_the_game_names() {
    let mut game = Tuned::new();
    game.hears(Some("calm"), 3, [0.4, 0.0]); // at once: nothing played before
    game.hears(Some("calm"), 200, [0.4, 0.0]); // again and again
    assert_eq!(game.counts(), (1, 0));
    // Half way both are heard, together as loud as one. The clip of the other one has a volume of its own.
    game.hears(Some("fight"), 30, [0.283, 0.283]);
    game.hears(Some("fight"), 40, [0.0, 0.4]);
    assert_eq!(game.counts(), (2, 1));
    // A game that changes its mind gets the old track back from where it is.
    game.hears(Some("calm"), 30, [0.283, 0.283]);
    game.hears(Some("fight"), 60, [0.0, 0.4]);
    assert_eq!(game.counts(), (3, 2));
    // A new session, as after a restart or a load, does not start the music again.
    game.views.session_replaced();
    game.hears(Some("fight"), 5, [0.0, 0.4]);
    assert_eq!(game.counts(), (3, 2));
    game.hears(None, 30, [0.0, 0.283]);
    game.hears(None, 40, [0.0, 0.0]);
    assert_eq!(game.counts(), (3, 3));
    game.hears(Some("calm"), 3, [0.4, 0.0]);
}

#[test]
fn the_music_is_in_the_music_bus_and_a_name_without_a_sound_is_silence() {
    let mut game = Tuned::new();
    game.views.bus_volume(Bus::Effects, 0.0);
    game.views.bus_volume(Bus::Music, 0.5);
    game.hears(Some("calm"), 3, [0.2, 0.0]);
    game.views.sound_bus("fight", Bus::Speech);
    game.hears(Some("fight"), 70, [0.0, 0.4]);
    game.hears(Some("fihgt"), 70, [0.0, 0.0]);
    assert_eq!(game.counts(), (2, 2));
}

#[test]
fn a_track_has_its_own_volume_also_in_the_middle_of_the_fade() {
    let mut game = Tuned::new();
    game.views.sound_volume("calm", 0.5);
    game.views.sound_volume("fight", 0.25); // times the 0.5 of its clip
    game.views.bus_volume(Bus::Music, 0.8);
    game.hears(Some("calm"), 3, [0.16, 0.0]);
    game.hears(Some("fight"), 30, [0.113, 0.057]);
    game.hears(Some("fight"), 40, [0.0, 0.08]);
    game.hears(Some("calm"), 70, [0.16, 0.0]);
}

#[test]
fn the_game_says_how_long_the_music_takes_to_change() {
    let mut game = Tuned::new();
    game.views.music_fade(3.0);
    game.hears(Some("calm"), 3, [0.4, 0.0]);
    game.hears(Some("fight"), 90, [0.283, 0.283]);
    game.hears(Some("fight"), 100, [0.0, 0.4]);
    // At once, into another track and into silence. What is not a number is read as 0.
    for seconds in [0.0, -1.0, f32::NAN] {
        game.views.music_fade(seconds);
        game.hears(Some("calm"), 4, [0.4, 0.0]);
        game.hears(None, 4, [0.0, 0.0]);
        game.hears(Some("fight"), 4, [0.0, 0.4]);
    }
    // Even without an end it is a minute at most.
    game.views.music_fade(f32::INFINITY);
    game.hears(Some("calm"), 30 * 60, [0.283, 0.283]);
}

#[test]
fn a_sound_has_its_own_volume_however_it_is_played() {
    let heard = |volume: Option<f32>, play: fn(&mut orr_app::Audio)| {
        let recorder = Recorder::new();
        let mut views = Views::<Burst>::new();
        // The volume is set before the clip is there.
        if let Some(volume) = volume {
            views.sound_volume("hum", volume);
        }
        views.sound("hum", flat_clip(22_050).volume(0.5));
        views.sound("other", flat_clip(22_050));
        views.set_sound_out(recorder.clone());
        views.scene_view(Probe { run: Box::new(move |ctx| play(ctx.audio())) });
        send(&mut views, &mut offline_bridge(), vec![]);
        let samples = render(&recorder, 4410);
        peak(&samples[samples.len() - 2000..])
    };
    let near = |heard: f32, level: f32| assert!((heard - level).abs() < 0.01, "heard {heard}, expected {level}");
    // The clip is recorded at 0.5 and has a volume of 0.5; `play_named_with` takes the place of the second.
    let once: fn(&mut orr_app::Audio) = |audio| assert!(audio.play_named("hum").is_some());
    let with: fn(&mut orr_app::Audio) = |audio| assert!(audio.play_named_with("hum", 0.8, true).is_some());
    near(heard(None, once), 0.25);
    near(heard(None, with), 0.4);
    near(heard(Some(0.4), once), 0.1);
    near(heard(Some(0.4), with), 0.16);
    near(heard(Some(7.0), once), 0.25);
    near(heard(Some(f32::NAN), once), 0.0);
    near(heard(Some(0.4), |audio| assert!(audio.play_named("other").is_some())), 0.5);
}

#[test]
fn the_old_track_goes_on_while_there_is_no_voice_for_the_next() {
    let mut game = Tuned::new();
    game.hears(Some("calm"), 3, [0.4, 0.0]);
    let silence = Clip::from_stereo(RATE, vec![[0.0; 2]; 2205]).unwrap().looped();
    let mut others = Vec::new();
    while let Some(other) = game.recorder.borrow_mut().mixer().play(&silence) {
        others.push(other);
    }
    game.hears(Some("fight"), 70, [0.4, 0.0]);
    game.recorder.borrow_mut().mixer().stop(others[0]);
    game.hears(Some("fight"), 70, [0.0, 0.4]);
}

// ---- WAV files as clips ----

fn wav(rate: u32, channels: u16, samples: &[i16]) -> Vec<u8> {
    let data: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
    let mut fmt = Vec::new();
    fmt.extend_from_slice(&1u16.to_le_bytes());
    fmt.extend_from_slice(&channels.to_le_bytes());
    fmt.extend_from_slice(&rate.to_le_bytes());
    fmt.extend_from_slice(&(rate * u32::from(channels) * 2).to_le_bytes());
    fmt.extend_from_slice(&(channels * 2).to_le_bytes());
    fmt.extend_from_slice(&16u16.to_le_bytes());
    let mut out = b"RIFF".to_vec();
    out.extend_from_slice(&((4 + 8 + fmt.len() + 8 + data.len()) as u32).to_le_bytes());
    out.extend_from_slice(b"WAVE");
    out.extend_from_slice(b"fmt ");
    out.extend_from_slice(&(fmt.len() as u32).to_le_bytes());
    out.extend_from_slice(&fmt);
    out.extend_from_slice(b"data");
    out.extend_from_slice(&(data.len() as u32).to_le_bytes());
    out.extend_from_slice(&data);
    out
}

#[test]
fn a_wav_clip_keeps_its_length_in_seconds_on_an_output_of_another_rate() {
    // One second of a constant 0.5 level at 22050 Hz, mono, played on a 44100 Hz mixer.
    let clip = clip_from_wav(&wav(22_050, 1, &vec![16_384i16; 22_050])).unwrap();
    let mut mixer = OfflineAudio::new_offline(AudioConfig::default(), RATE).unwrap();
    let id = mixer.play(&clip).unwrap();
    fn render(mixer: &mut OfflineAudio, frames: usize) -> Vec<f32> {
        let mut samples = vec![0.0; frames * 2];
        for block in samples.chunks_mut(256) {
            mixer.render(block).unwrap();
        }
        samples
    }
    let first = render(&mut mixer, 41_000); // 0.93 s
    assert!((peak(&first[first.len() - 2000..]) - 0.5).abs() < 0.02, "16384 / 32768 is 0.5, on both sides");
    assert!(mixer.is_playing(id), "still playing at 0.93 s");
    let rest = render(&mut mixer, 8_000); // to 1.11 s
    assert!(peak(&rest[rest.len() - 2000..]) < 0.001 && !mixer.is_playing(id), "over at 1.11 s: resampled, not sped up");
}

#[test]
fn a_stereo_wav_keeps_its_two_sides() {
    // Left 0.5, right -0.25.
    let samples: Vec<i16> = (0..4410).flat_map(|_| [16_384i16, -8_192i16]).collect();
    let clip = clip_from_wav(&wav(RATE, 2, &samples)).unwrap();
    let mut mixer = OfflineAudio::new_offline(AudioConfig::default(), RATE).unwrap();
    mixer.play(&clip).unwrap();
    let mut out = vec![0.0; 2 * 2000];
    for block in out.chunks_mut(256) {
        mixer.render(block).unwrap();
    }
    let (left, right) = (out[2 * 1500], out[2 * 1500 + 1]);
    assert!((left - 0.5).abs() < 0.01 && (right + 0.25).abs() < 0.01, "left {left} right {right}");
}

#[test]
fn a_wav_of_music_length_plays_past_ten_seconds() {
    // 12 seconds of stereo at 8000 Hz; only the last second is loud, left 0.5 and right -0.25.
    let samples: Vec<i16> = (0..96_000).flat_map(|i| if i < 88_000 { [0, 0] } else { [16_384i16, -8_192] }).collect();
    let clip = clip_from_wav(&wav(8_000, 2, &samples)).unwrap();
    let mut mixer = OfflineAudio::new_offline(AudioConfig::default(), 8_000).unwrap();
    let id = mixer.play(&clip).unwrap();
    let mut out = vec![0.0; 2 * 8_000 * 13];
    for block in out.chunks_mut(256) {
        mixer.render(block).unwrap();
    }
    let at = |tenths: usize| (out[2 * 800 * tenths], out[2 * 800 * tenths + 1]);
    assert_eq!(at(105), (0.0, 0.0));
    let (left, right) = at(115);
    assert!((left - 0.5).abs() < 0.01 && (right + 0.25).abs() < 0.01, "left {left} right {right}");
    assert!(!mixer.is_playing(id), "over after 12 seconds");
}
