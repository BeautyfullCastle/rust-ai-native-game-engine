//! Save slots against a real offline bridge: save the verified frame, load it into a new session,
//! and refuse damaged, foreign and mismatched files without touching the run. No window.
use std::cell::{Cell, RefCell};
use std::fs;
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::time::Duration;

use bytemuck::{Pod, Zeroable};
use orr_app::{Action, Labels, SaveWords, Screens, EventState, SaveError, SaveMigration, SaveNotice, SaveStore, SceneView, ViewContext, Views, SAVE_VERSION};
use orr_bridge::{Bridge, BridgeConfig, InProc, PlayConfig, PlayHost, PlaySession, PlayerSlot};
use orr_sim::{ComponentRegistryBuilder, Frame, Game, SimContext, System};

const SEED: u64 = 7;
const RATE: u32 = 60;

// ---- a small game with state in a singleton, entities, the frame random numbers and an event ----

#[repr(C)]
#[derive(Clone, Copy, Default, PartialEq, Eq, Debug, Pod, Zeroable)]
struct Step {
    add: u32,
    _pad: u32,
}

#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Debug, Pod, Zeroable)]
struct Total {
    value: u64,
    noise: u64,
}

#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Debug, Pod, Zeroable)]
struct Dot {
    born: u64,
}

/// Every 25 points of the total: a checkpoint.
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Debug, Pod, Zeroable)]
struct Mark {
    level: u32,
    _pad: u32,
}

struct Counter;

impl Game for Counter {
    type Input = Step;
    type Command = ();
    type Event = Mark;
    type Config = ();

    fn register(builder: &mut ComponentRegistryBuilder) {
        builder.register_component::<Dot>("Dot");
        builder.register_singleton::<Total>("Total");
    }

    fn setup(frame: &mut Frame, _config: &()) {
        frame.set_singleton(Total { value: 0, noise: 0 });
    }

    fn systems() -> Vec<Box<dyn System<Self>>> {
        vec![Box::new(Tally)]
    }
}

struct Tally;

impl System<Counter> for Tally {
    fn name(&self) -> &'static str {
        "Tally"
    }

    fn run(&mut self, ctx: &mut SimContext<Counter>) {
        let add = ctx.inputs.input(PlayerSlot(0)).add;
        let noise = ctx.rng().next_u32();
        let before = ctx.frame.singleton::<Total>().value;
        let total = ctx.frame.singleton_mut::<Total>();
        total.value += u64::from(add);
        total.noise = total.noise.wrapping_add(u64::from(noise));
        let after = total.value;
        if ctx.tick % 7 == 0 {
            let dot = ctx.frame.spawn();
            ctx.frame.add(dot, Dot { born: ctx.tick });
        }
        if after / 25 != before / 25 {
            ctx.emit(Mark { level: (after / 25) as u32, _pad: 0 });
        }
    }
}

// ---- helpers ----

fn temp_dir(name: &str) -> PathBuf {
    let dir = std::env::temp_dir().join(format!("orr_app_saves_{name}_{}", std::process::id()));
    let _ = fs::remove_dir_all(&dir);
    dir
}

type Bridged = InProc<Counter, PlayHost<Counter>>;

fn bridge_of(session: PlaySession<Counter>) -> Bridged {
    InProc::new(PlayHost::new(session, PlayerSlot(0)), BridgeConfig::default())
}

fn new_run() -> Bridged {
    bridge_of(PlaySession::<Counter>::new(PlayConfig::new(1, SEED, RATE), ()))
}

/// Runs `ticks` ticks of input 1 and gives the views each frame.
fn play(bridge: &mut Bridged, views: &mut Views<Counter>, ticks: u32) {
    for _ in 0..ticks {
        bridge.set_input(PlayerSlot(0), Step { add: 1, _pad: 0 }).unwrap();
        bridge.step(1);
        let update = bridge.poll_view();
        views.dispatch(bridge, &update, &[]);
    }
}

fn views_in(dir: &Path, game: &str, version: u32) -> Views<Counter> {
    let mut views = Views::<Counter>::new();
    views.enable_saves(SaveStore::at(dir, game, version).unwrap(), 1, RATE);
    views
}

fn checksum(bridge: &Bridged) -> u64 {
    bridge.snapshot().unwrap().verified().unwrap().checksum()
}

fn load_into_new_bridge(views: &mut Views<Counter>, slot: &str) -> Bridged {
    views.load_game(slot).expect("the save loads");
    let loaded = views.take_load().expect("an accepted load waits for the end of the frame");
    bridge_of(loaded.into_session::<Counter>(SEED).expect("the session starts"))
}

// ---- save and load ----

#[test]
fn a_loaded_session_has_the_saved_checksum_and_then_plays_exactly_like_the_original() {
    let dir = temp_dir("roundtrip");
    let (mut bridge, mut views) = (new_run(), views_in(&dir, "counter", 1));
    play(&mut bridge, &mut views, 120);
    let at_save = checksum(&bridge);
    let info = views.save_game("quick", "after 120 ticks").expect("saved");
    assert_eq!((info.tick, info.checksum, info.players, info.tick_rate), (120, at_save, 1, RATE));
    assert_eq!(views.save_game("quick", "x").map(|i| i.slot), Ok("quick".to_string()), "a slot can be written again");

    // The original goes on. The loaded session starts from the save, not from the end of the original.
    play(&mut bridge, &mut views, 60);
    assert_ne!(checksum(&bridge), at_save);
    let mut loaded = load_into_new_bridge(&mut views, "quick");
    let first = loaded.poll_view();
    assert_eq!(first.snapshot.expect("a first snapshot").tick(), 120);
    assert_eq!(checksum(&loaded), at_save, "the checksum after the load is the saved one");

    // Same state and same inputs make the same future (the random numbers are part of the frame).
    let mut reference = new_run();
    let mut scratch = Views::<Counter>::new();
    play(&mut reference, &mut scratch, 180);
    play(&mut loaded, &mut scratch, 60);
    assert_eq!(checksum(&loaded), checksum(&reference), "120 saved ticks and 60 more equal 180 straight ticks");
    assert_eq!(loaded.snapshot().unwrap().tick(), 180);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn slots_are_listed_in_name_order_and_deleted() {
    let dir = temp_dir("slots");
    let (mut bridge, mut views) = (new_run(), views_in(&dir, "counter", 1));
    assert!(views.save_game("a", "x").unwrap_err().to_string().contains("verified"), "nothing to save before the first frame");
    play(&mut bridge, &mut views, 10);
    views.save_game("beta", "second").unwrap();
    play(&mut bridge, &mut views, 5);
    views.save_game("alpha", "first").unwrap();
    let store = SaveStore::at(&dir, "counter", 1).unwrap();
    let list = store.list().unwrap();
    assert_eq!(list.iter().map(|e| e.slot.as_str()).collect::<Vec<_>>(), ["alpha", "beta"]);
    let (alpha, beta) = (list[0].info.clone().unwrap(), list[1].info.clone().unwrap());
    assert_eq!((alpha.label.as_str(), alpha.tick, beta.label.as_str(), beta.tick), ("first", 15, "second", 10));
    assert!(alpha.saved_at > 1_600_000_000, "the time of the save is set");

    store.delete("alpha").unwrap();
    assert_eq!(store.list().unwrap().iter().map(|e| e.slot.as_str()).collect::<Vec<_>>(), ["beta"]);
    assert_eq!(store.delete("alpha").unwrap_err(), SaveError::NotFound("alpha".to_string()));
    assert_eq!(store.delete("../x").unwrap_err(), SaveError::BadSlot("../x".to_string()));
    assert!(SaveStore::at(dir.join("nothing-here"), "counter", 1).unwrap().list().unwrap().is_empty(), "no folder is an empty list");
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn a_damaged_save_is_refused_and_the_run_is_untouched() {
    let dir = temp_dir("damaged");
    let (mut bridge, mut views) = (new_run(), views_in(&dir, "counter", 1));
    play(&mut bridge, &mut views, 30);
    views.save_game("good", "").unwrap();
    let before = checksum(&bridge);
    let good = fs::read(dir.join("slot-good.orrsave")).unwrap();

    let mut flipped = good.clone();
    let middle = flipped.len() / 2;
    flipped[middle] ^= 0x40;
    fs::write(dir.join("slot-flipped.orrsave"), &flipped).unwrap();
    fs::write(dir.join("slot-cut.orrsave"), &good[..good.len() - 20]).unwrap();
    fs::write(dir.join("slot-garbage.orrsave"), b"not a save at all").unwrap();
    fs::write(dir.join("slot-empty.orrsave"), b"").unwrap();
    for slot in ["flipped", "cut", "garbage", "empty"] {
        let error = views.load_game(slot).unwrap_err();
        assert!(matches!(error, SaveError::Corrupt(_)), "{slot}: {error}");
        assert!(views.take_load().is_none(), "{slot}: a refused load asks for no new session");
        assert!(views.save_game("noop", "").is_ok(), "the run still saves");
    }
    assert_eq!(views.load_game("missing").unwrap_err(), SaveError::NotFound("missing".to_string()));
    play(&mut bridge, &mut views, 1);
    assert_ne!(checksum(&bridge), before, "the run goes on after the refusals");
    assert_eq!(bridge.snapshot().unwrap().tick(), 31);
    // The good file next to the bad ones still loads, and the list tells which files are bad.
    views.load_game("good").unwrap();
    assert!(views.take_load().is_some());
    let list = SaveStore::at(&dir, "counter", 1).unwrap().list().unwrap();
    assert_eq!(list.iter().filter(|e| e.info.is_ok()).count(), 2, "good and noop");
    assert_eq!(list.iter().filter(|e| e.info.is_err()).count(), 4);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn an_unknown_format_version_is_refused_with_both_versions_named() {
    let dir = temp_dir("version");
    let (mut bridge, mut views) = (new_run(), views_in(&dir, "counter", 1));
    play(&mut bridge, &mut views, 5);
    views.save_game("old", "").unwrap();
    let path = dir.join("slot-old.orrsave");
    let mut bytes = fs::read(&path).unwrap();
    bytes[4..8].copy_from_slice(&(SAVE_VERSION + 1).to_le_bytes());
    fs::write(&path, bytes).unwrap();
    let error = views.load_game("old").unwrap_err();
    assert_eq!(error, SaveError::UnsupportedVersion { found: SAVE_VERSION + 1, supported: SAVE_VERSION });
    assert!(error.to_string().contains(&format!("version {}", SAVE_VERSION + 1)) && error.to_string().contains("not migrated"), "{error}");
    assert!(views.take_load().is_none());
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn a_save_of_another_game_or_game_version_or_player_count_is_refused() {
    let dir = temp_dir("foreign");
    let (mut bridge, mut views) = (new_run(), views_in(&dir, "counter", 1));
    play(&mut bridge, &mut views, 5);
    views.save_game("slot", "").unwrap();

    let mut other_game = views_in(&dir, "other-game", 1);
    assert_eq!(other_game.load_game("slot").unwrap_err(), SaveError::ForeignGame { found: "counter".into(), expected: "other-game".into() });
    let mut newer = views_in(&dir, "counter", 2);
    assert_eq!(newer.load_game("slot").unwrap_err(), SaveError::GameVersion { found: 1, expected: 2 });
    let mut two_players = Views::<Counter>::new();
    two_players.enable_saves(SaveStore::at(&dir, "counter", 1).unwrap(), 2, RATE);
    assert!(matches!(two_players.load_game("slot").unwrap_err(), SaveError::Mismatch(_)));
    let mut other_rate = Views::<Counter>::new();
    other_rate.enable_saves(SaveStore::at(&dir, "counter", 1).unwrap(), 1, 30);
    assert!(matches!(other_rate.load_game("slot").unwrap_err(), SaveError::Mismatch(_)));
    for views in [&mut other_game, &mut newer, &mut two_players, &mut other_rate] {
        assert!(views.take_load().is_none());
    }
    // The save itself is fine for the run it belongs to.
    assert!(views.load_game("slot").is_ok());
    let _ = fs::remove_dir_all(dir);
}

/// A frame of the right file shape but of another game: the registry does not match, so the load stops
/// before it can start a session.
#[test]
fn a_frame_of_a_game_with_other_types_is_refused_even_with_a_matching_header() {
    #[repr(C)]
    #[derive(Clone, Copy, Pod, Zeroable)]
    struct Other {
        x: u64,
    }
    struct Stranger;
    impl Game for Stranger {
        type Input = Step;
        type Command = ();
        type Event = Mark;
        type Config = ();
        fn register(builder: &mut ComponentRegistryBuilder) {
            builder.register_component::<Other>("Other");
        }
        fn setup(_frame: &mut Frame, _config: &()) {}
        fn systems() -> Vec<Box<dyn System<Self>>> {
            Vec::new()
        }
    }
    let dir = temp_dir("stranger");
    let session = PlaySession::<Stranger>::new(PlayConfig::new(1, SEED, RATE), ());
    SaveStore::at(&dir, "counter", 1).unwrap().write("theirs", "", session.frame(), 1, RATE).unwrap();
    let mut views = views_in(&dir, "counter", 1);
    assert!(matches!(views.load_game("theirs").unwrap_err(), SaveError::Corrupt(_)));
    assert!(views.take_load().is_none());
    let _ = fs::remove_dir_all(dir);
}

/// A slot file that is read-only (Windows) or in a folder without write permission (Unix) makes the next
/// write fail. The old save must still be there and load.
#[cfg(windows)]
#[test]
fn a_failed_write_keeps_the_old_save_loadable() {
    let dir = temp_dir("failed_write");
    let (mut bridge, mut views) = (new_run(), views_in(&dir, "counter", 1));
    play(&mut bridge, &mut views, 20);
    let saved = views.save_game("slot", "old").unwrap();
    let path = dir.join("slot-slot.orrsave");
    let mut permissions = fs::metadata(&path).unwrap().permissions();
    permissions.set_readonly(true);
    fs::set_permissions(&path, permissions.clone()).unwrap();
    play(&mut bridge, &mut views, 20);
    assert!(matches!(views.save_game("slot", "new"), Err(SaveError::Io(_))));
    #[allow(clippy::permissions_set_readonly_false)]
    permissions.set_readonly(false);
    fs::set_permissions(&path, permissions).unwrap();
    let info = SaveStore::at(&dir, "counter", 1).unwrap().info("slot").unwrap();
    assert_eq!((info.label.as_str(), info.tick, info.checksum), ("old", saved.tick, saved.checksum));
    assert!(views.load_game("slot").is_ok());
    let leftovers = fs::read_dir(&dir).unwrap().filter(|e| e.as_ref().unwrap().file_name().to_string_lossy().ends_with(".tmp")).count();
    assert_eq!(leftovers, 0);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn a_run_without_save_slots_refuses_with_a_reason_that_names_the_networked_case() {
    let mut views = Views::<Counter>::new();
    let mut bridge = new_run();
    play(&mut bridge, &mut views, 3);
    let error = views.save_game("a", "").unwrap_err();
    assert!(matches!(error, SaveError::Unavailable(_)), "{error}");
    assert!(error.to_string().contains("networked"), "the message names the networked case: {error}");
    assert!(matches!(views.load_game("a"), Err(SaveError::Unavailable(_))));
}

// ---- from a view: save and load calls, notices and checkpoints ----

#[derive(Default)]
struct Seen {
    notices: Vec<SaveNotice>,
    saved: Vec<Result<u64, String>>,
    loaded: Vec<Result<u64, String>>,
    listed: Vec<usize>,
}

/// A scene view that saves at tick 10, loads at tick 20, fails to load at tick 21 and reads the notice.
struct Slots {
    seen: Rc<RefCell<Seen>>,
}

impl SceneView<Counter> for Slots {
    fn on_update(&mut self, ctx: &mut ViewContext<'_, Counter>) {
        let mut seen = self.seen.borrow_mut();
        if let Some(notice) = ctx.save_notice() {
            if seen.notices.last() != Some(notice) {
                seen.notices.push(notice.clone());
            }
        }
        match ctx.tick() {
            10 => seen.saved.push(ctx.save_game("view", "from a view").map(|i| i.tick).map_err(|e| e.to_string())),
            20 => {
                seen.loaded.push(ctx.load_game("view").map(|i| i.tick).map_err(|e| e.to_string()));
                seen.listed.push(ctx.list_saves().unwrap().len());
            }
            21 => seen.loaded.push(ctx.load_game("nothing").map(|i| i.tick).map_err(|e| e.to_string())),
            _ => {}
        }
    }
}

#[test]
fn a_view_saves_loads_lists_and_reads_the_notice() {
    let dir = temp_dir("view");
    let seen = Rc::new(RefCell::new(Seen::default()));
    let (mut bridge, mut views) = (new_run(), views_in(&dir, "counter", 1));
    views.scene_view(Slots { seen: seen.clone() });
    play(&mut bridge, &mut views, 25);
    let seen = seen.borrow();
    assert_eq!(seen.saved, vec![Ok(10)]);
    assert_eq!(seen.loaded[0], Ok(10));
    assert!(seen.loaded[1].as_ref().unwrap_err().contains("no save in slot"));
    assert_eq!(seen.listed, vec![1]);
    assert!(matches!(seen.notices[0], SaveNotice::Saved { tick: 10, .. }));
    assert!(seen.notices.iter().any(|n| matches!(n, SaveNotice::Loaded { tick: 10, .. })));
    assert!(matches!(seen.notices.last(), Some(SaveNotice::Failed(_))), "the last call failed");
    drop(seen);
    assert!(views.take_load().is_some(), "the accepted load waits for the end of the frame");
    let _ = fs::remove_dir_all(dir);
}

/// Counts the frames in which the notice is there.
struct NoticeFrames(Rc<RefCell<u32>>);

impl SceneView<Counter> for NoticeFrames {
    fn on_update(&mut self, ctx: &mut ViewContext<'_, Counter>) {
        *self.0.borrow_mut() += u32::from(ctx.save_notice().is_some());
    }
}

#[test]
fn a_notice_stays_as_long_on_a_fast_screen_as_on_a_slow_one() {
    let dir = temp_dir("notice_time");
    // `None`: nobody says how long a frame is, as in a window-free run.
    for (rate, about) in [(None, 150u32), (Some(30.0f32), 75), (Some(60.0), 150), (Some(144.0), 360), (Some(1000.0), 2500)] {
        let shown = Rc::new(RefCell::new(0));
        let (mut bridge, mut views) = (new_run(), views_in(&dir, "counter", 1));
        views.scene_view(NoticeFrames(shown.clone()));
        if let Some(rate) = rate {
            views.set_frame_seconds(1.0 / rate);
        }
        play(&mut bridge, &mut views, 1);
        views.save_game("slot", "").unwrap();
        play(&mut bridge, &mut views, about * 2);
        // The frame in which the time runs out does not show the notice.
        assert!(shown.borrow().abs_diff(about) <= 1, "{rate:?}: {} frames, not about {about}", shown.borrow());
    }
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn a_checkpoint_event_saves_into_its_slot_with_the_label_of_the_game() {
    let dir = temp_dir("checkpoint");
    let (mut bridge, mut views) = (new_run(), views_in(&dir, "counter", 1));
    views.checkpoint_on("checkpoint", |mark: &Mark| (mark.level >= 1).then(|| format!("Stage {}", mark.level)));
    play(&mut bridge, &mut views, 24);
    assert!(SaveStore::at(&dir, "counter", 1).unwrap().list().unwrap().is_empty(), "no checkpoint before the event");
    play(&mut bridge, &mut views, 1);
    let store = SaveStore::at(&dir, "counter", 1).unwrap();
    let info = store.info("checkpoint").unwrap();
    assert_eq!((info.label.as_str(), info.tick), ("Stage 1", 25));
    play(&mut bridge, &mut views, 25);
    let info = store.info("checkpoint").unwrap();
    assert_eq!((info.label.as_str(), info.tick), ("Stage 2", 50), "the next checkpoint replaces the slot");
    // The checkpoint loads like any save.
    let mut loaded = load_into_new_bridge(&mut views, "checkpoint");
    assert_eq!(loaded.poll_view().snapshot.expect("a first snapshot").tick(), 50);
    let _ = fs::remove_dir_all(dir);
}

// ---- the autosave ----

/// Views that autosave every second of game time into "auto" while `on` is true.
fn autosaving(dir: &Path, on: &Rc<Cell<bool>>) -> Views<Counter> {
    let mut views = views_in(dir, "counter", 1);
    let on = on.clone();
    views.autosave("auto", Duration::from_secs(1), move || on.get().then(|| "AUTOSAVE".to_string()));
    views
}

/// The tick of the save in "auto" when no write is on its way. Any call that touches the slots waits for the
/// writer, also one that fails.
fn auto_tick(views: &mut Views<Counter>, dir: &Path) -> Option<u64> {
    let _ = views.load_game("no-such-slot");
    SaveStore::at(dir, "counter", 1).unwrap().info("auto").ok().map(|info| info.tick)
}

#[test]
fn the_autosave_follows_the_time_that_is_played_and_says_nothing() {
    let dir = temp_dir("auto");
    let on = Rc::new(Cell::new(false));
    let (mut bridge, mut views) = (new_run(), autosaving(&dir, &on));
    let shown = Rc::new(RefCell::new(0));
    views.scene_view(NoticeFrames(shown.clone()));
    play(&mut bridge, &mut views, 200); // the title screen
    on.set(true);
    play(&mut bridge, &mut views, 60);
    assert!(!dir.exists(), "one second starts with the first frame of the game, tick 201");
    play(&mut bridge, &mut views, 1);
    let saved = checksum(&bridge);
    play(&mut bridge, &mut views, 30);
    assert_eq!(*shown.borrow(), 0, "a save that nobody asked for is no news");
    assert_eq!(auto_tick(&mut views, &dir), Some(261));
    let info = SaveStore::at(&dir, "counter", 1).unwrap().info("auto").unwrap();
    assert_eq!((info.label.as_str(), info.checksum), ("AUTOSAVE", saved));
    // Frames without a tick (a pause) do not count.
    for _ in 0..300 {
        let update = bridge.poll_view();
        views.dispatch(&mut bridge, &update, &[]);
    }
    assert_eq!(auto_tick(&mut views, &dir), Some(261));
    play(&mut bridge, &mut views, 30);
    assert_eq!(auto_tick(&mut views, &dir), Some(321));
    // It loads like any save.
    let mut loaded = load_into_new_bridge(&mut views, "auto");
    assert_eq!(loaded.poll_view().snapshot.expect("a first snapshot").tick(), 321);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn the_end_of_the_run_saves_once_more_but_not_a_new_game_over_an_older_one() {
    let dir = temp_dir("auto_end");
    let on = Rc::new(Cell::new(true));
    // The slot is empty: also a short game is kept.
    let (mut bridge, mut views) = (new_run(), autosaving(&dir, &on));
    play(&mut bridge, &mut views, 20);
    views.finish_autosave().unwrap();
    assert_eq!(auto_tick(&mut views, &dir), Some(20));

    // The next run starts a new game and ends before its first autosave: the older game stays.
    let (mut bridge, mut views) = (new_run(), autosaving(&dir, &on));
    play(&mut bridge, &mut views, 40);
    views.finish_autosave().unwrap();
    assert_eq!(auto_tick(&mut views, &dir), Some(20));
    // After the first autosave the slot holds this game, so its end counts.
    play(&mut bridge, &mut views, 50);
    views.finish_autosave().unwrap();
    assert_eq!(auto_tick(&mut views, &dir), Some(90));
    // On the title or a result screen there is nothing to keep, and the game after it is a new one.
    on.set(false);
    play(&mut bridge, &mut views, 100);
    views.finish_autosave().unwrap();
    on.set(true);
    play(&mut bridge, &mut views, 10);
    views.finish_autosave().unwrap();
    assert_eq!(auto_tick(&mut views, &dir), Some(90));

    // A run that goes on from the autosave plays the game of the slot, one from another slot does not.
    views.save_game("other", "").unwrap();
    for (slot, end) in [("other", 90), ("auto", 95)] {
        let mut views = autosaving(&dir, &on);
        let mut bridge = load_into_new_bridge(&mut views, slot);
        views.session_replaced();
        play(&mut bridge, &mut views, 5);
        views.finish_autosave().unwrap();
        assert_eq!(auto_tick(&mut views, &dir), Some(end), "from {slot}");
    }
    let _ = fs::remove_dir_all(dir);
}

/// The ticks of the saves in "auto", "auto-2", "auto-3" and "auto-4" when no write is on its way.
fn kept_ticks(views: &mut Views<Counter>, dir: &Path) -> [Option<u64>; 4] {
    let _ = views.load_game("no-such-slot");
    let store = SaveStore::at(dir, "counter", 1).unwrap();
    ["auto", "auto-2", "auto-3", "auto-4"].map(|slot| store.info(slot).ok().map(|info| info.tick))
}

/// Plays, and waits for every autosave: a slow disk would skip one.
fn play_settled(bridge: &mut Bridged, views: &mut Views<Counter>, ticks: u32) {
    for _ in 0..ticks {
        play(bridge, views, 1);
        let _ = views.load_game("no-such-slot");
    }
}

#[test]
fn the_last_autosaves_are_kept_and_the_game_goes_on_from_an_older_one() {
    let dir = temp_dir("auto_keep");
    let views_keeping = || {
        let mut views = views_in(&dir, "counter", 1);
        views.autosave_keeping("auto", Duration::from_secs(1), 3, || Some(String::new()));
        views
    };
    let (mut bridge, mut views) = (new_run(), views_keeping());
    play_settled(&mut bridge, &mut views, 250);
    assert_eq!(kept_ticks(&mut views, &dir), [Some(241), Some(181), Some(121), None]);
    views.finish_autosave().unwrap();
    assert_eq!(kept_ticks(&mut views, &dir), [Some(250), Some(241), Some(181), None]);

    // A new game that ends before its first autosave moves nothing.
    let (mut bridge, mut views) = (new_run(), views_keeping());
    play_settled(&mut bridge, &mut views, 40);
    views.finish_autosave().unwrap();
    assert_eq!(kept_ticks(&mut views, &dir), [Some(250), Some(241), Some(181), None]);

    // A run that goes on from an older autosave is kept too, and the newest one stays.
    let mut views = views_keeping();
    let mut bridge = load_into_new_bridge(&mut views, "auto-3");
    views.session_replaced();
    play_settled(&mut bridge, &mut views, 5);
    views.finish_autosave().unwrap();
    assert_eq!(kept_ticks(&mut views, &dir), [Some(186), Some(250), Some(241), None]);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn the_list_does_not_erase_a_save_that_an_autosave_moved_under_the_chosen_name() {
    struct Serve(Screens);
    impl SceneView<Counter> for Serve {
        fn on_update(&mut self, ctx: &mut ViewContext<'_, Counter>) {
            self.0.serve_saves(ctx, "");
        }
    }
    let dir = temp_dir("auto_list");
    let screens = Screens::playing(Labels::default()).with_saves(&[], SaveWords::default());
    let (mut bridge, mut views) = (new_run(), views_in(&dir, "counter", 1));
    views.autosave_keeping("auto", Duration::from_secs(1), 2, || Some(String::new()));
    views.scene_view(Serve(screens.clone()));
    play_settled(&mut bridge, &mut views, 121);
    assert_eq!(kept_ticks(&mut views, &dir), [Some(121), Some(61), None, None]);
    // This game has no `pause_when`: its clock goes on behind the list.
    screens.act(Action::Pause);
    assert!(screens.act(Action::Load));
    play(&mut bridge, &mut views, 1);
    screens.act(Action::Down);
    // Tick 181 starts the next autosave. The player erases what the list still shows as the save of tick 61.
    play(&mut bridge, &mut views, 59);
    let erase = |bridge: &mut Bridged, views: &mut Views<Counter>| {
        assert!(screens.act(Action::Erase) && screens.act(Action::Erase));
        play(bridge, views, 1);
    };
    erase(&mut bridge, &mut views);
    assert_eq!(kept_ticks(&mut views, &dir), [Some(181), Some(121), None, None], "the save of tick 121 has that name now");
    // The list is new now, and the same keys mean what it shows.
    erase(&mut bridge, &mut views);
    assert_eq!(kept_ticks(&mut views, &dir), [Some(181), None, None, None]);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn an_autosave_that_fails_is_news_and_a_run_without_slots_has_none() {
    let dir = temp_dir("auto_fail");
    fs::write(&dir, b"a file where the folder should be").unwrap();
    let on = Rc::new(Cell::new(true));
    let (mut bridge, mut views) = (new_run(), autosaving(&dir, &on));
    let seen = Rc::new(RefCell::new(Seen::default()));
    struct Notices(Rc<RefCell<Seen>>);
    impl SceneView<Counter> for Notices {
        fn on_update(&mut self, ctx: &mut ViewContext<'_, Counter>) {
            self.0.borrow_mut().notices.extend(ctx.save_notice().cloned());
        }
    }
    views.scene_view(Notices(seen.clone()));
    play(&mut bridge, &mut views, 61);
    for _ in 0..500 {
        if !seen.borrow().notices.is_empty() {
            break;
        }
        std::thread::sleep(Duration::from_millis(10));
        play(&mut bridge, &mut views, 1);
    }
    assert!(matches!(seen.borrow().notices.first(), Some(SaveNotice::Failed(_))), "the player is told");
    fs::remove_file(&dir).unwrap();

    let mut views = Views::<Counter>::new();
    views.autosave("auto", Duration::from_secs(1), || Some(String::new()));
    play(&mut new_run(), &mut views, 200);
    assert_eq!(views.finish_autosave(), Ok(()));
}

#[test]
fn views_see_a_replaced_session_as_a_resync_and_forget_the_old_events() {
    struct Count {
        resyncs: Rc<RefCell<u32>>,
        loads: Rc<RefCell<u32>>,
        events: Rc<RefCell<Vec<EventState>>>,
    }
    impl SceneView<Counter> for Count {
        fn on_resync(&mut self, _ctx: &mut ViewContext<'_, Counter>) {
            *self.resyncs.borrow_mut() += 1;
        }
        fn on_load(&mut self, _ctx: &mut ViewContext<'_, Counter>) {
            *self.loads.borrow_mut() += 1;
        }
        fn on_event(&mut self, _ctx: &mut ViewContext<'_, Counter>, _event: &Mark, state: EventState) {
            self.events.borrow_mut().push(state);
        }
    }
    let dir = temp_dir("replaced");
    let (resyncs, loads, events) = (Rc::new(RefCell::new(0)), Rc::new(RefCell::new(0)), Rc::new(RefCell::new(Vec::new())));
    let (mut bridge, mut views) = (new_run(), views_in(&dir, "counter", 1));
    views.scene_view(Count { resyncs: resyncs.clone(), loads: loads.clone(), events: events.clone() });
    play(&mut bridge, &mut views, 30);
    views.save_game("s", "").unwrap();
    play(&mut bridge, &mut views, 30);
    assert_eq!((*resyncs.borrow(), *loads.borrow(), events.borrow().len()), (0, 0, 2), "two marks so far (ticks 25 and 50)");

    let mut bridge = load_into_new_bridge(&mut views, "s");
    views.session_replaced();
    play(&mut bridge, &mut views, 1);
    assert_eq!((*resyncs.borrow(), *loads.borrow()), (1, 1), "the scene views were told once, with the first frame of the new session");
    play(&mut bridge, &mut views, 30);
    assert_eq!((*resyncs.borrow(), *loads.borrow()), (1, 1));
    assert_eq!(events.borrow().len(), 3, "the mark at tick 50 comes again in the new timeline");
    let _ = fs::remove_dir_all(dir);
}

// ---- saves of an older version of the game ----

/// Version 3 of [`Counter`]. Version 2 made `Total` larger (`best`), version 3 gave every dot a `Mood`
/// and registers it first, so every component id moved.
struct CounterV3;

#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Debug, Pod, Zeroable)]
struct TotalV2 {
    value: u64,
    noise: u64,
    best: u64,
}

#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Debug, Pod, Zeroable)]
struct Mood {
    odd: u64,
}

impl Game for CounterV3 {
    type Input = Step;
    type Command = ();
    type Event = Mark;
    type Config = ();

    fn register(builder: &mut ComponentRegistryBuilder) {
        builder.register_component::<Mood>("Mood");
        builder.register_component::<Dot>("Dot");
        builder.register_singleton::<TotalV2>("Total");
    }

    fn setup(_frame: &mut Frame, _config: &()) {}

    fn systems() -> Vec<Box<dyn System<Self>>> {
        vec![Box::new(TallyV3)]
    }
}

struct TallyV3;

impl System<CounterV3> for TallyV3 {
    fn name(&self) -> &'static str {
        "TallyV3"
    }

    fn run(&mut self, ctx: &mut SimContext<CounterV3>) {
        let add = ctx.inputs.input(PlayerSlot(0)).add;
        let noise = ctx.rng().next_u32();
        let total = ctx.frame.singleton_mut::<TotalV2>();
        total.value += u64::from(add);
        total.noise = total.noise.wrapping_add(u64::from(noise));
        total.best = total.best.max(total.value);
        if ctx.tick % 7 == 0 {
            let dot = ctx.frame.spawn();
            ctx.frame.add(dot, Dot { born: ctx.tick });
            ctx.frame.add(dot, Mood { odd: ctx.tick % 2 });
        }
    }
}

fn register_v2(builder: &mut ComponentRegistryBuilder) {
    builder.register_component::<Dot>("Dot");
    builder.register_singleton::<TotalV2>("Total");
}

fn v1_to_v2(old: &Frame, new: &mut Frame) -> Result<(), String> {
    let Total { value, noise } = *old.singleton::<Total>();
    new.set_singleton(TotalV2 { value, noise, best: value });
    Ok(())
}

fn v2_to_v3(old: &Frame, new: &mut Frame) -> Result<(), String> {
    let (entities, dots) = old.dense::<Dot>();
    for (&entity, dot) in entities.iter().zip(dots) {
        new.add(entity, Mood { odd: dot.born % 2 });
    }
    Ok(())
}

fn step_1() -> SaveMigration {
    SaveMigration::new(1, Counter::register, v1_to_v2)
}

fn step_2() -> SaveMigration {
    SaveMigration::new(2, register_v2, v2_to_v3)
}

fn run_v3(session: PlaySession<CounterV3>, ticks: u32) -> InProc<CounterV3, PlayHost<CounterV3>> {
    let mut bridge = InProc::new(PlayHost::new(session, PlayerSlot(0)), BridgeConfig::default());
    for _ in 0..ticks {
        bridge.set_input(PlayerSlot(0), Step { add: 1, _pad: 0 }).unwrap();
        bridge.step(1);
    }
    bridge
}

/// Saves a run of version 1 at tick 120 into the slot "old".
fn save_v1(dir: &Path) {
    let (mut bridge, mut views) = (new_run(), views_in(dir, "counter", 1));
    play(&mut bridge, &mut views, 120);
    views.save_game("old", "from version 1").unwrap();
}

#[test]
fn a_save_two_versions_old_is_converted_and_then_plays_like_a_run_of_the_new_version() {
    let dir = temp_dir("migrate");
    save_v1(&dir);
    let file = fs::read(dir.join("slot-old.orrsave")).unwrap();
    // The order of the steps does not matter.
    let store = SaveStore::at(&dir, "counter", 3).unwrap().with_migrations(vec![step_2(), step_1()]).unwrap();
    let listed = store.list().unwrap().remove(0).info.expect("an old save that loads is not listed as unusable");
    assert_eq!((listed.game_version, listed.tick, listed.label.as_str()), (1, 120, "from version 1"));

    let mut views = Views::<CounterV3>::new();
    views.enable_saves(store.clone(), 1, RATE);
    let info = views.load_game("old").expect("the old save loads");
    let loaded = views.take_load().expect("an accepted load");
    assert_eq!((info.game_version, info.checksum), (1, loaded.frame().checksum()));
    assert!(loaded.lost().is_empty(), "both steps fill in what changed");
    let frame = loaded.frame();
    assert_eq!((frame.tick(), frame.singleton::<TotalV2>().value, frame.singleton::<TotalV2>().best), (120, 120, 120));
    assert_eq!(frame.count::<Mood>(), frame.count::<Dot>());
    assert_eq!(fs::read(dir.join("slot-old.orrsave")).unwrap(), file, "loading does not touch the file");

    // The converted state is the one that version 3 reaches by itself, random numbers and entities included.
    let straight = run_v3(PlaySession::new(PlayConfig::new(1, SEED, RATE), ()), 180);
    let converted = run_v3(loaded.into_session::<CounterV3>(SEED).unwrap(), 60);
    let (straight, converted) = (straight.snapshot().unwrap(), converted.snapshot().unwrap());
    assert_eq!((converted.tick(), converted.predicted().checksum()), (180, straight.predicted().checksum()));

    // Saved again, it is a save of version 3: it needs no step any more.
    let loaded = store.load::<CounterV3>("old", 1, RATE).unwrap();
    store.write("new", "", loaded.frame(), 1, RATE).unwrap();
    let again = SaveStore::at(&dir, "counter", 3).unwrap().load::<CounterV3>("new", 1, RATE).unwrap();
    assert_eq!((again.info.game_version, again.info.checksum), (3, loaded.info.checksum));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn an_old_save_without_a_full_path_a_wrong_layout_or_a_refusing_step_does_not_load() {
    let dir = temp_dir("migrate_refused");
    save_v1(&dir);
    let store = |version, steps| SaveStore::at(&dir, "counter", version).unwrap().with_migrations(steps).unwrap();
    let load = |store: SaveStore| store.load::<CounterV3>("old", 1, RATE).err().expect("refused");

    // Only version 2 can be converted; a newer save never is.
    let too_old = store(3, vec![step_2()]);
    assert_eq!(load(too_old.clone()), SaveError::GameVersion { found: 1, expected: 3 });
    assert!(too_old.list().unwrap()[0].info.is_err(), "the list says the same as the load");
    let frame = store(3, vec![step_1(), step_2()]).load::<CounterV3>("old", 1, RATE).unwrap();
    store(4, vec![]).write("future", "", frame.frame(), 1, RATE).unwrap();
    assert_eq!(store(3, vec![step_1(), step_2()]).info("future").unwrap_err(), SaveError::GameVersion { found: 4, expected: 3 });

    // `register` is not what version 1 registered.
    let error = load(store(3, vec![SaveMigration::new(1, register_v2, v1_to_v2), step_2()]));
    assert!(matches!(&error, SaveError::Corrupt(why) if why.contains("game version 1")), "{error}");

    let refuse = SaveMigration::new(1, Counter::register, |_, _| Err("the old world is gone".to_string()));
    assert_eq!(load(store(3, vec![refuse, step_2()])), SaveError::Migration { from: 1, why: "the old world is gone".to_string() });
    // The player count of the file still has to fit.
    assert!(matches!(store(3, vec![step_1(), step_2()]).load::<CounterV3>("old", 2, RATE), Err(SaveError::Mismatch(_))));
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn a_step_that_forgets_a_changed_value_still_loads_and_names_it() {
    let dir = temp_dir("migrate_forgets");
    save_v1(&dir);
    let forgets = SaveMigration::new(1, Counter::register, |_, _| Ok(()));
    let store = SaveStore::at(&dir, "counter", 3).unwrap().with_migrations(vec![forgets, step_2()]).unwrap();
    let loaded = store.load::<CounterV3>("old", 1, RATE).unwrap();
    assert_eq!(loaded.frame().singleton::<TotalV2>().value, 0);
    assert_eq!(loaded.lost(), ["singleton \"Total\" (version 1 to 2)"]);
    let _ = fs::remove_dir_all(dir);
}

#[test]
fn migration_steps_with_a_gap_a_double_or_a_step_too_many_are_an_error_at_the_start() {
    let with = |version, steps| SaveStore::at("unused", "counter", version).unwrap().with_migrations(steps);
    assert!(with(3, vec![]).is_ok() && with(3, vec![step_2()]).is_ok() && with(3, vec![step_1(), step_2()]).is_ok());
    for (version, steps) in [(3, vec![step_1()]), (4, vec![step_1(), step_2()]), (3, vec![step_2(), step_2()]), (2, vec![step_1(), step_2()]), (0, vec![step_1()])] {
        assert!(matches!(with(version, steps), Err(SaveError::Unavailable(_))));
    }
}
