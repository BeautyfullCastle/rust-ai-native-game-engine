//! Entity views, scene views and the window-free code that calls them.
//!
//! [`Views::dispatch`] is the whole stage after `poll_view` in the frame order of
//! `docs/view-framework.md` 4.2: events (`on_event`, `on_session`), then the entity
//! diff (`on_create`, `on_destroy`), then `on_update`. It has no window and no
//! renderer, so the window loop only calls it and tests can drive it with any bridge.

use std::collections::{BTreeMap, BTreeSet};
use std::marker::PhantomData;
use std::path::PathBuf;
use std::time::Duration;

use orr_bridge::{
    Bridge, BridgeError, BridgeEvent, EventKey, EventStatus, FrameView, Lifecycle, PlayerSlot, RawPlayerSignal, Snapshot, ViewUpdate,
};
use orr_ecs::{Component, Entity};
use orr_sim::Game;
use orr_audio::{Bus, Clip};
use orr_view::{RenderItem, RenderItem3, Transform2, Transform3};

use crate::audio::{Audio, SoundHandle, SoundOut};
use crate::audio_settings::AudioFile;
use crate::effects::{Burst, Effect, Effects, Popup};
use crate::flash::Flash;
use crate::shake::Shake;
use crate::sound_at::{Ears, SoundAt};
use crate::font::FontHandle;
use crate::frame_limit::FrameLimit;
use crate::music::Music;
use crate::overlay::Overlay;
use crate::player_file::Place;
use crate::quality::Quality;
use crate::save::{LoadedSave, SaveDesk, SaveEntry, SaveError, SaveInfo, SaveNotice, SaveStore, NOTICE_TIME};

/// What happened to an event, as the scene view sees it. Same meaning as
/// `orr_session::EventStatus`, without the payload (the payload is a separate argument).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum EventState {
    /// The event came from a predicted tick. A rollback can still remove it.
    /// Start sounds and particles here, and stop them on `Canceled`.
    Predicted,
    /// The tick of the event is verified. Announced once per event. Use it for
    /// achievements, statistics and anything else that must not be undone.
    Verified,
    /// A rollback removed (or changed) an event that was `Predicted` before. The
    /// payload is the one that came with the `Predicted` call.
    Canceled,
}

/// What a view can read and do during one call. Valid for this call only.
pub struct ViewContext<'a, G: Game> {
    snapshot: &'a Snapshot,
    local: Vec<PlayerSlot>,
    bridge: &'a mut dyn Bridge<G>,
    overlay: &'a mut Overlay,
    audio: &'a mut Audio,
    effects: &'a mut Effects,
    saves: &'a mut SaveDesk,
    quality: QualityState,
    picture: &'a mut PictureDesk,
    restart: &'a mut Wish,
    menu: &'a mut Wish,
    connection_lost: bool,
}

/// The window and the pictures, as they are or as a view wants them. `None`: there is no such thing (no window, or
/// a 2D game), or nobody asked for a change.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct Picture {
    /// The window fills the whole screen.
    pub(crate) fullscreen: Option<bool>,
    pub(crate) quality: Option<Quality>,
    /// The pictures wait for the display. `None` also where the system cannot do without.
    pub(crate) vsync: Option<bool>,
    /// `None` without a window; no limit is a [`FrameLimit`] too.
    pub(crate) limit: Option<FrameLimit>,
}

impl Picture {
    /// These settings, and those of `under` where there is none.
    pub(crate) fn over(self, under: Self) -> Self {
        Self {
            fullscreen: self.fullscreen.or(under.fullscreen),
            quality: self.quality.or(under.quality),
            vsync: self.vsync.or(under.vsync),
            limit: self.limit.or(under.limit),
        }
    }
}

#[derive(Default)]
struct PictureDesk {
    now: Picture,
    /// What the views asked for since [`Views::take_picture`].
    asked: Picture,
}

/// Whether the run can do something (start over, go to the start menu), and whether a view asked for it.
#[derive(Clone, Copy, Default)]
struct Wish {
    allowed: bool,
    asked: bool,
}

/// What the views can say about the quality of the pictures.
#[derive(Clone, Copy, Default)]
struct QualityState {
    /// `None` until the first frame.
    level: Option<Quality>,
    /// How long the views still tell the player about the last change.
    told_for: Duration,
}

impl QualityState {
    /// The level of a frame that is `time` long.
    fn frame(&mut self, level: Quality, time: Duration) {
        self.told_for = match self.level.replace(level) {
            Some(before) if before != level => NOTICE_TIME,
            _ => self.told_for.saturating_sub(time),
        };
    }

    fn notice(&self) -> Option<Quality> {
        self.level.filter(|_| !self.told_for.is_zero())
    }
}

impl<'a, G: Game> ViewContext<'a, G> {
    /// The newest predicted frame. Use it for drawing and for instant reactions.
    pub fn predicted(&self) -> FrameView<'a> {
        self.snapshot.predicted()
    }

    /// The newest verified frame, if the bridge has one. Use it for things that must not jump back.
    pub fn verified(&self) -> Option<FrameView<'a>> {
        self.snapshot.verified()
    }

    /// The tick of [`ViewContext::predicted`].
    pub fn tick(&self) -> u64 {
        self.snapshot.tick()
    }

    /// The tick of [`ViewContext::verified`].
    pub fn verified_tick(&self) -> u64 {
        self.snapshot.verified_tick()
    }

    /// The players this client controls: every local slot of the bridge
    /// (offline: slots `0..n` of [`crate::App::local_players`], default one).
    pub fn local_players(&self) -> &[PlayerSlot] {
        &self.local
    }

    /// Whether `slot` is controlled by this client.
    pub fn is_local(&self, slot: PlayerSlot) -> bool {
        self.local.contains(&slot)
    }

    /// The overlay of this frame: text on the screen and lines and rectangles in the world, drawn
    /// after the default renderer, on top of the picture. It is empty at the start of every frame,
    /// so call it in every frame in which the things should be visible (for example in a scene
    /// view's `on_update`). The text uses the font of the run, or the ASCII bitmap font when there is
    /// none (see [`crate::Overlay`]).
    pub fn draw(&mut self) -> &mut Overlay {
        self.overlay
    }

    /// The size of the window in pixels (the size of the picture with `--screenshot`), to place
    /// text relative to its edges. `[0, 0]` for a window-free `Views` until
    /// [`Views::set_screen_size`] is called.
    pub fn screen_size(&self) -> [f32; 2] {
        self.overlay.screen_size()
    }

    /// How much larger than in a small window the text of the game should be (see [`Overlay::ui_scale`]).
    pub fn ui_scale(&self) -> f32 {
        self.overlay.ui_scale()
    }

    /// The quality of the pictures now (see [`crate::App::quality`]). It means nothing in a 2D game.
    pub fn quality(&self) -> Quality {
        self.picture.asked.quality.or(self.quality.level).unwrap_or_default()
    }

    /// Draws the next pictures of a 3D game in this quality, as if the player chose it with
    /// [`crate::App::quality_key`]: [`crate::App::remember_window`] keeps it. For a settings screen of your own;
    /// [`Screens::with_graphics`](crate::Screens::with_graphics) is a finished one. Does nothing in a 2D game.
    pub fn set_quality(&mut self, quality: Quality) {
        self.ask_picture(Picture { quality: Some(quality), ..Picture::default() });
    }

    /// Whether the window fills the whole screen. `None` for a window-free `Views`.
    pub fn fullscreen(&self) -> Option<bool> {
        self.picture.asked.over(self.picture.now).fullscreen
    }

    /// Goes to the whole screen or back to the window, as if the player pressed [`crate::App::fullscreen_key`]:
    /// [`crate::App::remember_window`] keeps it. Does nothing without a window and in a `--screenshot` run.
    pub fn set_fullscreen(&mut self, on: bool) {
        self.ask_picture(Picture { fullscreen: Some(on), ..Picture::default() });
    }

    /// Whether the pictures wait for the display (vertical sync). `None` for a window-free `Views` and where the
    /// system cannot do without waiting.
    pub fn vsync(&self) -> Option<bool> {
        self.picture.asked.over(self.picture.now).vsync
    }

    /// Waits for the display with the next pictures, or not: [`crate::App::remember_window`] keeps it. Without
    /// waiting the picture answers sooner, but it can tear and the graphics card works all the time. The simulation
    /// keeps its speed. Does nothing where [`ViewContext::vsync`] is `None`.
    pub fn set_vsync(&mut self, on: bool) {
        self.ask_picture(Picture { vsync: Some(on), ..Picture::default() });
    }

    /// The most pictures in a second. `None`: no limit, or a window-free `Views`.
    pub fn fps_limit(&self) -> Option<u32> {
        self.picture.asked.over(self.picture.now).limit.and_then(FrameLimit::fps)
    }

    /// Draws at most `fps` pictures in a second from now on, or as many as it can with `None`:
    /// [`crate::App::remember_window`] keeps it. The graphics card rests between them, which matters most without
    /// vertical sync ([`ViewContext::set_vsync`]). A number outside 30 to 1000 counts as the nearest one inside. The
    /// simulation keeps its speed. Does nothing without a window.
    pub fn set_fps_limit(&mut self, fps: Option<u32>) {
        self.ask_picture(Picture { limit: Some(FrameLimit::new(fps)), ..Picture::default() });
    }

    /// The window and the pictures at the start of the frame.
    pub(crate) fn picture(&self) -> Picture {
        self.picture.now
    }

    /// Asks for the settings in `picture` that this run has.
    pub(crate) fn ask_picture(&mut self, picture: Picture) {
        let desk = &mut *self.picture;
        let now = desk.now;
        desk.asked = Picture {
            fullscreen: now.fullscreen.and(picture.fullscreen),
            quality: now.quality.and(picture.quality),
            vsync: now.vsync.and(picture.vsync),
            limit: now.limit.and(picture.limit),
        }
        .over(desk.asked);
    }

    /// The quality that the player chose with [`crate::App::quality_key`] or on the graphics screen, for [`NOTICE_TIME`](crate::NOTICE_TIME)
    /// after the change: draw it, because a lower quality is hard to see. `None` at other times.
    pub fn quality_notice(&self) -> Option<Quality> {
        self.quality.notice()
    }

    /// Plays and stops sounds (see [`crate::Audio`]). Without an audio device the calls do nothing.
    pub fn audio(&mut self) -> &mut Audio {
        self.audio
    }

    /// Shows a [`Burst`]: dots that fly apart and vanish. Call it once for each burst, not in every frame. For the
    /// events of the game use [`crate::App::on_event_burst`], which also takes back what a rollback undoes. In
    /// [`SceneView::on_event`] call it for one state of the event only, because an event can come more than once.
    pub fn burst(&mut self, burst: Burst) {
        self.effects.start(None, burst, 0.0);
    }

    /// Shows a [`Popup`]: a text that rises and fades. Call it once for each text, as with [`ViewContext::burst`]. For
    /// the events of the game use [`crate::App::on_event_popup`].
    pub fn popup(&mut self, popup: Popup) {
        self.effects.start(None, popup, 0.0);
    }

    /// Shakes the picture (see [`Shake`]). Call it once for each shake, as with [`ViewContext::burst`]. For the events of
    /// the game use [`crate::App::on_event_shake`].
    pub fn shake(&mut self, shake: Shake) {
        self.effects.start(None, shake, 0.0);
    }

    /// Lays a color over the world that fades (see [`Flash`]). Call it once for each flash, as with
    /// [`ViewContext::burst`]. For the events of the game use [`crate::App::on_event_flash`].
    pub fn flash(&mut self, flash: Flash) {
        self.effects.start(None, flash, 0.0);
    }

    /// Sends a one-off command to the simulation (same as [`Bridge::send_command`]).
    pub fn send_command(&mut self, command: G::Command) -> Result<(), BridgeError> {
        self.bridge.send_command(command)
    }

    /// Whether the window lost its server: the host closed the game, the network failed, or the server removed this
    /// player. It stays `true`, because a window does not connect again by itself: the game stands still, so tell the
    /// player. Always `false` offline. It is about this window only; that another player dropped out is a player
    /// signal ([`SceneView::on_player`]). The moment itself is `Lifecycle::Disconnected` in [`SceneView::on_session`].
    pub fn connection_lost(&self) -> bool {
        self.connection_lost
    }

    /// Whether [`ViewContext::restart_game`] works: only offline. A `--host`, `--connect` or `--erp` run cannot start
    /// over from a view, and neither can a window-free `Views`.
    pub fn can_restart(&self) -> bool {
        self.restart.allowed
    }

    /// Starts the game over from its first frame (the scene file as it was read at the start, or `Game::setup`), when
    /// the current frame ends. The new round has the same random numbers as the first one. The scene views get
    /// `on_resync` and `on_load`, as after a load; a load that is asked for in the same frame wins. Returns `false` and
    /// does nothing when [`ViewContext::can_restart`] is `false`.
    ///
    /// With game screens: `if screens.take_restart() { ctx.restart_game(); }`. A networked game, or one that deals new
    /// random numbers in every round, resets its frame with a `Command` instead (see [`crate::Screens`]).
    pub fn restart_game(&mut self) -> bool {
        self.restart.asked |= self.restart.allowed;
        self.restart.allowed
    }

    /// Whether [`ViewContext::open_start_menu`] works: the game was chosen in the menu of [`crate::App::start_menu`], and
    /// Escape goes back to it. `false` in a run that the command line started, where Escape closes the window.
    pub fn has_start_menu(&self) -> bool {
        self.menu.allowed
    }

    /// Ends the game when the current frame ends and shows the menu of [`crate::App::start_menu`], as Escape does. A
    /// networked window leaves its game, and a game that this window hosts is over for the other players too. An offline
    /// game writes its autosave ([`crate::App::autosave`]). The entity views get `on_destroy`. The scene views stay: with the first frame of the next game they get `on_resync` and `on_load`, and no second
    /// `on_start`. Returns `false` and does nothing when [`ViewContext::has_start_menu`] is `false`.
    pub fn open_start_menu(&mut self) -> bool {
        self.menu.asked |= self.menu.allowed;
        self.menu.allowed
    }

    /// Saves the newest verified frame into the slot `slot` (1 to 32 letters, digits, `-`, `_`), with
    /// a short `label` for a slot list. An older save of the slot is replaced as a whole or not at all.
    /// Needs [`crate::App::saves`] and an offline run. The result also becomes [`ViewContext::save_notice`].
    pub fn save_game(&mut self, slot: &str, label: &str) -> Result<SaveInfo, SaveError> {
        self.saves.save(self.snapshot.verified(), slot, label)
    }

    /// Asks to continue from the save in `slot`. The file is read and checked completely first: when
    /// it is damaged, of another game or version, or does not fit this run, this returns the error and
    /// the run goes on untouched. Otherwise the run starts a new offline session from the saved frame
    /// when the current frame ends: the scene views get `on_resync` and the events of the old session
    /// are forgotten.
    pub fn load_game(&mut self, slot: &str) -> Result<SaveInfo, SaveError> {
        self.saves.load::<G>(slot)
    }

    /// The slots of the save folder in name order.
    pub fn list_saves(&self) -> Result<Vec<SaveEntry>, SaveError> {
        self.saves.list()
    }

    pub fn delete_save(&mut self, slot: &str) -> Result<(), SaveError> {
        self.saves.delete(slot)
    }

    /// See [`SaveDesk::moved`].
    pub(crate) fn saves_moved(&self) -> u64 {
        self.saves.moved()
    }

    /// See [`SaveDesk::settle`].
    pub(crate) fn settle_saves(&mut self) -> u64 {
        self.saves.settle()
    }

    /// Whether this run can save: [`crate::App::saves`] was called and the run is offline.
    pub fn saves_enabled(&self) -> bool {
        self.saves.enabled()
    }

    /// What the last save, load or checkpoint did, for 2.5 seconds. Show it in the words of your game.
    pub fn save_notice(&self) -> Option<&SaveNotice> {
        self.saves.notice()
    }
}

/// The screen object of one simulation entity.
///
/// One instance exists for every entity that has the component given to
/// [`crate::App::entity_view`] in the newest predicted frame. Every method does nothing by default.
pub trait EntityView<G: Game> {
    /// The entity appeared in the predicted frame.
    fn on_create(&mut self, ctx: &mut ViewContext<'_, G>, entity: Entity) {
        let _ = (ctx, entity);
    }

    /// Once per frame while the entity exists. `pose` is the position that `ViewWorld`
    /// shows (interpolated and smoothed after a rollback, by the interpolation mode
    /// the extractor chose). It is `None` when the extractor does not list this
    /// entity, because then the view world has no pose for it.
    fn on_update(&mut self, ctx: &mut ViewContext<'_, G>, entity: Entity, pose: Option<Transform2>) {
        let _ = (ctx, entity, pose);
    }

    /// The same as [`EntityView::on_update`] for a run with a 3D view ([`crate::App::view3d`]):
    /// the app calls this method there, and `on_update` in a 2D run. `pose` is the position and
    /// rotation that `ViewWorld3` shows.
    fn on_update3(&mut self, ctx: &mut ViewContext<'_, G>, entity: Entity, pose: Option<Transform3>) {
        let _ = (ctx, entity, pose);
    }

    /// The entity is gone from the predicted frame: it was despawned, or a rollback
    /// removed an entity that only the prediction had. The frame in `ctx` no longer has it.
    fn on_destroy(&mut self, ctx: &mut ViewContext<'_, G>, entity: Entity) {
        let _ = (ctx, entity);
    }
}

/// A screen object that exists once for the whole scene (score board, sound
/// effects, camera shake). Several can be registered. They are called in registration order.
pub trait SceneView<G: Game> {
    /// Once, before the first event and the first update, after the first snapshot arrived.
    fn on_start(&mut self, ctx: &mut ViewContext<'_, G>) {
        let _ = ctx;
    }

    /// Once per frame, after every entity view was updated.
    fn on_update(&mut self, ctx: &mut ViewContext<'_, G>) {
        let _ = ctx;
    }

    /// A game event. One event can arrive several times: `Predicted`, then `Verified` or `Canceled`.
    fn on_event(&mut self, ctx: &mut ViewContext<'_, G>, event: &G::Event, state: EventState) {
        let _ = (ctx, event, state);
    }

    /// A player signal: a player entered, dropped, came back or left. It arrives like an event:
    /// `Predicted`, then `Verified` or `Canceled`, and a signal of a tick comes before the events
    /// of that tick. Create the avatar view or a name tag on `Predicted` (and remove it on
    /// `Canceled`). Do what cannot be undone, such as a "player joined" message log entry, on `Verified`.
    ///
    /// `signal.typed::<P>()` gives the start data as the game's `Players::Player`. Without a
    /// server, the app announces every local player with `Added` at the first tick, and that
    /// signal is `Verified` at once.
    fn on_player(&mut self, ctx: &mut ViewContext<'_, G>, signal: &RawPlayerSignal, state: EventState) {
        let _ = (ctx, signal, state);
    }

    /// A session note: rollback, stall, disconnect, seek and so on.
    fn on_session(&mut self, ctx: &mut ViewContext<'_, G>, note: Lifecycle) {
        let _ = (ctx, note);
    }

    /// The bridge dropped events it could not deliver (its queue overflowed), so the view lost
    /// track. All earlier `Predicted` events are forgotten: no `Verified` or `Canceled` will come
    /// for them. Stop the speculative effects you started on `Predicted` and rebuild what you
    /// show from `ctx.predicted()` and `ctx.verified()`. Called once per resync, before the
    /// events and session notes of that frame (those notes still follow in `on_session`).
    fn on_resync(&mut self, ctx: &mut ViewContext<'_, G>) {
        let _ = ctx;
    }

    /// A load of a save, [`ViewContext::restart_game`], or another game from the start menu replaced the session, or the
    /// player of a `--replay` jumped to another tick of it. Called once with the first frame of the new session (or the frame of that tick),
    /// right after `on_resync` (which is also called then). A plain resync does not call it. Use it
    /// to put the screens of the game in line with the loaded state, for example to leave the title, and
    /// to drop what the entity views remember of the way here (a trail): an entity that is in both
    /// sessions keeps its view, without `on_destroy` and `on_create`.
    fn on_load(&mut self, ctx: &mut ViewContext<'_, G>) {
        let _ = ctx;
    }
}

/// Makes one [`EntityView`] for each new entity. Any `FnMut() -> V` is a factory,
/// so `PaddleView::default` and `|| PaddleView::new(..)` both work.
pub trait EntityFactory<G: Game> {
    type View: EntityView<G> + 'static;

    fn make(&mut self) -> Self::View;
}

impl<G: Game, V: EntityView<G> + 'static, F: FnMut() -> V> EntityFactory<G> for F {
    type View = V;

    fn make(&mut self) -> V {
        self()
    }
}

/// The poses the view world shows, by entity: flat (2D run) or in space (3D run).
enum PoseMap {
    D2(BTreeMap<Entity, Transform2>),
    D3(BTreeMap<Entity, Transform3>),
}

/// The items of the view world, as the caller of [`Views::dispatch`] or [`Views::dispatch3`] has them.
enum Poses<'a> {
    D2(&'a [RenderItem]),
    D3(&'a [RenderItem3]),
}

impl Poses<'_> {
    fn by_entity(&self) -> PoseMap {
        match self {
            Poses::D2(items) => PoseMap::D2(items.iter().filter(|item| item.entity != Entity::NONE).map(|item| (item.entity, item.transform)).collect()),
            Poses::D3(items) => PoseMap::D3(items.iter().filter(|item| item.entity != Entity::NONE).map(|item| (item.entity, item.transform)).collect()),
        }
    }
}

trait EntityLayer<G: Game> {
    /// Calls `on_destroy` for entities that left the predicted frame, then `on_create` for new ones.
    fn sync(&mut self, ctx: &mut ViewContext<'_, G>);
    fn update(&mut self, ctx: &mut ViewContext<'_, G>, poses: &PoseMap);
    /// Calls `on_destroy` for every entity.
    fn clear(&mut self, ctx: &mut ViewContext<'_, G>);
}

/// The live views of one component type, keyed by entity `(index, version)`.
struct Layer<G: Game, C, F: EntityFactory<G>> {
    factory: F,
    live: BTreeMap<Entity, F::View>,
    component: PhantomData<fn() -> C>,
}

impl<G: Game, C: Component, F: EntityFactory<G>> EntityLayer<G> for Layer<G, C, F> {
    fn sync(&mut self, ctx: &mut ViewContext<'_, G>) {
        let frame = ctx.predicted();
        let now: BTreeSet<Entity> = if frame.registers::<C>() { frame.dense::<C>().0.iter().copied().collect() } else { BTreeSet::new() };
        let gone: Vec<Entity> = self.live.keys().filter(|e| !now.contains(e)).copied().collect();
        for entity in gone {
            if let Some(mut view) = self.live.remove(&entity) {
                view.on_destroy(ctx, entity);
            }
        }
        for entity in now {
            if !self.live.contains_key(&entity) {
                let mut view = self.factory.make();
                view.on_create(ctx, entity);
                self.live.insert(entity, view);
            }
        }
    }

    fn update(&mut self, ctx: &mut ViewContext<'_, G>, poses: &PoseMap) {
        for (entity, view) in &mut self.live {
            match poses {
                PoseMap::D2(poses) => view.on_update(ctx, *entity, poses.get(entity).copied()),
                PoseMap::D3(poses) => view.on_update3(ctx, *entity, poses.get(entity).copied()),
            }
        }
    }

    fn clear(&mut self, ctx: &mut ViewContext<'_, G>) {
        for (entity, mut view) in std::mem::take(&mut self.live) {
            view.on_destroy(ctx, entity);
        }
    }
}

/// All entity views and scene views of one run, and the state they need to be called right.
///
/// [`crate::App`] owns one and calls [`Views::dispatch`] once per frame. It can also be
/// used without a window, with any [`Bridge`].
pub struct Views<G: Game> {
    layers: Vec<Box<dyn EntityLayer<G>>>,
    scenes: Vec<Box<dyn SceneView<G>>>,
    started: bool,
    snapshot: Option<Snapshot>,
    /// Events that came before the first snapshot. Delivered with it.
    waiting: Vec<BridgeEvent<G::Event>>,
    /// The payload of every `Predicted` event that is neither verified nor canceled yet,
    /// because `Canceled` itself carries no payload.
    announced: BTreeMap<EventKey, G::Event>,
    /// The same for player signals.
    announced_signals: BTreeMap<EventKey, RawPlayerSignal>,
    /// What the views drew in the last frame of view calls.
    overlay: Overlay,
    audio: Audio,
    /// Where the volumes of the player are kept (see [`Views::remember_audio`]).
    audio_file: Option<AudioFile>,
    saves: SaveDesk,
    quality: QualityState,
    picture: PictureDesk,
    restart: Wish,
    /// See [`ViewContext::open_start_menu`].
    menu: Wish,
    /// See [`ViewContext::connection_lost`].
    connection_lost: bool,
    /// How long a call of [`Views::dispatch`] stands for (see [`Views::set_frame_seconds`]).
    frame_time: Duration,
    /// The same for the picture of the game, which stands still in a pause (see [`Views::set_game_seconds`]).
    game_seconds: f32,
    /// `session_replaced` was called: the next frame of view calls starts with a resync.
    replaced: bool,
    sounds: EventSounds<G>,
    music: Music,
    effects: Effects,
    /// See [`Views::on_event_burst`], [`Views::on_event_popup`], [`Views::on_event_shake`] and [`Views::on_event_flash`].
    event_effects: Vec<EventEffect<G>>,
    checkpoints: Vec<Checkpoint<G>>,
    /// The label of the autosave now (see [`Views::autosave`]).
    autosave: Option<AutosaveLabel>,
}

type AutosaveLabel = Box<dyn Fn() -> Option<String>>;

type EventEffect<G> = Box<dyn Fn(&<G as Game>::Event) -> Option<Effect>>;

/// Starts the sound of an event, when it has one.
type EventSound<G> = Box<dyn Fn(&<G as Game>::Event, &mut Audio) -> Option<SoundHandle>>;

type EventName<G> = Box<dyn Fn(&<G as Game>::Event) -> Option<String>>;

/// The most events whose sound is remembered (so that a late `Verified` does not play it again). Keys of
/// unconfirmed sounds are kept past this count as long as other keys can go instead.
const SOUND_HISTORY: usize = 512;

#[derive(Clone, Copy, PartialEq, Eq)]
enum Heard {
    Predicted,
    Verified,
    Canceled,
}

/// The sounds that events start (see [`Views::on_event_sound`]).
struct EventSounds<G: Game> {
    starts: Vec<EventSound<G>>,
    /// What the sound of each event key did: starts once, stops when canceled.
    heard: BTreeMap<EventKey, Heard>,
    /// The sounds of predicted events that are not verified yet, to stop them when a rollback cancels them.
    live: BTreeMap<EventKey, Vec<SoundHandle>>,
    /// The sounds of verified events that may still play, to stop them when a new session replaces the old one.
    settled: Vec<SoundHandle>,
}

impl<G: Game> EventSounds<G> {
    fn new() -> Self {
        Self { starts: Vec::new(), heard: BTreeMap::new(), live: BTreeMap::new(), settled: Vec::new() }
    }

    /// Keeps the handles of confirmed sounds. Finished ones are dropped, and at most `SOUND_HISTORY` stay.
    fn settle(&mut self, audio: &mut Audio, handles: impl IntoIterator<Item = SoundHandle>) {
        self.settled.extend(handles);
        if self.settled.len() > SOUND_HISTORY {
            self.settled.retain(|handle| audio.is_playing(*handle));
            let extra = self.settled.len().saturating_sub(SOUND_HISTORY);
            for handle in self.settled.drain(..extra) {
                audio.stop(handle);
            }
        }
    }

    /// Records what happened to `key`. Past `SOUND_HISTORY` keys, the oldest key without an unconfirmed sound
    /// goes first, so a guess that is still waiting for its `Verified` or `Canceled` keeps its handle and its
    /// record. Only when every key holds an unconfirmed sound does the oldest go, and its sound stops.
    fn remember(&mut self, audio: &mut Audio, key: EventKey, state: Heard) {
        self.heard.insert(key, state);
        while self.heard.len() > SOUND_HISTORY {
            let silent = self.heard.keys().copied().find(|old| *old != key && !self.live.contains_key(old));
            let Some(evicted) = silent.or_else(|| self.heard.keys().copied().find(|old| *old != key)) else { break };
            self.heard.remove(&evicted);
            for handle in self.live.remove(&evicted).unwrap_or_default() {
                audio.stop(handle);
            }
        }
    }

    /// One event notice of the bridge. `Predicted` starts the sound, `Verified` keeps it (and starts it when
    /// there was no `Predicted`, as offline), `Canceled` stops it. A key never starts two sounds, except
    /// that a canceled event may be replaced by a new one with the same key.
    fn status(&mut self, audio: &mut Audio, key: EventKey, status: &EventStatus<G::Event>) {
        if self.starts.is_empty() {
            return;
        }
        let seen = self.heard.get(&key).copied();
        match status {
            EventStatus::Canceled => {
                if matches!(seen, Some(Heard::Verified | Heard::Canceled)) {
                    return;
                }
                for handle in self.live.remove(&key).unwrap_or_default() {
                    audio.stop(handle);
                }
                self.remember(audio, key, Heard::Canceled);
            }
            EventStatus::Predicted(payload) | EventStatus::Verified(payload) => {
                let verified = matches!(status, EventStatus::Verified(_));
                match (seen, verified) {
                    (Some(Heard::Predicted), true) => {
                        // The guess came true: its sound goes on, a second one does not start.
                        self.heard.insert(key, Heard::Verified);
                        let handles = self.live.remove(&key).unwrap_or_default();
                        self.settle(audio, handles);
                        return;
                    }
                    (Some(Heard::Predicted | Heard::Verified), _) | (Some(Heard::Canceled), true) => return,
                    _ => {}
                }
                self.remember(audio, key, if verified { Heard::Verified } else { Heard::Predicted });
                let handles: Vec<SoundHandle> = self.starts.iter().filter_map(|start| start(payload, audio)).collect();
                if verified {
                    self.settle(audio, handles);
                } else if !handles.is_empty() {
                    self.live.insert(key, handles);
                }
            }
        }
    }

    /// The events before a resync are lost: their sounds stop, and their keys may start sounds again.
    fn resynced(&mut self, audio: &mut Audio) {
        for handle in std::mem::take(&mut self.live).into_values().flatten() {
            audio.stop(handle);
        }
        self.heard.retain(|_, state| *state != Heard::Predicted);
    }

    /// A new session starts: all sounds of the old one stop, confirmed or not, and nothing is remembered.
    fn cleared(&mut self, audio: &mut Audio) {
        self.resynced(audio);
        for handle in std::mem::take(&mut self.settled) {
            audio.stop(handle);
        }
        self.heard.clear();
    }
}

/// A save that a verified event asks for (see [`Views::checkpoint_on`]).
struct Checkpoint<G: Game> {
    slot: String,
    label: EventName<G>,
}

impl<G: Game> Default for Views<G> {
    fn default() -> Self {
        Self::new()
    }
}

impl<G: Game> Views<G> {
    pub fn new() -> Self {
        Self { layers: Vec::new(), scenes: Vec::new(), started: false, snapshot: None, waiting: Vec::new(), announced: BTreeMap::new(), announced_signals: BTreeMap::new(), overlay: Overlay::default(), audio: Audio::default(), audio_file: None, saves: SaveDesk::default(), quality: QualityState::default(), picture: PictureDesk::default(), restart: Wish::default(), menu: Wish::default(), connection_lost: false, frame_time: Duration::from_secs_f32(1.0 / 60.0), game_seconds: 1.0 / 60.0, replaced: false, sounds: EventSounds::new(), music: Music::default(), effects: Effects::default(), event_effects: Vec::new(), checkpoints: Vec::new(), autosave: None }
    }

    /// One view (made by `factory`) for every entity that has component `C`.
    pub fn entity_view<C: Component>(&mut self, factory: impl EntityFactory<G> + 'static) {
        self.layers.push(Box::new(Layer::<G, C, _> { factory, live: BTreeMap::new(), component: PhantomData }));
    }

    /// A scene view. Called after the ones added before it.
    pub fn scene_view(&mut self, view: impl SceneView<G> + 'static) {
        self.scenes.push(Box::new(view));
    }

    /// What the views drew in the newest call of [`Views::dispatch`]: it is cleared at the start of every call.
    pub fn overlay(&self) -> &Overlay {
        &self.overlay
    }

    /// The overlay, to draw over what the views drew in this frame.
    pub(crate) fn overlay_over_the_views(&mut self) -> &mut Overlay {
        if self.is_empty() {
            // Nothing dispatches, so nothing clears the last frame.
            self.overlay.clear();
        }
        &mut self.overlay
    }

    /// The font of the overlay text (`None`: the 5x7 bitmap font, ASCII only). [`crate::App`] sets it
    /// when the run starts; a window-free `Views` has none until this call.
    pub fn set_font(&mut self, font: Option<FontHandle>) {
        self.overlay.set_font(font);
    }

    /// The window size in pixels that `ctx.screen_size()` reports. [`crate::App`] sets it every frame.
    pub fn set_screen_size(&mut self, size: [f32; 2]) {
        self.overlay.set_screen_size(size);
    }

    /// How long the frames of the next [`Views::dispatch`] calls are: [`ViewContext::save_notice`] counts
    /// its 2.5 seconds with it. [`crate::App`] sets it every frame; without this call it is a 60th of a
    /// second, so a window-free run does not depend on the clock.
    pub fn set_frame_seconds(&mut self, seconds: f32) {
        self.frame_time = Duration::try_from_secs_f32(seconds).unwrap_or_default();
    }

    /// How far the effects ([`Burst`], [`Popup`], [`Shake`], [`Flash`]) go on in each of the next [`Views::dispatch`] calls. [`crate::App`] sets it
    /// every frame, to 0 while the game stands still; without this call it is a 60th of a second.
    pub fn set_game_seconds(&mut self, seconds: f32) {
        self.game_seconds = seconds.max(0.0);
    }

    /// The window and the pictures of the next frame, once per frame and after [`Views::set_frame_seconds`]:
    /// [`ViewContext::quality_notice`] starts with a change. [`crate::App`] calls it.
    pub(crate) fn set_picture(&mut self, now: Picture) {
        self.picture.now = now;
        if let Some(quality) = now.quality {
            self.quality.frame(quality, self.frame_time);
        }
    }

    /// What the views asked for since the last call. The owner of the window carries it out.
    pub(crate) fn take_picture(&mut self) -> Picture {
        std::mem::take(&mut self.picture.asked)
    }

    /// Registers a clip under `name` for `ctx.audio().play_named(name)`. Replaces a clip of the same name.
    pub fn sound(&mut self, name: &str, clip: Clip) {
        self.audio.add(name, clip);
    }

    /// Puts the clip registered under `name`, now or later, in the volume group `bus`.
    pub fn sound_bus(&mut self, name: &str, bus: Bus) {
        self.audio.set_named_bus(name, bus);
    }

    /// Sets the own volume (0..=1) of the clip registered under `name`, now or later (see [`crate::App::sound_volume`]).
    pub fn sound_volume(&mut self, name: &str, volume: f32) {
        self.audio.set_named_volume(name, volume);
    }

    /// Sets the volume (0..=1) that `bus` starts with (see [`crate::Audio::set_bus_volume`]).
    pub fn bus_volume(&mut self, bus: Bus, volume: f32) {
        self.audio.set_bus_volume(bus, volume);
    }

    /// Gives the run the master volume, bus volumes and mutes that are in the text file `path`, and
    /// writes the ones that change into it (see [`crate::App::remember_audio`]). A missing file changes
    /// nothing. The owner of a window-free `Views` calls [`Views::store_audio`] to write.
    pub fn remember_audio(&mut self, path: impl Into<PathBuf>) {
        // Only a bad game id is an error, and there is none here.
        let _ = self.remember_audio_in(Place::File(path.into()));
    }

    pub(crate) fn remember_audio_in(&mut self, place: Place) -> Result<(), SaveError> {
        self.audio_file = AudioFile::open(place, &mut self.audio)?;
        Ok(())
    }

    /// Writes the volumes now when they changed since the last write. [`crate::App`] does it half a second after
    /// the last change and when the run ends.
    pub fn store_audio(&mut self) {
        if let Some(file) = &mut self.audio_file {
            file.flush(self.audio.levels());
        }
    }

    /// The output that the sounds of the views play on. Without one (the default for a window-free
    /// `Views`) the views play nothing. [`crate::App`] makes the run open the system device
    /// when the first sound plays (and none for a screenshot).
    pub fn set_sound_out(&mut self, out: impl SoundOut + 'static) {
        self.audio.set_out(Box::new(out));
    }

    /// Plays the sound `name` (see [`Views::sound`]) for every event of which `name_of` says a name,
    /// from the one place that knows rollbacks. A `Predicted` event starts it at once. A `Canceled`
    /// event stops it. A `Verified` event keeps the sound of its `Predicted` notice and starts none
    /// of its own, and one that was never predicted (offline) starts it. An event key never starts
    /// two sounds, so a rollback that keeps an event does not repeat its sound. A resync stops the sounds
    /// that were still unconfirmed. Several bindings may exist: each can start a sound.
    pub fn on_event_sound<S: Into<String>>(&mut self, name_of: impl Fn(&G::Event) -> Option<S> + 'static) {
        self.sounds.starts.push(Box::new(move |event, audio| audio.play_named(&name_of(event)?.into())));
    }

    /// Plays the [`SoundAt`] that `sound_of` makes of an event, from its place in the world. It follows rollbacks like
    /// [`Views::on_event_sound`].
    pub fn on_event_sound_at(&mut self, sound_of: impl Fn(&G::Event) -> Option<SoundAt> + 'static) {
        self.sounds.starts.push(Box::new(move |event, audio| audio.play_placed(&sound_of(event)?)));
    }

    /// Where the camera of the picture hears the world from.
    pub(crate) fn hear_from(&mut self, ears: Ears) {
        self.audio.hear_from(ears);
    }

    /// Chooses the music from the verified frame (see [`crate::App::music`]). [`Views::dispatch`] starts and changes it,
    /// and the change goes on by the time of [`Views::set_frame_seconds`].
    pub fn music<S: Into<String>>(&mut self, track_of: impl Fn(FrameView<'_>) -> Option<S> + 'static) {
        self.music.choose(Box::new(move |frame| track_of(frame).map(Into::into)));
    }

    /// How long the music takes from one track to the next (see [`crate::App::music_fade`]).
    pub fn music_fade(&mut self, seconds: f32) {
        self.music.fade_for(seconds);
    }

    /// See [`crate::App::menu_music`].
    pub(crate) fn menu_music(&mut self, track: String) {
        self.music.choose_for_menu(track);
    }

    /// One picture of `seconds` real time in which the start menu, or the wait that began there, is shown and no view runs.
    pub(crate) fn menu_shown(&mut self, seconds: f32) {
        self.music.update_in_menu(seconds, &mut self.audio);
        self.poll_audio();
    }

    /// Shows the [`Burst`] that `burst_of` makes of an event. It follows rollbacks like [`Views::on_event_sound`]: a
    /// `Predicted` event starts it at once, a `Canceled` event takes it away, and `Verified` starts one only when
    /// there was no `Predicted` (offline). A resync takes away the ones that were still unconfirmed, and a new session
    /// all of them. Several bindings may exist: each can show a burst.
    pub fn on_event_burst(&mut self, burst_of: impl Fn(&G::Event) -> Option<Burst> + 'static) {
        self.event_effects.push(Box::new(move |event| burst_of(event).map(Effect::Burst)));
    }

    /// Shows the [`Popup`] that `popup_of` makes of an event. It follows rollbacks like [`Views::on_event_burst`].
    pub fn on_event_popup(&mut self, popup_of: impl Fn(&G::Event) -> Option<Popup> + 'static) {
        self.event_effects.push(Box::new(move |event| popup_of(event).map(Effect::Popup)));
    }

    /// Shakes the picture with the [`Shake`] that `shake_of` makes of an event. It follows rollbacks like
    /// [`Views::on_event_burst`].
    pub fn on_event_shake(&mut self, shake_of: impl Fn(&G::Event) -> Option<Shake> + 'static) {
        self.event_effects.push(Box::new(move |event| shake_of(event).map(Effect::Shake)));
    }

    /// Lays the [`Flash`] that `flash_of` makes of an event over the world. It follows rollbacks like
    /// [`Views::on_event_burst`].
    pub fn on_event_flash(&mut self, flash_of: impl Fn(&G::Event) -> Option<Flash> + 'static) {
        self.event_effects.push(Box::new(move |event| flash_of(event).map(Effect::Flash)));
    }

    /// Saves to `slot` with the label `label_of` says, whenever a verified event gets `Some`. Needs
    /// [`Views::enable_saves`]. The save holds the newest verified frame at that moment, a few ticks
    /// after the event at most.
    pub fn checkpoint_on(&mut self, slot: &str, label_of: impl Fn(&G::Event) -> Option<String> + 'static) {
        self.checkpoints.push(Checkpoint { slot: slot.to_string(), label: Box::new(label_of) });
    }

    /// Saves to `slot` after every `every` of game time in which `label` says `Some` (see [`crate::App::autosave`]).
    /// Needs [`Views::enable_saves`]. [`Views::dispatch`] looks at the time.
    pub fn autosave(&mut self, slot: &str, every: Duration, label: impl Fn() -> Option<String> + 'static) {
        self.autosave_keeping(slot, every, 1, label);
    }

    /// Like [`Views::autosave`], and keeps the last `keep` autosaves (see [`crate::App::keep_autosaves`]).
    pub fn autosave_keeping(&mut self, slot: &str, every: Duration, keep: usize, label: impl Fn() -> Option<String> + 'static) {
        self.saves.set_autosave(slot, every, keep);
        self.autosave = Some(Box::new(label));
    }

    /// The run ends: writes the autosave once more, so that the time since the last one is not lost, and waits
    /// for the file. Does nothing when `label` says `None`, or when the slot holds another game and this one
    /// has not been autosaved yet.
    pub fn finish_autosave(&mut self) -> Result<(), SaveError> {
        let label = self.autosave.as_ref().and_then(|label| label());
        self.saves.last_autosave(self.snapshot.as_ref().and_then(Snapshot::verified), label)
    }

    /// Gives the run save slots in `store`. A load must match `players` and `tick_rate`. [`crate::App`]
    /// does this for offline runs only: a networked run does not save or load.
    pub fn enable_saves(&mut self, store: SaveStore, players: u8, tick_rate: u32) {
        self.saves.enable(store, players, tick_rate);
    }

    /// Saves the newest verified frame that [`Views::dispatch`] saw (see [`ViewContext::save_game`]).
    pub fn save_game(&mut self, slot: &str, label: &str) -> Result<SaveInfo, SaveError> {
        let frame = self.snapshot.as_ref().and_then(Snapshot::verified);
        self.saves.save(frame, slot, label)
    }

    /// Reads and checks the save in `slot` (see [`ViewContext::load_game`]).
    pub fn load_game(&mut self, slot: &str) -> Result<SaveInfo, SaveError> {
        self.saves.load::<G>(slot)
    }

    /// The load that was accepted and waits for the end of the frame. The window loop (or a test) takes it
    /// and starts a new session from it ([`LoadedSave::into_session`]), then calls [`Views::session_replaced`].
    pub fn take_load(&mut self) -> Option<LoadedSave> {
        self.saves.take_pending()
    }

    /// A load that was accepted could not start its session: the run goes on, and the notice says why.
    pub fn report_save_failure(&mut self, error: SaveError) {
        self.saves.fail(&error);
    }

    /// The run is offline, so [`ViewContext::restart_game`] works.
    pub(crate) fn allow_restart(&mut self) {
        self.restart.allowed = true;
    }

    #[cfg(test)]
    pub(crate) fn ask_restart(&mut self) {
        self.restart.asked = self.restart.allowed;
    }

    /// Whether a view asked to start the game over since the last call.
    pub(crate) fn take_restart(&mut self) -> bool {
        std::mem::take(&mut self.restart.asked)
    }

    /// The game was chosen in the start menu, so [`ViewContext::open_start_menu`] works.
    pub(crate) fn allow_menu(&mut self) {
        self.menu.allowed = true;
    }

    /// Asks for the start menu like a view. `false` when there is none.
    pub(crate) fn ask_menu(&mut self) -> bool {
        self.menu.asked |= self.menu.allowed;
        self.menu.allowed
    }

    pub(crate) fn take_menu(&mut self) -> bool {
        std::mem::take(&mut self.menu.asked)
    }

    /// The game is over and the start menu opens. The next game can be of another kind, so nothing of this one stays:
    /// no save slots, no restart, no lost connection.
    pub(crate) fn game_left(&mut self) {
        if let Err(error) = self.finish_autosave() {
            eprintln!("the last autosave was not written: {error}");
        }
        self.session_replaced();
        self.music.game_left(&mut self.audio);
        self.saves.disable();
        self.game_paused(false);
        self.restart = Wish::default();
        self.connection_lost = false;
    }

    /// The session of the run was replaced (a load, a restart): the next frame of view calls starts with a resync, the
    /// remembered events and their sounds are dropped, and the views see the new snapshot first.
    pub fn session_replaced(&mut self) {
        self.snapshot = None;
        self.waiting.clear();
        self.announced.clear();
        self.announced_signals.clear();
        self.replaced = true;
        self.saves.session_replaced();
        self.sounds.cleared(&mut self.audio);
        self.effects.clear();
    }

    pub(crate) fn use_sound_device(&mut self) {
        self.audio.use_device();
    }

    pub(crate) fn mute_sound(&mut self) {
        self.audio.mute();
    }

    /// Once per frame, before the views run: whether the clock of the game stands still.
    pub(crate) fn game_paused(&mut self, paused: bool) {
        self.audio.game_paused(paused);
    }

    /// Once per frame: drops an audio output that failed, and remembers volumes that changed.
    pub(crate) fn poll_audio(&mut self) {
        self.audio.poll();
        if let Some(file) = &mut self.audio_file {
            file.tick(self.audio.levels());
        }
    }

    /// `false` when no view is registered, so the caller can skip the work of building poses.
    pub fn is_empty(&self) -> bool {
        self.layers.is_empty() && self.scenes.is_empty() && self.sounds.starts.is_empty() && !self.music.is_chosen() && self.event_effects.is_empty() && self.checkpoints.is_empty() && !self.saves.enabled()
    }

    /// One frame of view callbacks, in this order:
    /// `on_start` (first frame only), session notes and events, `on_destroy`, `on_create`,
    /// entity `on_update`, scene `on_update`.
    ///
    /// `update` is what `Bridge::poll_view` returned. `poses` are the items of the view
    /// world after it took the same update (`ViewWorld::render_items`); entities are matched by key.
    /// Nothing is dropped: events that arrive before the first snapshot are kept until it comes.
    pub fn dispatch(&mut self, bridge: &mut dyn Bridge<G>, update: &ViewUpdate<G::Event>, poses: &[RenderItem]) {
        self.dispatch_poses(bridge, update, Poses::D2(poses));
    }

    /// [`Views::dispatch`] for a 3D run: `poses` are the items of `ViewWorld3::render_items`, and
    /// the entity views get them through [`EntityView::on_update3`].
    pub fn dispatch3(&mut self, bridge: &mut dyn Bridge<G>, update: &ViewUpdate<G::Event>, poses: &[RenderItem3]) {
        self.dispatch_poses(bridge, update, Poses::D3(poses));
    }

    fn dispatch_poses(&mut self, bridge: &mut dyn Bridge<G>, update: &ViewUpdate<G::Event>, poses: Poses<'_>) {
        self.overlay.clear();
        self.saves.tick_notice(self.frame_time);
        if let Some(snapshot) = &update.snapshot {
            self.snapshot = Some(snapshot.clone());
        }
        let mut events = std::mem::take(&mut self.waiting);
        events.extend(update.events.iter().cloned());
        let Some(snapshot) = self.snapshot.clone() else {
            self.waiting = events;
            return;
        };
        // The context borrows the overlay and the audio while the view calls borrow `self`, so they are moved out for the frame.
        let mut overlay = std::mem::take(&mut self.overlay);
        let mut audio = std::mem::take(&mut self.audio);
        let mut effects = std::mem::take(&mut self.effects);
        effects.advance(self.game_seconds);
        let mut saves = std::mem::take(&mut self.saves);
        let mut picture = std::mem::take(&mut self.picture);
        let mut restart = self.restart;
        let mut menu = self.menu;
        let mut ctx = ViewContext { snapshot: &snapshot, local: bridge.local_slots(), bridge, overlay: &mut overlay, audio: &mut audio, effects: &mut effects, saves: &mut saves, quality: self.quality, picture: &mut picture, restart: &mut restart, menu: &mut menu, connection_lost: self.connection_lost };

        if std::mem::take(&mut self.replaced) {
            // A new session: what the views remember of the old one is void, as after a resync.
            self.resynced(&mut ctx);
            for scene in &mut self.scenes {
                scene.on_load(&mut ctx);
            }
        }

        if !self.started {
            self.started = true;
            for scene in &mut self.scenes {
                scene.on_start(&mut ctx);
            }
        }
        if let Some(resync) = &update.resync {
            // Events before the resync are gone. Speculative effects must not wait for a `Canceled` that cannot come.
            self.resynced(&mut ctx);
            for recovery in &resync.lifecycle {
                self.session_note(&mut ctx, recovery.last);
            }
        }
        for event in events {
            match event {
                BridgeEvent::ViewResynced(_) => self.resynced(&mut ctx),
                BridgeEvent::Lifecycle(note) => self.session_note(&mut ctx, note),
                BridgeEvent::Player { key, status } => match status {
                    EventStatus::Predicted(signal) => {
                        self.announced_signals.insert(key, signal.clone());
                        self.player(&mut ctx, &signal, EventState::Predicted);
                    }
                    EventStatus::Verified(signal) => {
                        self.announced_signals.remove(&key);
                        self.player(&mut ctx, &signal, EventState::Verified);
                    }
                    EventStatus::Canceled => {
                        if let Some(signal) = self.announced_signals.remove(&key) {
                            self.player(&mut ctx, &signal, EventState::Canceled);
                        }
                    }
                },
                BridgeEvent::Sim { key, status } => match status {
                    EventStatus::Predicted(payload) => {
                        self.sounds.status(ctx.audio, key, &EventStatus::Predicted(payload));
                        if self.announced.insert(key, payload).is_none() {
                            self.show_effects(&mut ctx, key, true, &payload);
                        }
                        self.event(&mut ctx, &payload, EventState::Predicted);
                    }
                    EventStatus::Verified(payload) => {
                        self.sounds.status(ctx.audio, key, &EventStatus::Verified(payload));
                        if self.announced.remove(&key).is_some() {
                            ctx.effects.settle(key);
                        } else {
                            self.show_effects(&mut ctx, key, false, &payload);
                        }
                        self.event(&mut ctx, &payload, EventState::Verified);
                        self.checkpoint(&mut ctx, &payload);
                    }
                    EventStatus::Canceled => {
                        self.sounds.status(ctx.audio, key, &EventStatus::Canceled);
                        ctx.effects.cancel(key);
                        // Nothing to cancel when the view never saw the event (it was forgotten at a resync).
                        if let Some(payload) = self.announced.remove(&key) {
                            self.event(&mut ctx, &payload, EventState::Canceled);
                        }
                    }
                },
            }
        }

        for layer in &mut self.layers {
            layer.sync(&mut ctx);
        }
        if !self.layers.is_empty() {
            let by_entity = poses.by_entity();
            for layer in &mut self.layers {
                layer.update(&mut ctx, &by_entity);
            }
        }
        for scene in &mut self.scenes {
            scene.on_update(&mut ctx);
        }
        if ctx.menu.asked {
            // The last frame of this game: an entity of the next one can have the same key.
            for layer in &mut self.layers {
                layer.clear(&mut ctx);
            }
        }
        drop(ctx);
        self.music.update(snapshot.verified(), self.frame_time.as_secs_f32(), &mut audio);
        overlay.show_dots(effects.dots());
        overlay.set_shake(effects.shake());
        overlay.set_flash(effects.flash());
        let scale = overlay.ui_scale();
        for label in effects.labels() {
            overlay.label3(label.at, label.size * scale, label.color, &label.text);
        }
        self.overlay = overlay;
        self.audio = audio;
        self.effects = effects;
        self.saves = saves;
        self.picture = picture;
        self.restart = restart;
        self.menu = menu;
        // After the views: they may just have opened a screen, or gone on from a load.
        if let Some(label) = &self.autosave {
            self.saves.autosave(snapshot.verified(), label());
        }
    }

    fn checkpoint(&mut self, ctx: &mut ViewContext<'_, G>, payload: &G::Event) {
        for checkpoint in &self.checkpoints {
            if let Some(label) = (checkpoint.label)(payload) {
                let _ = ctx.save_game(&checkpoint.slot, &label);
            }
        }
    }

    fn show_effects(&self, ctx: &mut ViewContext<'_, G>, key: EventKey, guess: bool, payload: &G::Event) {
        // Many ticks can run in one frame (`--ticks`), and the event may be of the first of them.
        let age = ctx.tick().saturating_sub(key.tick) as f32 / ctx.bridge.tick_rate().max(1) as f32;
        for effect in self.event_effects.iter().filter_map(|effect_of| effect_of(payload)) {
            ctx.effects.start(guess.then_some(key), effect, age);
        }
    }

    fn event(&mut self, ctx: &mut ViewContext<'_, G>, payload: &G::Event, state: EventState) {
        for scene in &mut self.scenes {
            scene.on_event(ctx, payload, state);
        }
    }

    fn player(&mut self, ctx: &mut ViewContext<'_, G>, signal: &RawPlayerSignal, state: EventState) {
        for scene in &mut self.scenes {
            scene.on_player(ctx, signal, state);
        }
    }

    /// Forgets the payloads of the `Predicted` events and tells the scene views.
    fn resynced(&mut self, ctx: &mut ViewContext<'_, G>) {
        self.announced.clear();
        self.announced_signals.clear();
        self.sounds.resynced(ctx.audio);
        ctx.effects.drop_guesses();
        for scene in &mut self.scenes {
            scene.on_resync(ctx);
        }
    }

    fn session_note(&mut self, ctx: &mut ViewContext<'_, G>, note: Lifecycle) {
        if note == Lifecycle::Disconnected {
            self.connection_lost = true;
            ctx.connection_lost = true;
        }
        for scene in &mut self.scenes {
            scene.on_session(ctx, note);
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_new_quality_is_told_for_a_while_and_the_first_one_is_not() {
        let mut state = QualityState::default();
        let step = NOTICE_TIME / 2;
        state.frame(Quality::Low, step);
        assert_eq!(state.notice(), None, "the game started with it");
        state.frame(Quality::High, step);
        state.frame(Quality::High, step);
        assert_eq!(state.notice(), Some(Quality::High));
        state.frame(Quality::High, step);
        assert_eq!(state.notice(), None);
    }
}
