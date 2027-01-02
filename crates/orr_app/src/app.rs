//! The builder and the window loop.

use std::cell::RefCell;
use std::collections::hash_map::RandomState;
use std::fmt;
use std::hash::BuildHasher;
use std::io::Read;
use std::marker::PhantomData;
use std::panic::{catch_unwind, resume_unwind, AssertUnwindSafe};
use std::path::{Path, PathBuf};
use std::rc::Rc;
use std::sync::Arc;
use std::time::{Duration, Instant};

use orr_audio::{Bus, Clip};
use orr_bridge::{Bridge, BridgeConfig, BridgeError, BridgeEvent, FrameView, InProc, PlayHost, PlayerSlot, SimControl, Snapshot, Threaded, ViewUpdate};
use orr_ecs::level::{self, Level};
use orr_ecs::{Component, Frame};
use orr_reflect::{Scene, SceneIndex, TypeRegistry};
use orr_render::orr_rhi::Wgpu;
use orr_render::{Camera, Camera3D, RenderList, RenderList3D, Renderer3D, WindowRenderer, WindowRenderer3D};
use orr_session::{ControlOp, PlayConfig, PlaySession, Tape};
use orr_sim::{Game, Players, Simulation};
use orr_view::{RenderItem, RenderItem3, ViewConfig, ViewWorld, ViewWorld3};
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{DeviceEvent, DeviceId, ElementState, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Fullscreen, Icon, Window, WindowId};

use crate::camera_delay::CameraDelay;
use crate::capture::{Capture, Wanted};
use crate::cli::{Args, RunMode, USAGE};
use crate::clipboard::{self, Clipboard, Edit};
use crate::effects::{Burst, Popup};
use crate::flash::Flash;
use crate::shake::{shaken, shaken3, Shake};
use crate::sound_at::{Ears, SoundAt};
use crate::font::{system_font, system_font_candidates, Font, FontHandle};
use crate::frame_limit::{FrameClock, FrameLimit};
use crate::overlay::{Overlay, TextPass};
use crate::input::{Device, InputContext};
use crate::lobby::{JoinWords, Lobby, NoGame, Progress};
use crate::finder::Finder;
use crate::net::{self, Hosted, Join, Joined, NetScene};
use crate::pace::{presses_seen, Advance, Outcome, Pacer};
use crate::models::ModelScene;
use crate::mouse::{Eye, WheelEcho};
use crate::player_file::{Place, PlayerFile};
use crate::recording::{self, ReplayWatch, Wind};
use crate::save::{LoadedSave, SaveError, SaveMigration, SaveStore};
use crate::screens::Screens;
use crate::times::{self, Part, StepTimes, Times};
use crate::start_menu::{self, Choice, StartMenu, StartWords};
use crate::images::{ImageSource, Images};
use crate::ogg_vorbis::{clip_from_ogg, is_ogg};
use crate::wav::{clip_from_wav, MAX_WAV_BYTES};
use crate::shot::{render_rgba, render_rgba3, write_png};
use crate::trail::Trails;
use crate::view2d::{fill_draw_list, SharedView, View2D};
use crate::picture3::ShapeImages;
use crate::view3d::{fill_draw_list3, ModelDraw, SharedView3, View3D};
use crate::views::{EntityFactory, Picture, SceneView, Views};
use crate::window_mode::WindowMode;
use crate::quality::Quality;

/// Why a run could not start or ended badly.
#[derive(Debug)]
pub struct Error(String);

impl fmt::Display for Error {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for Error {}

impl From<String> for Error {
    fn from(message: String) -> Self {
        Self(message)
    }
}

/// The first local player of an offline run (the others follow: slots `0..local_players`).
const LOCAL_SLOT: PlayerSlot = PlayerSlot(0);
pub(crate) const DEFAULT_TICK_RATE: u32 = 60;
pub(crate) const DEFAULT_SEED: u64 = 42;

type InputFn<G> = Box<dyn FnMut(&InputContext, PlayerSlot) -> <G as Game>::Input>;
type CopyFn<G> = fn(&<G as Game>::Config) -> <G as Game>::Config;
type BotFn<G> = Box<dyn FnMut(PlayerSlot, u64) -> <G as Game>::Input>;
type Offline<G> = InProc<G, PlayHost<G>>;

/// The bridge of a run: the game inside this process (offline), or a relay client on its own thread.
enum Driver<G: Game> {
    Offline(Box<Offline<G>>),
    Net(Box<Threaded<G>>),
    /// A relay client whose game has not started: the window shows how far it is.
    Joining(Box<Lobby<G>>),
    /// The menu of [`App::start_menu`] is shown: nobody chose a game yet.
    Choosing,
    /// `--erp`: a host that tools can reach, on a thread of this process.
    #[cfg(feature = "erp")]
    Tools(Box<crate::erp::Tools<G>>),
}

impl<G: Game> Driver<G> {
    /// Runs `n` ticks now. Only an offline run can: a relay client follows the clock of the server,
    /// and `--erp` refuses `--ticks`.
    fn step(&mut self, n: u32) {
        match self {
            Driver::Offline(bridge) => bridge.step(n),
            Driver::Net(bridge) => bridge.step(n),
            Driver::Joining(_) | Driver::Choosing => {}
            #[cfg(feature = "erp")]
            Driver::Tools(_) => {}
        }
    }

    /// The game wants to stand still, or goes on. A tool host keeps the clock, so it is told.
    /// `false`: not told yet (the game has no session), say it again.
    fn set_paused(&self, _paused: bool) -> bool {
        match self {
            Driver::Offline(_) | Driver::Net(_) | Driver::Joining(_) | Driver::Choosing => true,
            #[cfg(feature = "erp")]
            Driver::Tools(tools) => tools.set_paused(_paused),
        }
    }

    /// A tool paused or stopped the game: no tick will see what is pressed now.
    fn held_by_tools(&self) -> bool {
        match self {
            Driver::Offline(_) | Driver::Net(_) | Driver::Joining(_) | Driver::Choosing => false,
            #[cfg(feature = "erp")]
            Driver::Tools(tools) => !tools.is_running(),
        }
    }

    /// Changes when a tool stopped or started the game (its epochs start again).
    fn sessions(&self) -> u64 {
        match self {
            Driver::Offline(_) | Driver::Net(_) | Driver::Joining(_) | Driver::Choosing => 0,
            #[cfg(feature = "erp")]
            Driver::Tools(tools) => tools.sessions(),
        }
    }

    /// Says when the game closes over level edits of a tool that nobody saved.
    fn warn_unsaved(&self) {
        #[cfg(feature = "erp")]
        if let Driver::Tools(tools) = self {
            if tools.has_unsaved_edits() {
                eprintln!("tools: the level was changed and not saved (`orr save --write` before closing keeps changes)");
            }
        }
    }

    /// Fails when the tool host of `--erp` is gone.
    fn report(&mut self) -> Result<(), String> {
        match self {
            Driver::Offline(_) | Driver::Net(_) | Driver::Joining(_) | Driver::Choosing => Ok(()),
            #[cfg(feature = "erp")]
            Driver::Tools(tools) => tools.report(),
        }
    }
}

macro_rules! delegate {
    ($self:ident.$method:ident($($arg:expr),*)) => {
        match $self {
            Driver::Offline(bridge) => bridge.$method($($arg),*),
            Driver::Net(bridge) => bridge.$method($($arg),*),
            Driver::Joining(_) | Driver::Choosing => NoGame::<G>(PhantomData).$method($($arg),*),
            #[cfg(feature = "erp")]
            Driver::Tools(bridge) => bridge.$method($($arg),*),
        }
    };
}

impl<G: Game> Bridge<G> for Driver<G> {
    fn tick_rate(&self) -> u32 {
        delegate!(self.tick_rate())
    }
    fn local_slot(&self) -> PlayerSlot {
        delegate!(self.local_slot())
    }
    fn player_count(&self) -> u8 {
        delegate!(self.player_count())
    }
    fn local_slots(&self) -> Vec<PlayerSlot> {
        delegate!(self.local_slots())
    }
    fn set_input(&mut self, player: PlayerSlot, input: G::Input) -> Result<(), BridgeError> {
        delegate!(self.set_input(player, input))
    }
    fn send_command(&mut self, command: G::Command) -> Result<(), BridgeError> {
        delegate!(self.send_command(command))
    }
    fn update(&mut self, elapsed: Duration) {
        delegate!(self.update(elapsed))
    }
    fn snapshot(&self) -> Option<Snapshot> {
        delegate!(self.snapshot())
    }
    fn drain_events(&mut self) -> Vec<BridgeEvent<G::Event>> {
        delegate!(self.drain_events())
    }
    fn poll_view(&mut self) -> ViewUpdate<G::Event> {
        delegate!(self.poll_view())
    }
    fn is_alive(&self) -> bool {
        delegate!(self.is_alive())
    }
}

/// Which font draws the overlay text.
enum FontChoice {
    /// The first system font with Hangul, else the 5x7 bitmap font.
    System,
    /// Always the 5x7 bitmap font.
    Bitmap,
    Bytes(String, Vec<u8>),
    File(PathBuf),
}

#[derive(Clone)]
pub(crate) struct SceneSource {
    pub(crate) path: PathBuf,
    pub(crate) register: fn(&mut TypeRegistry),
    /// The files of [`App::levels`], the levels after `path`.
    pub(crate) levels: Vec<PathBuf>,
}

/// Where the bytes of a sound file come from (see [`App::sound_file`] and [`App::sound_bytes`]).
enum SoundSource {
    File(PathBuf),
    Bytes(Vec<u8>),
}

/// What [`App::saves`] asked for.
struct SaveSetup {
    game: String,
    version: u32,
    folder: Option<PathBuf>,
}

/// What [`App::autosave`] asked for: the slot, the time between two saves, and the label.
type AutosaveSetup = (String, Duration, Box<dyn Fn() -> Option<String>>);

/// What a key does for the saves of an offline run (see [`App::save_key`], [`App::load_key`]).
#[derive(Clone, Debug, PartialEq, Eq)]
enum Hot {
    Save(String),
    Load(String),
}

/// A bot that the host of every offline session (also one that a load starts) calls.
type SharedBot<G> = Rc<RefCell<BotFn<G>>>;

/// What an offline run needs to start a session again, from a save or from the beginning.
struct Parts<G: Game> {
    /// The frame before the first tick.
    first: Frame,
    player_data: Vec<u8>,
    players: u8,
    local_players: u8,
    seed: u64,
    tick_rate: u32,
    bot: Option<SharedBot<G>>,
}

impl<G: Game> Parts<G> {
    /// The offline bridge of `session`. `announce` is the start data of the local players when the
    /// session is new and must announce its players; a session that comes from a save has them in its frame.
    fn bridge(&self, session: PlaySession<G>, announce: Option<Vec<u8>>) -> Offline<G> {
        let mut host = PlayHost::new(session, LOCAL_SLOT).with_extra_local_slots((1..self.local_players).map(PlayerSlot));
        if let Some(data) = announce {
            let local_players = self.local_players;
            host = host.with_announced_players_data(move |slot| if slot.0 < local_players { data.clone() } else { Vec::new() });
        }
        if let Some(bot) = &self.bot {
            let bot = bot.clone();
            host = host.with_bot(move |slot, tick| (bot.borrow_mut())(slot, tick));
        }
        InProc::new(host, BridgeConfig::default())
    }

    /// A new offline bridge that continues from `save`.
    fn bridge_from_save(&self, save: &LoadedSave) -> Result<Offline<G>, SaveError> {
        Ok(self.bridge(save.into_session::<G>(self.seed)?, None))
    }

    /// A new offline bridge that plays the run again from its first frame.
    fn bridge_from_start(&self) -> Offline<G> {
        let cfg = PlayConfig::new(self.players, self.seed, self.tick_rate);
        let session = PlaySession::<G>::from_frame(cfg, &self.first).expect("the first frame is one of this game");
        self.bridge(session, Some(self.player_data.clone()))
    }
}

/// Runs game `G` in a window. By default it runs offline: one or more local players on one
/// screen, no server. `--host` and `--connect` (see `--help`) play the same game on a relay
/// server instead, with one player per window; the builder code does not change.
///
/// ```text
/// App::<MyGame>::new()
///     .input(|keys, _slot| MyInput::from(keys))
///     .view(MyLook)
///     .run()
///
/// // The same game in 3D, with the default look (`Look3D`):
/// App::<MyGame>::new()
///     .input(|keys, _slot| MyInput::from(keys))
///     .view3d(Look3D::default())
///     .run()
///
/// // Two players on one keyboard (slot 0: WASD, slot 1: arrows):
/// App::<MyGame>::new()
///     .local_players(2)
///     .input(|keys, slot| MyInput::from(keys.stick_for_slot(slot)))
///     .view(MyLook)
///     .run()
/// ```
pub struct App<G: Game> {
    config: Option<G::Config>,
    scene: Option<SceneSource>,
    levels: Vec<PathBuf>,
    tick_rate: u32,
    players: u8,
    local_players: u8,
    seed: u64,
    title: String,
    /// See [`App::icon`].
    icon: Option<PathBuf>,
    input: Option<InputFn<G>>,
    bot: Option<SharedBot<G>>,
    view: Option<Rc<dyn View2D>>,
    view3: Option<Rc<dyn View3D>>,
    views: Views<G>,
    /// The start data of the local players, as bytes (see [`App::player_data`]); empty: the default.
    player_data: Vec<u8>,
    /// Devices given to slots by hand (see [`App::assign_device`]).
    devices: Vec<(PlayerSlot, Device)>,
    font: FontChoice,
    /// Sound files that are read when the run starts.
    sound_files: Vec<(String, SoundSource)>,
    /// See [`App::image_file`].
    images: Vec<(String, ImageSource)>,
    /// See [`App::pixel_art`].
    pixel_art: bool,
    /// Where the volumes are kept (see [`App::remember_audio`]).
    audio_place: Option<Place>,
    /// Where the keys of the player are kept, and the screens that change them (see [`App::remember_keys`]).
    keys_place: Option<(Screens, Place)>,
    /// The same for the mouse (see [`App::remember_mouse`]).
    mouse_place: Option<(Screens, Place)>,
    /// See [`App::fullscreen_key`], [`App::fullscreen`] and [`App::remember_window`].
    fullscreen_key: Option<KeyCode>,
    fullscreen: bool,
    /// See [`App::quality_key`] and [`App::quality`].
    quality_key: Option<KeyCode>,
    quality: Quality,
    window_place: Option<Place>,
    /// See [`App::crash_report`]: the place and the version of the game.
    crash_place: Option<(Place, String)>,
    saves: Option<SaveSetup>,
    /// What `saves` became with the first offline game, for the later ones.
    save_store: Option<SaveStore>,
    migrations: Vec<SaveMigration>,
    hotkeys: Vec<(KeyCode, Hot)>,
    /// See [`App::autosave`].
    autosave: Option<AutosaveSetup>,
    /// See [`App::join_words`].
    join_words: JoinWords,
    /// See [`App::start_menu`].
    start_words: Option<StartWords>,
    /// Copies the config, so that the menu can start more than one game.
    copy_config: Option<CopyFn<G>>,
    /// See [`App::remember_join`].
    join_place: Option<Place>,
    /// See [`App::keep_autosaves`].
    keep_autosaves: usize,
    /// See [`App::capture_pointer`].
    capture: Option<Wanted>,
    /// See [`App::pause_when`].
    pause: Option<Wanted>,
    /// See [`App::on_leave`].
    leave: Option<Leave>,
    /// What the offline bridge was built from (set by `build_bridge`).
    parts: Option<Parts<G>>,
}

impl<G: Game> App<G>
where
    G::Config: Default,
{
    /// A run of `G` with `G::Config::default()` as the setup argument.
    pub fn new() -> Self {
        Self::with_config(G::Config::default())
    }
}

impl<G: Game> Default for App<G>
where
    G::Config: Default,
{
    fn default() -> Self {
        Self::new()
    }
}

impl<G: Game> App<G> {
    /// A run of `G` that starts from `G::setup(frame, &config)`.
    pub fn with_config(config: G::Config) -> Self {
        Self {
            config: Some(config),
            scene: None,
            levels: Vec::new(),
            tick_rate: DEFAULT_TICK_RATE,
            players: 1,
            local_players: 1,
            seed: DEFAULT_SEED,
            title: "Orrery".to_string(),
            icon: None,
            input: None,
            bot: None,
            view: None,
            view3: None,
            views: Views::new(),
            player_data: Vec::new(),
            devices: Vec::new(),
            font: FontChoice::System,
            sound_files: Vec::new(),
            images: Vec::new(),
            pixel_art: false,
            audio_place: None,
            keys_place: None,
            mouse_place: None,
            fullscreen_key: None,
            fullscreen: false,
            quality_key: None,
            quality: Quality::High,
            window_place: None,
            crash_place: None,
            saves: None,
            save_store: None,
            migrations: Vec::new(),
            hotkeys: Vec::new(),
            autosave: None,
            join_words: JoinWords::default(),
            start_words: None,
            copy_config: None,
            join_place: None,
            keep_autosaves: 1,
            capture: None,
            pause: None,
            leave: None,
            parts: None,
        }
    }

    /// Starts from a scene file instead of `G::setup`. `register` adds the reflected
    /// types of `G` (for example the game's `register_reflect` function).
    pub fn scene(mut self, path: impl Into<PathBuf>, register: fn(&mut TypeRegistry)) -> Self {
        self.scene = Some(SceneSource { path: path.into(), register, levels: Vec::new() });
        self
    }

    /// The scene files of the levels after the one of [`App::scene`], in order. The file of `scene` is level 0, the
    /// first one here is level 1. The rules go to a level with [`orr_sim::level::enter`]:
    ///
    /// ```ignore
    /// fn register(builder: &mut ComponentRegistryBuilder) {
    ///     level::register(builder); // without this the run stops with an error
    ///     // ...
    /// }
    ///
    /// fn next_level(ctx: &mut SimContext<Collect>) {
    ///     if ctx.frame.count::<Coin>() == 0 {
    ///         let next = level::current(ctx.frame) + 1;
    ///         if !level::enter(ctx.frame, next) { /* that was the last one */ }
    ///     }
    /// }
    /// ```
    ///
    /// A game without this method that registers levels has one, level 0. `level::enter(ctx.frame, 0)` starts it again,
    /// also in a networked game. The levels are in the state of the game: saves, recordings and players who join late
    /// use the levels that the game started with, and in a networked game all windows need the same files.
    pub fn levels<P: Into<PathBuf>>(mut self, paths: impl IntoIterator<Item = P>) -> Self {
        self.levels = paths.into_iter().map(Into::into).collect();
        self
    }

    /// Ticks per second of the simulation (default 60). The `Game` trait has no tick rate of its own.
    pub fn tick_rate(mut self, ticks_per_second: u32) -> Self {
        self.tick_rate = ticks_per_second.max(1);
        self
    }

    /// Players in the simulation (default 1). Slots `0..local_players` are local
    /// (see [`App::local_players`]); the others get default input unless [`App::bot`] drives them.
    pub fn players(mut self, count: u8) -> Self {
        self.players = count.max(1);
        self
    }

    /// How many players share this screen (default 1): slots `0..n` are local and
    /// every frame the [`App::input`] function is called for each of them. Slots
    /// from `n` up to [`App::players`] are not local; the bot drives them. The
    /// simulation has at least `n` players, so `local_players(2)` alone makes a
    /// two-player game. A count of 0 is read as 1.
    ///
    /// [`crate::ViewContext::local_players`] and `is_local` report all of them.
    pub fn local_players(mut self, count: u8) -> Self {
        self.local_players = count.max(1);
        self
    }

    /// The start data of the local players, for a game with [`Players`]: the `data` of the `Added`
    /// signal that creates their avatars (a color, a name, a character). Offline, every local
    /// player gets it and the other players get the default value. With `--host` and `--connect`,
    /// the window sends it when it joins and the server gives it to every window, in the same
    /// `Added` signal. Without this call the start data is `G::Player::default()`.
    ///
    /// `Players::Player` must be at most `orr_proto::MAX_PLAYER_DATA` (256) bytes; the run
    /// stops with an error before it starts otherwise.
    pub fn player_data(mut self, value: G::Player) -> Self
    where
        G: Players,
    {
        self.player_data = bytemuck::bytes_of(&value).to_vec();
        self
    }

    /// Plays `slot` with `device` for `InputContext::stick_of`, instead of the default
    /// (slot 0 keyboard, slot 1 first pad, slot 2 second pad).
    pub fn assign_device(mut self, slot: PlayerSlot, device: Device) -> Self {
        self.devices.push((slot, device));
        self
    }

    /// The font of the overlay text (`ctx.draw().text(..)`, `text_box(..)`, the [`crate::Screens`]):
    /// the bytes of a `.ttf`, `.otf` or `.ttc` file, which the game embeds with `include_bytes!`.
    /// `name` appears in messages. Without this call or [`App::font_file`] the run uses the system
    /// font with Hangul (on Windows `malgun.ttf`), and the 5x7 bitmap font (ASCII only) when
    /// there is none. A font that cannot be read stops the run with an error.
    pub fn font(mut self, name: &str, bytes: impl Into<Vec<u8>>) -> Self {
        self.font = FontChoice::Bytes(name.to_string(), bytes.into());
        self
    }

    /// The same with a font file that is read when the run starts.
    pub fn font_file(mut self, path: impl Into<PathBuf>) -> Self {
        self.font = FontChoice::File(path.into());
        self
    }

    /// Draws the overlay text with the 5x7 bitmap font (ASCII capitals, digits, a few signs)
    /// even when a system font exists: the same picture on every machine.
    pub fn bitmap_font(mut self) -> Self {
        self.font = FontChoice::Bitmap;
        self
    }

    /// Seed of the simulation random numbers (default 42).
    pub fn seed(mut self, seed: u64) -> Self {
        self.seed = seed;
        self
    }

    /// The window title.
    pub fn title(mut self, title: impl Into<String>) -> Self {
        self.title = title.into();
        self
    }

    /// The icon of the window in the title bar and the task bar: a square PNG file of at most 1024x1024 pixels
    /// (256x256 is a good size). Windows and Linux with X11 show it. Wayland and macOS take the icon of the
    /// installed program instead. The icon of the program file is not changed here: on Windows `orr pack` sets
    /// it from `assets/icon.png`.
    /// The file is read when the run starts; one that is missing or refused stops the run with an error that names it.
    pub fn icon(mut self, path: impl Into<PathBuf>) -> Self {
        self.icon = Some(path.into());
        self
    }

    /// Turns the held keys into the input of a local player. Called every frame, once for
    /// each local slot, with that slot. `InputContext::stick_for_slot` maps slot 0 to
    /// WASD and slot 1 to the arrow keys. `InputContext::stick_of` follows the controllers too:
    /// slot 0 the keyboard, slot 1 the first pad, slot 2 the second pad, and so on.
    pub fn input(mut self, poll: impl FnMut(&InputContext, PlayerSlot) -> G::Input + 'static) -> Self {
        self.input = Some(Box::new(poll));
        self
    }

    /// Input of every slot that is not local: `bot(slot, tick)` runs before each tick.
    pub fn bot(mut self, bot: impl FnMut(PlayerSlot, u64) -> G::Input + 'static) -> Self {
        self.bot = Some(Rc::new(RefCell::new(Box::new(bot))));
        self
    }

    /// What to draw in 2D: see [`View2D`]. A run draws either in 2D or in 3D ([`App::view3d`]), not both.
    pub fn view(mut self, view: impl View2D + 'static) -> Self {
        self.view = Some(Rc::new(view));
        self
    }

    /// What to draw in 3D: see [`View3D`] and the ready-made [`crate::Look3D`]. Entity views, scene
    /// views, players, `--host`, `--connect` and `--screenshot` work as in 2D. Entity views get
    /// [`crate::EntityView::on_update3`] instead of `on_update`.
    pub fn view3d(mut self, view: impl View3D + 'static) -> Self {
        self.view3 = Some(Rc::new(view));
        self
    }

    /// One [`crate::EntityView`] for every entity that has component `C` in the newest
    /// predicted frame. `factory` makes a view for each new entity (`MyView::default` works).
    pub fn entity_view<C: Component>(mut self, factory: impl EntityFactory<G> + 'static) -> Self {
        self.views.entity_view::<C>(factory);
        self
    }

    /// A [`crate::SceneView`]: one object for the whole scene. Several are allowed and are called in the order added.
    pub fn scene_view(mut self, view: impl SceneView<G> + 'static) -> Self {
        self.views.scene_view(view);
        self
    }

    /// Registers the PNG file `path` under `name`. Every view shows it on the screen with
    /// `ctx.draw().picture(..)` (see [`Overlay::picture`]). In a 2D view an entity whose style has the shape
    /// `Shape::Picture(Picture::new(name))` is drawn with it too, and so is a backdrop item. In a 3D view
    /// [`View3D::picture`] puts it on the shape of an entity. [`crate::Picture::cell`] shows one
    /// drawing of a sheet. A side has at most 2048 pixels, and the image is filtered when it is drawn larger or
    /// smaller (see [`App::pixel_art`]).
    /// The file is read when the run starts (a relative path is relative to the working directory).
    /// A file that is missing or refused stops the run with an error that names the image and the file.
    pub fn image_file(mut self, name: &str, path: impl Into<PathBuf>) -> Self {
        self.images.push((name.to_string(), ImageSource::File(path.into())));
        self
    }

    /// Like [`App::image_file`] with the bytes of a PNG file, which the game embeds with `include_bytes!`.
    pub fn image_bytes(mut self, name: &str, bytes: impl Into<Vec<u8>>) -> Self {
        self.images.push((name.to_string(), ImageSource::Bytes(bytes.into())));
        self
    }

    /// Draws the pixels of all images as sharp squares, without filtering.
    pub fn pixel_art(mut self) -> Self {
        self.pixel_art = true;
        self
    }

    /// Registers a sound under `name` for `ctx.audio().play_named(name)` in the views. The clip is made
    /// once, here (generate its samples with `Clip::from_stereo`). The run opens the system audio
    /// device when the first sound plays; without a device the run is silent (said once on stderr),
    /// and a `--screenshot` run never opens one.
    pub fn sound(mut self, name: &str, clip: Clip) -> Self {
        self.views.sound(name, clip);
        self
    }

    /// Registers the WAV or Ogg Vorbis file `path` under `name` for `ctx.audio().play_named(name)` and
    /// for [`App::on_event_sound`]. The content tells the format, not the extension. Mono or stereo,
    /// 8000 to 192000 Hz, at most 10 minutes at 48000 Hz (see [`crate::clip_from_wav`] and
    /// [`crate::clip_from_ogg`]); the mixer resamples it to the output rate. The decoded sound stays in memory: 23 MB per minute at 48000 Hz.
    /// The file is read when the run starts (a relative path is relative to the working directory).
    /// A file that is missing or refused stops the run with an error that names the sound and the file.
    pub fn sound_file(mut self, name: &str, path: impl Into<PathBuf>) -> Self {
        self.sound_files.push((name.to_string(), SoundSource::File(path.into())));
        self
    }

    /// Like [`App::sound_file`] with the bytes of a WAV or Ogg Vorbis file, which the game embeds with
    /// `include_bytes!`: the run needs no file next to the program.
    pub fn sound_bytes(mut self, name: &str, bytes: impl Into<Vec<u8>>) -> Self {
        self.sound_files.push((name.to_string(), SoundSource::Bytes(bytes.into())));
        self
    }

    /// [`App::sound_bytes`] under its older name.
    pub fn sound_wav(self, name: &str, bytes: impl Into<Vec<u8>>) -> Self {
        self.sound_bytes(name, bytes)
    }

    /// Puts the sound registered under `name` in the volume group `bus`, however it is played
    /// ([`Bus::Effects`] without this). The views set the volume of a bus with
    /// `ctx.audio().set_bus_volume(Bus::Music, 0.4)` and mute it with `set_bus_muted`.
    pub fn sound_bus(mut self, name: &str, bus: Bus) -> Self {
        self.views.sound_bus(name, bus);
        self
    }

    /// Plays the sound registered under `name` at `volume` (0..=1, 1 as recorded), however it is played: as music
    /// ([`App::music`], [`App::menu_music`]), for an event ([`App::on_event_sound`]) or by a view. It makes a file that
    /// is louder than the others fit without an edit of the file, and multiplies with the volumes that the player
    /// chooses. Only `ctx.audio().set_volume` on the handle of a playing sound takes its place.
    pub fn sound_volume(mut self, name: &str, volume: f32) -> Self {
        self.views.sound_volume(name, volume);
        self
    }

    /// The volume (0..=1) that the sounds in `bus` start with. Set the defaults of the game here and not in
    /// `on_start` of a view: a view runs after [`App::remember_audio`] and would undo what the player chose.
    pub fn bus_volume(mut self, bus: Bus, volume: f32) -> Self {
        self.views.bus_volume(bus, volume);
        self
    }

    /// Remembers the volumes of the player between runs: the master volume and the volume and mute of each
    /// bus that the views set through `ctx.audio()`. `game` is the id of [`App::saves`] (1 to 64 letters, digits,
    /// `-` or `_`); the file is `audio.txt` beside its `saves` folder. It is read when the run starts and
    /// written half a second after a change and at the end of the run. A damaged file is said on stderr and the
    /// game keeps its own volumes. Networked runs remember too; a `--screenshot` run neither reads nor writes.
    pub fn remember_audio(mut self, game: &str) -> Self {
        self.audio_place = Some(Place::Game(game.to_string()));
        self
    }

    /// [`App::remember_audio`] with an explicit file instead of the one in the per-user data folder.
    pub fn remember_audio_file(mut self, path: impl Into<PathBuf>) -> Self {
        self.audio_place = Some(Place::File(path.into()));
        self
    }

    /// Remembers the keys that the player chose on the key screen of `screens` (see [`Screens::with_keys`])
    /// between runs. `game` is the id of [`App::saves`]; the file is `keys.txt` beside its `saves` folder. It
    /// is read when the run starts and written after each change. A damaged file is said on stderr and the
    /// game keeps its own keys. The keys of [`App::save_key`] and [`App::load_key`] cannot be chosen.
    /// Networked runs remember too; a `--screenshot` run neither reads nor writes.
    pub fn remember_keys(mut self, game: &str, screens: &Screens) -> Self {
        self.keys_place = Some((screens.clone(), Place::Game(game.to_string())));
        self
    }

    /// [`App::remember_keys`] with an explicit file instead of the one in the per-user data folder.
    pub fn remember_keys_file(mut self, path: impl Into<PathBuf>, screens: &Screens) -> Self {
        self.keys_place = Some((screens.clone(), Place::File(path.into())));
        self
    }

    /// Keeps the speed and the flip of up and down that the player chose for the mouse, and for the right stick if
    /// the screen has it ([`Screens::with_mouse`] of `screens`), for the next run, in `mouse.txt` beside the `saves` folder of `game` (the id of [`App::saves`]).
    /// A file that is damaged or of another version is said once on stderr, and the game starts with its own
    /// speed. Networked runs remember too; a `--screenshot` run neither reads nor writes.
    pub fn remember_mouse(mut self, game: &str, screens: &Screens) -> Self {
        self.mouse_place = Some((screens.clone(), Place::Game(game.to_string())));
        self
    }

    /// [`App::remember_mouse`] with an explicit file instead of the one in the per-user data folder.
    pub fn remember_mouse_file(mut self, path: impl Into<PathBuf>, screens: &Screens) -> Self {
        self.mouse_place = Some((screens.clone(), Place::File(path.into())));
        self
    }

    /// `key` switches between the window and the whole screen (without a border, at the resolution of the
    /// desktop): `fullscreen_key(KeyCode::F11)`. The game does not see this key, a save or load key on it does
    /// nothing, and with [`App::remember_keys`] a player cannot choose it for something else. Escape cannot be it.
    pub fn fullscreen_key(mut self, key: KeyCode) -> Self {
        self.fullscreen_key = Some(key);
        self
    }

    /// Opens the game on the whole screen, unless the player chose the window ([`App::remember_window`]).
    /// Give the player a way back with [`App::fullscreen_key`] or [`Screens::with_graphics`]. A `--screenshot` run stays in a window.
    pub fn fullscreen(mut self) -> Self {
        self.fullscreen = true;
        self
    }

    /// How much work the pictures of a 3D game take when it starts; [`Quality::High`] without this. The choice of
    /// the player ([`App::quality_key`], [`Screens::with_graphics`]) and `--quality` win over it. The simulation does not depend on it.
    pub fn quality(mut self, quality: Quality) -> Self {
        self.quality = quality;
        self
    }

    /// `key` makes the pictures of a 3D game one level simpler, and after the lowest the best again:
    /// `quality_key(KeyCode::F10)`. Like [`App::fullscreen_key`] the game does not see it. A view can tell the
    /// player the level: [`ViewContext::quality_notice`](crate::ViewContext::quality_notice).
    pub fn quality_key(mut self, key: KeyCode) -> Self {
        self.quality_key = Some(key);
        self
    }

    /// Keeps what the player chose with [`App::fullscreen_key`], [`App::quality_key`] and [`Screens::with_graphics`] (vertical sync and the frame limit too), the size of the window that
    /// the player resized and whether it was maximized for the next run (`--size`, `--quality`, `--no-vsync` and `--fps-limit` win over it), in `window.txt` beside the
    /// `saves` folder of `game` (the id of [`App::saves`]). A damaged file is said once on stderr and not used.
    /// Networked runs remember too; a `--screenshot` run neither reads nor writes.
    pub fn remember_window(mut self, game: &str) -> Self {
        self.window_place = Some(Place::Game(game.to_string()));
        self
    }

    /// [`App::remember_window`] with an explicit file instead of the one in the per-user data folder.
    pub fn remember_window_file(mut self, path: impl Into<PathBuf>) -> Self {
        self.window_place = Some(Place::File(path.into()));
        self
    }

    /// Writes why a run died into a text file that the player can send you: a panic in any thread, with a
    /// backtrace, or the error that [`App::run`] returns. The file is `crash.txt` beside the `saves` folder of `game`
    /// (the id of [`App::saves`]); the report before it stays in `crash-old.txt`. `version` is what you call this
    /// build, best `env!("CARGO_PKG_VERSION")`. The message that the player sees names the file. Nothing is sent
    /// anywhere. The message of an error can hold a path, and with it the name of the player's account.
    ///
    /// The game that was played goes beside it as `crash.orrp`, for `--replay` and
    /// [`RulesTest::from_recording`](crate::RulesTest::from_recording): the first frame and what every player did, also
    /// of a networked game. The one before it stays in `crash-old.orrp`. A run with `--erp` leaves none.
    ///
    /// Runs with `--ticks`, `--screenshot` or `--replay` write nothing. A death without a panic (a stack overflow, a
    /// crash in the graphics driver, a killed process) leaves no report.
    pub fn crash_report(mut self, game: &str, version: &str) -> Self {
        self.crash_place = Some((Place::Game(game.to_string()), version.to_string()));
        self
    }

    /// Holds the mouse pointer in the window and hides it while `wanted` returns `true` (it is asked every
    /// frame), for a game where moving the mouse turns the view: `|| true`, or with game screens
    /// `move || screens.is_playing()`, so that a pause gives the pointer back for the menu. The input function
    /// then reads [`InputContext::mouse_motion`], best through [`crate::MouseLook`]. The pointer is free while
    /// another window has the focus. A `--screenshot` run never holds it.
    pub fn capture_pointer(mut self, wanted: impl Fn() -> bool + 'static) -> Self {
        self.capture = Some(Box::new(wanted));
        self
    }

    /// Stops the clock of the game while `paused` returns `true` (it is asked every frame): no tick runs and the
    /// picture stands still, while the input function, the views and the game screens go on. With game screens it
    /// is `move || screens.is_paused()`. Without this a pause only takes the controls away, and enemies and timers
    /// go on.
    ///
    /// The simulation does not see the stop: the ticks after it follow the ones before it, so a replay and the
    /// checksums are those of a run without a pause. A command that a view sends while it is paused waits for the
    /// next tick. The effects and the speech that play stand still too and go on after the pause; the music goes on
    /// (see [`crate::Audio::set_bus_paused`]), and a sound that starts in the pause is heard. A `--host` or
    /// `--connect` run and a run with `--ticks` do not stop: other players are in the game, and the target tick must
    /// be reached.
    pub fn pause_when(mut self, paused: impl Fn() -> bool + 'static) -> Self {
        self.pause = Some(Box::new(paused));
        self
    }

    /// Calls `left` when the player leaves a running game: another window gets the focus, or a pad that was used
    /// is gone (unplugged, or its battery is empty). With game screens it is `move || { screens.pause(); }`,
    /// which shows the pause screen; together with [`App::pause_when`] the game then waits for the player.
    /// Coming back calls nothing: the player goes on from the pause screen.
    ///
    /// A pad that is connected but was not touched does not count. A `--host` or `--connect` run does not call
    /// it, because the game goes on for the other players there, and neither does a run with `--ticks` or
    /// `--screenshot`.
    pub fn on_leave(mut self, left: impl FnMut() + 'static) -> Self {
        self.leave = Some(Box::new(left));
        self
    }

    /// Plays the sound that `name_of` names (a sound of [`App::sound`], [`App::sound_file`] or
    /// [`App::sound_wav`]) for each event of the game: `|event| Some("pickup")`. One place does it all:
    /// a `Predicted` event starts its sound, a `Canceled` event stops it, an event that a rollback keeps
    /// sounds once, and a resync stops the sounds that were not confirmed (see [`Views::on_event_sound`]).
    /// A view then needs no sound code of its own.
    pub fn on_event_sound<S: Into<String>>(mut self, name_of: impl Fn(&G::Event) -> Option<S> + 'static) -> Self {
        self.views.on_event_sound(name_of);
        self
    }

    /// Like [`App::on_event_sound`], from the place where the event happened: a sound on the right of the picture comes
    /// from the right speaker, and one far away is quiet. `sound_of` makes a [`SoundAt`] of an event:
    /// `|hit| Some(SoundAt::flat([x, y], "hit"))`, or [`SoundAt::new`] in 3D. The ears go with the camera. A sound that
    /// plays already moves to the other side when the camera turns. A view starts one with
    /// `ctx.audio().play_placed(..)`.
    pub fn on_event_sound_at(mut self, sound_of: impl Fn(&G::Event) -> Option<SoundAt> + 'static) -> Self {
        self.views.on_event_sound_at(sound_of);
        self
    }

    /// Chooses the background music from the state of the game: `track_of` names a sound ([`App::sound_file`]), which
    /// plays in a loop, or says `None` for silence. When the name changes, the old track goes over into the new one
    /// in a second ([`App::music_fade`]); as long as it stays the same, the music goes on, also through a restart, a load and a pause.
    ///
    /// ```no_run
    /// # use orr_app::App;
    /// # fn tracks<G: orr_sim::Game<Config = ()>>(app: App<G>) -> App<G> {
    /// app.sound_file("meadow", "assets/meadow.ogg")
    ///     .sound_file("cave", "assets/cave.ogg")
    ///     .music(|frame| Some(if frame.level() == 0 { "meadow" } else { "cave" }))
    /// # }
    /// ```
    ///
    /// The music is in [`Bus::Music`] unless [`App::sound_bus`] names another bus. The frame is the verified one, so a
    /// wrong prediction never changes the music. In the start menu there is no game: [`App::menu_music`] names its
    /// track. A second call replaces the first.
    pub fn music<S: Into<String>>(mut self, track_of: impl Fn(FrameView<'_>) -> Option<S> + 'static) -> Self {
        self.views.music(track_of);
        self
    }

    /// How many seconds the music takes to go over from one track into the next ([`App::music`], [`App::menu_music`])
    /// and into silence: 1 without this, 0 changes at once, 60 at most. Music that starts out of silence is at its full
    /// volume at once.
    pub fn music_fade(mut self, seconds: f32) -> Self {
        self.views.music_fade(seconds);
        self
    }

    /// The background music of the menu of [`App::start_menu`] and of the wait for the other players: the sound `name`
    /// ([`App::sound_file`]) in a loop. The music goes over into that of the game ([`App::music`]) and back in a second
    /// ([`App::music_fade`]), and goes on without a break when both name the same sound. In a game that names none it fades out. Without this
    /// call the menu is silent. A run without the menu does not play it.
    ///
    /// ```no_run
    /// # use orr_app::{App, StartWords};
    /// # fn tracks<G: orr_sim::Game<Config = ()>>(app: App<G>) -> App<G> {
    /// app.start_menu(StartWords::default())
    ///     .sound_file("title", "assets/title.ogg")
    ///     .menu_music("title")
    /// # }
    /// ```
    pub fn menu_music(mut self, name: impl Into<String>) -> Self {
        self.views.menu_music(name.into());
        self
    }

    /// Shows a [`Burst`] (dots that fly apart and vanish) for each event of the game that `burst_of` makes one of:
    /// `|event| Some(Burst::flat([x, y], color))`. The event has to say where it happened. It works like
    /// [`App::on_event_sound`] in a networked game: a burst starts at once, and one that the prediction got wrong goes
    /// away. The bursts stand still in a pause. A view can also start one itself with [`crate::ViewContext::burst`].
    pub fn on_event_burst(mut self, burst_of: impl Fn(&G::Event) -> Option<Burst> + 'static) -> Self {
        self.views.on_event_burst(burst_of);
        self
    }

    /// Shows a [`Popup`] (a text that rises and fades) for each event of the game that `popup_of` makes one of:
    /// `|event| Some(Popup::flat([x, y], color, format!("+{}", event.value)))`. It follows the prediction and the pause
    /// like [`App::on_event_burst`]. A view can also start one itself with [`crate::ViewContext::popup`].
    pub fn on_event_popup(mut self, popup_of: impl Fn(&G::Event) -> Option<Popup> + 'static) -> Self {
        self.views.on_event_popup(popup_of);
        self
    }

    /// Shakes the picture with the [`Shake`] that `shake_of` makes of an event of the game:
    /// `|hit| Some(Shake::new(0.3))`. It follows the prediction and the pause like [`App::on_event_burst`]. A view can also
    /// start one itself with [`crate::ViewContext::shake`], for example when only one of the players should see it.
    pub fn on_event_shake(mut self, shake_of: impl Fn(&G::Event) -> Option<Shake> + 'static) -> Self {
        self.views.on_event_shake(shake_of);
        self
    }

    /// Lays the [`Flash`] that `flash_of` makes of an event of the game over the world, a color that fades:
    /// `|hit| Some(Flash::new([0.9, 0.1, 0.1, 0.35]))`. An event that a rule sends when it enters the next level can show
    /// that level out of the dark. It follows the prediction and the pause like [`App::on_event_burst`]. A view can also
    /// start one itself with [`crate::ViewContext::flash`].
    pub fn on_event_flash(mut self, flash_of: impl Fn(&G::Event) -> Option<Flash> + 'static) -> Self {
        self.views.on_event_flash(flash_of);
        self
    }

    /// Gives an offline run save slots for `game`, a stable id of 1 to 64 letters, digits, `-` or `_`
    /// (it names the folder: `%LOCALAPPDATA%\orrery\games\<game>\saves` on Windows, see
    /// [`SaveStore::default_dir`]), and `version`, a number of yours that you raise when old saves no longer fit
    /// the game. Views save and load through `ctx.save_game(slot, label)` and `ctx.load_game(slot)`;
    /// [`App::save_key`], [`App::load_key`] and [`App::checkpoint_on`] do it without view code. A save is the
    /// verified frame of the simulation; a load starts a new offline session from it (the checksum is the saved one).
    /// A `--host` or `--connect` run has no slots: networked games do not load saves.
    pub fn saves(mut self, game: &str, version: u32) -> Self {
        self.saves = Some(SaveSetup { game: game.to_string(), version, folder: None });
        self
    }

    /// The same save slots in `folder` instead of the per-user data folder. Call it after [`App::saves`].
    pub fn save_folder(mut self, folder: impl Into<PathBuf>) -> Self {
        if let Some(setup) = &mut self.saves {
            setup.folder = Some(folder.into());
        }
        self
    }

    /// Lets saves of the game version before (`step` says which) load in this one: call it once for every
    /// version from the oldest that should still load up to the one before the version of [`App::saves`].
    /// Without it a save of another version is refused. The run stops at the start when the steps have a gap.
    /// The file of an old save is not changed; the next save is written in the current version.
    pub fn migrate_saves(mut self, step: SaveMigration) -> Self {
        self.migrations.push(step);
        self
    }

    /// Pressing `key` saves the verified frame into `slot` (needs [`App::saves`]; the result is
    /// `ctx.save_notice()`). A key that is held does not repeat the save.
    pub fn save_key(mut self, key: KeyCode, slot: &str) -> Self {
        self.hotkeys.push((key, Hot::Save(slot.to_string())));
        self
    }

    /// Pressing `key` continues from the save in `slot` (needs [`App::saves`]).
    pub fn load_key(mut self, key: KeyCode, slot: &str) -> Self {
        self.hotkeys.push((key, Hot::Load(slot.to_string())));
        self
    }

    /// A checkpoint: whenever a verified event gets `Some(label)` from `label_of`, the run saves into
    /// `slot` (needs [`App::saves`]). A game that wants a checkpoint emits an event and names it here.
    pub fn checkpoint_on(mut self, slot: &str, label_of: impl Fn(&G::Event) -> Option<String> + 'static) -> Self {
        self.views.checkpoint_on(slot, label_of);
        self
    }

    /// Saves into `slot` after every `every` of game time, and once more when the run ends, so that a player who
    /// closes the window or whose computer stops loses little (needs [`App::saves`]). `label` is asked every
    /// frame: the text for the save list while there is a game to keep, `None` on a title or result screen. With
    /// game screens: `move || (screens.is_playing() || screens.is_paused()).then(|| "AUTOSAVE".to_string())`.
    /// The pause belongs to it: a `None` ends the game that is kept, and the next `Some` starts the time again.
    ///
    /// Give it a slot of its own: it replaces what is there without a question. A game that was just started
    /// replaces the older one only after the first `every`, not when the window is closed before that. The file
    /// is written on another thread, and only a failure becomes a `ctx.save_notice()`. A run with `--host`,
    /// `--connect`, `--ticks` or `--screenshot` does not autosave.
    pub fn autosave(mut self, slot: &str, every: Duration, label: impl Fn() -> Option<String> + 'static) -> Self {
        self.autosave = Some((slot.to_string(), every, Box::new(label)));
        self
    }

    /// Keeps the last `count` saves of [`App::autosave`] instead of one, so that a player can go back to before
    /// a mistake. The newest is always in the slot of `autosave`; the older ones move on to `<slot>-2`,
    /// `<slot>-3` and so on, which the list that loads shows. Do not use those names for other saves. A smaller
    /// `count` in a later version of the game leaves the files beyond it as they are.
    pub fn keep_autosaves(mut self, count: usize) -> Self {
        self.keep_autosaves = count;
        self
    }

    /// The words that a `--host` or `--connect` window shows until its game starts. The window opens at once: it says
    /// that it connects or waits for the other players, and where they connect to. A join that failed is said
    /// there too, until the player closes the window. A run with `--ticks` or `--screenshot` ends with an error instead.
    pub fn join_words(mut self, words: JoinWords) -> Self {
        self.join_words = words;
        self
    }

    /// Opens the window with a menu before the game: play on this computer, host a network game, or join one: the
    /// menu lists the games of the local network, and the player can type the address of a host. So a player needs no command line for what `--host` and `--connect` do. A hosted game
    /// listens on port 7777 of every network of the computer. Escape goes back to the menu, from the wait for the other
    /// players and from the game ([`ViewContext::open_start_menu`](crate::ViewContext::open_start_menu) does the same in
    /// a view); in the menu it closes the window. Every game begins from the first frame, but the views and the game
    /// screens stay: put them in line in [`SceneView::on_load`]. A run with `--host`, `--connect`, `--erp`,
    /// `--ticks` or `--screenshot` has no menu.
    pub fn start_menu(mut self, words: StartWords) -> Self
    where
        G::Config: Clone,
    {
        self.start_words = Some(words);
        self.copy_config = Some(G::Config::clone);
        self
    }

    /// Remembers the last game that this computer joined from the menu of [`App::start_menu`]: the menu then offers the
    /// address of its host again, and a row that takes back the seat of a player who lost the connection or closed the
    /// window. `game` is the id of [`App::saves`]; the file is `join.txt` beside its `saves` folder.
    pub fn remember_join(mut self, game: &str) -> Self {
        self.join_place = Some(Place::Game(game.to_string()));
        self
    }

    /// [`App::remember_join`] with an explicit file instead of the one in the per-user data folder.
    pub fn remember_join_file(mut self, path: impl Into<PathBuf>) -> Self {
        self.join_place = Some(Place::File(path.into()));
        self
    }

    /// Reads the command line (see `--help`) and runs until the window closes,
    /// Escape is pressed, or the requested screenshot is saved.
    pub fn run(self) -> Result<(), Error> {
        #[cfg(any(windows, target_os = "linux"))]
        crate::console::attach();
        let ran = self.run_command_line();
        #[cfg(any(windows, target_os = "linux"))]
        if let Err(error) = &ran {
            crate::console::report(&format!("{error}{}", crate::crash::note()));
        }
        ran
    }

    fn run_command_line(mut self) -> Result<(), Error> {
        let args = Args::from_env()?;
        if args.help {
            println!("{USAGE}");
            return Ok(());
        }
        if let Some((place, version)) = self.crash_place.take().filter(|_| args.ticks.is_none() && args.screenshot.is_none() && args.replay.is_none()) {
            crate::crash::install(place, &version).map_err(|e| Error(format!("crash reports: {e}")))?;
        }
        let ran = self.run_window(args);
        if let Err(error) = &ran {
            crate::crash::error(&error.to_string());
        }
        ran
    }

    /// The font of the run (see [`App::font`]); `None` for the bitmap font.
    fn resolve_font(&mut self) -> Result<Option<FontHandle>, Error> {
        match std::mem::replace(&mut self.font, FontChoice::System) {
            FontChoice::Bitmap => Ok(None),
            FontChoice::Bytes(name, bytes) => Font::from_bytes(&name, bytes).map(|f| Some(FontHandle::new(f))).map_err(|e| Error(e.to_string())),
            FontChoice::File(path) => Font::from_file(&path).map(|f| Some(FontHandle::new(f))).map_err(|e| Error(e.to_string())),
            FontChoice::System => {
                let font = system_font();
                if font.is_none() {
                    let tried: Vec<String> = system_font_candidates().iter().map(|p| p.display().to_string()).collect();
                    eprintln!("overlay text: no system font was found ({}); drawing with the 5x7 bitmap font (ASCII only). Give a font with App::font or App::font_file", tried.join(", "));
                }
                Ok(font)
            }
        }
    }

    /// Reads the sound files and registers their clips. The first file that fails stops the run.
    fn resolve_sounds(&mut self) -> Result<(), Error> {
        for (name, source) in std::mem::take(&mut self.sound_files) {
            let (bytes, origin) = match source {
                SoundSource::Bytes(bytes) => (bytes, "embedded bytes".to_string()),
                SoundSource::File(path) => {
                    let origin = path.display().to_string();
                    let file = std::fs::File::open(&path).map_err(|e| Error(format!("sound {name:?}: cannot open {origin}: {e}")))?;
                    let mut bytes = Vec::new();
                    file.take(MAX_WAV_BYTES as u64 + 1).read_to_end(&mut bytes).map_err(|e| Error(format!("sound {name:?}: cannot read {origin}: {e}")))?;
                    (bytes, origin)
                }
            };
            let clip = if is_ogg(&bytes) {
                clip_from_ogg(&bytes).map_err(|e| e.to_string())
            } else if bytes.starts_with(b"RIFF") {
                clip_from_wav(&bytes).map_err(|e| e.to_string())
            } else {
                Err("not a WAV or Ogg Vorbis file (other formats are not supported)".to_string())
            };
            let clip = clip.map_err(|e| Error(format!("sound {name:?} ({origin}): {e}")))?;
            self.views.sound(&name, clip);
        }
        Ok(())
    }

    /// The remembered volumes (see [`App::remember_audio`]). A screenshot does not depend on them.
    fn resolve_audio(&mut self, screenshot: bool) -> Result<(), Error> {
        match self.audio_place.take() {
            Some(place) if !screenshot => self.views.remember_audio_in(place).map_err(|e| Error(format!("remembered volumes: {e}"))),
            _ => Ok(()),
        }
    }

    /// The save slots of an offline run (see [`App::saves`]). Errors name what is wrong.
    fn resolve_saves(&mut self, views: &mut Views<G>, parts: &Parts<G>) -> Result<(), Error> {
        if let Some(setup) = self.saves.take() {
            let store = match setup.folder {
                Some(folder) => SaveStore::at(folder, &setup.game, setup.version),
                None => SaveStore::new(&setup.game, setup.version),
            }
            .and_then(|store| store.with_migrations(std::mem::take(&mut self.migrations)))
            .map_err(|e| Error(format!("save slots: {e}")))?;
            self.save_store = Some(store);
        }
        if let Some(store) = &self.save_store {
            views.enable_saves(store.clone(), parts.players, parts.tick_rate);
        }
        Ok(())
    }

    fn build_bridge(&mut self) -> Result<Offline<G>, Error> {
        self.check_player_data()?;
        let players = self.players.max(self.local_players);
        let cfg = PlayConfig::new(players, self.seed, self.tick_rate);
        let session = match self.scene_source()? {
            Some(source) => session_from_scene::<G>(cfg, &source)?,
            None => PlaySession::<G>::new(cfg, self.next_config()?),
        };
        // Offline, the app is the "server": it announces every player in tick 1.
        let parts = Parts {
            first: session.simulation().frame().clone(),
            player_data: self.player_data.clone(),
            players,
            local_players: self.local_players,
            seed: self.seed,
            tick_rate: self.tick_rate,
            bot: self.bot.clone(),
        };
        let bridge = parts.bridge(session, Some(parts.player_data.clone()));
        self.parts = Some(parts);
        Ok(bridge)
    }

    /// `--replay`: the recorded game. It has its own first frame, seed and players; only who sits at this screen
    /// comes from the app, and of a networked game even that.
    fn build_replay(&mut self, path: &Path) -> Result<Offline<G>, Error> {
        let session = recording::open::<G>(path, self.next_config()?)?;
        let host = match session.recorded_seat() {
            Some(seat) => PlayHost::new(session, seat),
            None => PlayHost::new(session, LOCAL_SLOT).with_extra_local_slots((1..self.local_players).map(PlayerSlot)),
        };
        Ok(InProc::new(host, BridgeConfig::default()))
    }

    /// The config of the next game. Only a run with a start menu can have more than one.
    fn next_config(&mut self) -> Result<G::Config, Error> {
        let config = match self.copy_config {
            Some(copy) => self.config.as_ref().map(copy),
            None => self.config.take(),
        };
        config.ok_or_else(|| Error("the app was already run".to_string()))
    }

    /// The files of [`App::scene`] and [`App::levels`].
    fn scene_source(&self) -> Result<Option<SceneSource>, Error> {
        match &self.scene {
            Some(source) => Ok(Some(SceneSource { levels: self.levels.clone(), ..source.clone() })),
            None if self.levels.is_empty() => Ok(None),
            None => Err(Error("`App::levels` needs the first level: call .scene(path, types) too".to_string())),
        }
    }

    /// The build hash of the games that this window can join.
    fn build_hash(&self) -> Result<u64, Error> {
        let scene = self.scene_source()?.as_ref().map(NetScene::load::<G>).transpose()?;
        Ok(net::build_hash::<G>(scene.as_ref()))
    }

    /// The start data must fit a `Hello`, also offline, so that a game runs the same way in both modes.
    fn check_player_data(&self) -> Result<(), Error> {
        let (len, max) = (self.player_data.len(), orr_proto::MAX_PLAYER_DATA);
        if len > max {
            return Err(Error(format!("the player data is {len} bytes, more than the {max} bytes a server takes")));
        }
        Ok(())
    }

    /// What a networked run needs from the builder: the number of players the room waits for
    /// (every window plays one slot, so the larger of `players` and `local_players`), the
    /// config of the game, and its scene file.
    fn net_parts(&mut self) -> Result<(u8, G::Config, Option<NetScene>), Error> {
        self.check_player_data()?;
        let scene = self.scene_source()?.as_ref().map(NetScene::load::<G>).transpose()?;
        let config = self.next_config()?;
        Ok((self.players.max(self.local_players), config, scene))
    }

    /// `--host`: a relay server in this process, and a client of it for this window (slot 0).
    fn build_hosted(&mut self, bind: std::net::SocketAddr, tape: Option<Tape<G>>, steps: Option<Arc<StepTimes>>) -> Result<(Driver<G>, Hosted), Error> {
        let (players, config, scene) = self.net_parts()?;
        let room = net::room_config::<G>(players, self.tick_rate, self.seed, scene.as_ref());
        // The tokens of an earlier game on this address must not name a seat of this one.
        let server = Hosted::start(bind, room, RandomState::new().hash_one(bind))?;
        eprintln!("hosting {players} players on {} (other windows: --connect {})", server.addr(), server.client_address());
        let join = Join { addr: server.client_address(), slot: Some(0), token: 0, player_data: self.player_data.clone() };
        let lobby = Lobby::start(join, Some(server.addr()), config, scene, tape, steps, self.join_words.clone())?;
        Ok((Driver::Joining(Box::new(lobby)), server))
    }

    /// `--connect`: this window is a client of the server at `addr`.
    fn build_joined(&mut self, addr: String, slot: Option<u8>, token: u64, tape: Option<Tape<G>>, steps: Option<Arc<StepTimes>>) -> Result<Driver<G>, Error> {
        let (_, config, scene) = self.net_parts()?;
        let join = Join { addr, slot, token, player_data: self.player_data.clone() };
        Ok(Driver::Joining(Box::new(Lobby::start(join, None, config, scene, tape, steps, self.join_words.clone())?)))
    }

    /// `--erp`: the game runs in a host that tools can reach, and this window is its view.
    #[cfg(feature = "erp")]
    pub(crate) fn build_tools(&mut self, args: &Args) -> Result<crate::erp::Tools<G>, Error> {
        self.check_player_data()?;
        let Some(bind) = args.erp_address()? else { return Err(Error("no --erp address".to_string())) };
        let scene = self.scene_source()?.ok_or_else(|| Error("--erp needs a level file: build the game with .scene(path, types)".to_string()))?;
        if self.bot.take().is_some() {
            eprintln!("tools: the bot does not run with --erp; its players get no input");
        }
        let setup = crate::erp::Setup {
            bind,
            tokens: args.erp_tokens.clone(),
            scene,
            players: self.players.max(self.local_players),
            local_players: self.local_players,
            seed: self.seed,
            tick_rate: self.tick_rate,
            player_data: std::mem::take(&mut self.player_data),
        };
        let tools = crate::erp::Tools::start(setup)?;
        eprintln!("tools: serving ERP on {} (try: orr --erp {} status)", tools.url(), tools.url());
        if !args.erp_tokens.is_empty() && !bind.ip().is_loopback() {
            eprintln!("tools: other computers can reach this address, and the connection is not encrypted");
        }
        Ok(tools)
    }

    #[cfg(feature = "erp")]
    fn tool_driver(&mut self, args: &Args) -> Result<Driver<G>, Error> {
        Ok(Driver::Tools(Box::new(self.build_tools(args)?)))
    }

    #[cfg(not(feature = "erp"))]
    fn tool_driver(&mut self, _args: &Args) -> Result<Driver<G>, Error> {
        Err(Error("this build of the game has no tool host; build it with `--features orr_app/erp`".to_string()))
    }

    /// The remembered keys (see [`App::remember_keys`]). A screenshot does not depend on them.
    fn resolve_keys(&mut self, screenshot: bool) -> Result<(), Error> {
        match self.keys_place.take() {
            Some((screens, place)) if !screenshot => {
                let taken = self.hotkeys.iter().map(|(key, _)| *key).chain(self.fullscreen_key).chain(self.quality_key).collect();
                screens.remember_keys_in(place, taken).map_err(|e| Error(format!("remembered keys: {e}")))
            }
            _ => Ok(()),
        }
    }

    /// The remembered mouse settings (see [`App::remember_mouse`]). A screenshot does not depend on them.
    fn resolve_mouse(&mut self, screenshot: bool) -> Result<(), Error> {
        match self.mouse_place.take() {
            Some((screens, place)) if !screenshot => screens.remember_mouse_in(place).map_err(|e| Error(format!("remembered mouse settings: {e}"))),
            _ => Ok(()),
        }
    }

    /// Window or whole screen (see [`App::fullscreen_key`]). A screenshot is always made in a window.
    fn resolve_window(&mut self, args: &Args) -> Result<WindowMode, Error> {
        let vsync = (!args.vsync).then_some(false);
        if args.screenshot.is_some() {
            return Ok(WindowMode::default().with_quality(None, self.quality, args.quality).with_vsync(vsync).with_limit(args.fps_limit));
        }
        let mut mode = WindowMode::new(self.fullscreen_key, self.fullscreen, args.size_given).with_quality(self.quality_key, self.quality, args.quality).with_vsync(vsync).with_limit(args.fps_limit);
        if let Some(place) = self.window_place.take() {
            mode.remember(place).map_err(|e| Error(format!("remembered window settings: {e}")))?;
        }
        Ok(mode)
    }

    /// The menu before the game (see [`App::start_menu`]); `None` when the command line says what to run.
    fn resolve_menu(&mut self, args: &Args, mode: &RunMode) -> Result<Option<StartMenu>, Error> {
        let Some(words) = self.start_words.take().filter(|_| is_played(args, *mode != RunMode::Offline) && args.erp.is_none()) else {
            return Ok(None);
        };
        let file = match self.join_place.take() {
            Some(place) => PlayerFile::locate(place, "join.txt", "last network game").map_err(|e| Error(format!("remembered network game: {e}")))?,
            None => None,
        };
        let menu = StartMenu::new(words, &self.title, file);
        self.join_words.hint = menu.back_hint().to_string();
        Ok(Some(menu))
    }

    fn run_window(self, args: Args) -> Result<(), Error> {
        let mut runner = self.into_runner(args)?;
        let event_loop = EventLoop::new().map_err(|e| Error(format!("event loop: {e}")))?;
        event_loop.set_control_flow(ControlFlow::Poll);
        // A game that dies in a tick has that tick in its recording, so the replay dies there too.
        let ran = catch_unwind(AssertUnwindSafe(|| event_loop.run_app(&mut runner)));
        let recorded = runner.keep_recording();
        runner.keep_crashed_game(!matches!(ran, Ok(Ok(()))) || runner.error.is_some());
        let ran = ran.unwrap_or_else(|panic| resume_unwind(panic)).map_err(|e| Error(format!("run: {e}")));
        runner.bridge.warn_unsaved();
        if let Some(summary) = runner.times.as_mut().and_then(Times::summary) {
            eprint!("times of this run (average, and the slowest one):\n{}", times::columns(&summary));
        }
        runner.views.store_audio();
        if let Err(error) = runner.views.finish_autosave() {
            eprintln!("the last autosave was not written: {error}");
        }
        ran?;
        recorded?;
        runner.error.map_or(Ok(()), |e| Err(Error(e)))
    }

    /// Everything of the run but its window.
    fn into_runner(mut self, args: Args) -> Result<Runner<G>, Error> {
        let images = Images::read(std::mem::take(&mut self.images), !self.pixel_art).map_err(Error)?;
        let display = match (self.view.take(), self.view3.take()) {
            (Some(view), None) => Display::D2(Box::new(Display2::new(view, images))),
            (None, Some(view)) => Display::D3(Box::new(Display3::new(view, images))),
            (None, None) => return Err(Error("no view: call .view(..) for 2D or .view3d(..) for 3D before .run()".to_string())),
            (Some(_), Some(_)) => return Err(Error("both .view(..) and .view3d(..) are set: a run draws in 2D or in 3D, not both".to_string())),
        };
        let input = self.input.take().ok_or_else(|| Error("no input: call .input(..) before .run()".to_string()))?;
        let font = self.resolve_font()?;
        self.views.set_font(font);
        self.resolve_sounds()?;
        self.resolve_audio(args.screenshot.is_some())?;
        self.resolve_keys(args.screenshot.is_some())?;
        self.resolve_mouse(args.screenshot.is_some())?;
        let window_mode = self.resolve_window(&args)?;
        let icon = self.icon.take().map(|path| crate::icon::read(&path)).transpose().map_err(Error)?;
        let mode = args.mode()?;
        if let Some(path) = &args.record {
            recording::check_target(path)?;
        }
        let menu = self.resolve_menu(&args, &mode)?;
        let mut keys = InputContext::default();
        for (slot, device) in &self.devices {
            keys.assign(*slot, *device);
        }
        let capture = Capture::new(self.capture.take().filter(|_| args.screenshot.is_none()));
        let mut views = std::mem::take(&mut self.views);
        if args.screenshot.is_some() {
            views.mute_sound();
        } else {
            views.use_sound_device();
        }
        let mut runner = Runner {
            bridge: Driver::Choosing,
            display,
            local: LocalInput::new(input, Vec::new()),
            keys,
            #[cfg(feature = "gamepad")]
            pads: crate::gamepad::Pads::open(),
            pacer: Pacer::new(&args),
            times: args.times.then(Times::new),
            args,
            title: std::mem::take(&mut self.title),
            icon,
            window: None,
            clipboard: Clipboard::default(),
            window_mode,
            frame_clock: FrameClock::default(),
            epoch: None,
            views,
            parts: None,
            hotkeys: Vec::new(),
            hot: Vec::new(),
            capture,
            pause: self.pause.take(),
            told_paused: false,
            leave: None,
            focus: Focus::default(),
            wheel_echo: WheelEcho::default(),
            last_frame: Instant::now(),
            error: None,
            app: self,
            joining_at: None,
            menu,
            replay: ReplayWatch::default(),
            winds: Vec::new(),
            tape: None,
            server: None,
        };
        if runner.menu.is_some() {
            runner.views.allow_menu();
        } else {
            let (slot, token) = (runner.args.slot, runner.args.token);
            runner.enter(mode, slot, token)?;
        }
        Ok(runner)
    }
}

/// The scene file and the types that read it, checked against the types of `G`.
pub(crate) fn read_scene<G: Game>(source: &SceneSource) -> Result<(Scene, TypeRegistry), Error> {
    let text = std::fs::read_to_string(&source.path).map_err(|e| Error(format!("read {}: {e}", source.path.display())))?;
    parse_scene::<G>(&text, &source.path.display().to_string(), source.register)
}

/// Like [`read_scene`], for the text of a scene. An error in the text starts with `name`.
pub(crate) fn parse_scene<G: Game>(text: &str, name: &str, register: fn(&mut TypeRegistry)) -> Result<(Scene, TypeRegistry), Error> {
    let mut types = TypeRegistry::new();
    register(&mut types);
    let mismatch = types.check_against(&Simulation::<G>::build_registry());
    if !mismatch.is_empty() {
        return Err(Error(format!("the registered types do not match the game: {mismatch:?}")));
    }
    let scene = Scene::parse(text, &types).map_err(|e| Error(format!("{name}: {e}")))?;
    Ok((scene, types))
}

/// The levels that the rules can enter, `scene` as the first. Empty for a game that does not register levels.
pub(crate) fn read_levels<G: Game>(source: &SceneSource, scene: &Scene, types: &TypeRegistry) -> Result<Vec<Level>, Error> {
    let registry = Simulation::<G>::build_registry();
    if !level::is_registered(&Frame::new(registry.clone())) {
        return if source.levels.is_empty() { Ok(Vec::new()) } else { Err(Error(level::LevelError::NotRegistered.to_string())) };
    }
    let baked = |path: &Path, scene: &Scene| scene.bake_level(types, &registry).map_err(|e| Error(format!("{}: {e}", path.display())));
    let mut levels = vec![baked(&source.path, scene)?];
    for path in &source.levels {
        let (scene, _) = read_scene::<G>(&SceneSource { path: path.clone(), register: source.register, levels: Vec::new() })?;
        levels.push(baked(path, &scene)?);
    }
    Ok(levels)
}

/// Makes the first frame of a game: the entities of the first level, and the levels for the rules.
pub(crate) fn bake_start(scene: &Scene, types: &TypeRegistry, levels: &[Level], frame: &mut Frame) -> Result<SceneIndex, String> {
    let index = scene.bake(types, frame).map_err(|e| e.to_string())?;
    if !levels.is_empty() {
        level::install(frame, levels).map_err(|e| e.to_string())?;
    }
    Ok(index)
}

fn session_from_scene<G: Game>(cfg: PlayConfig, source: &SceneSource) -> Result<PlaySession<G>, Error> {
    let (scene, types) = read_scene::<G>(source)?;
    let levels = read_levels::<G>(source, &scene, &types)?;
    let mut bake_error = None;
    let session = PlaySession::<G>::from_setup(cfg, |frame| bake_error = bake_start(&scene, &types, &levels, frame).err());
    match bake_error {
        Some(e) => Err(Error(format!("{}: {e}", source.path.display()))),
        None => Ok(session),
    }
}

impl NetScene {
    /// Reads and bakes the files once, so that a broken one fails before anybody joins.
    pub(crate) fn load<G: Game>(source: &SceneSource) -> Result<Self, Error> {
        let (scene, types) = read_scene::<G>(source)?;
        let levels = read_levels::<G>(source, &scene, &types)?;
        let mut bake_error = None;
        let first = Simulation::<G>::with_setup(DEFAULT_TICK_RATE, 0, 0, |frame| bake_error = bake_start(&scene, &types, &levels, frame).err());
        if let Some(e) = bake_error {
            return Err(Error(format!("{}: {e}", source.path.display())));
        }
        Ok(NetScene {
            // The first frame is the canonical form: comments, line endings and number spellings are gone. It holds
            // all levels, so the number also tells whether the later ones are the same.
            checksum: first.checksum(),
            bake: Box::new(move |frame| {
                bake_start(&scene, &types, &levels, frame).expect("the same scene was baked a moment ago");
            }),
        })
    }
}

/// The input function and what it last sent for each local slot.
struct LocalInput<G: Game> {
    poll: InputFn<G>,
    /// The slots the bridge takes input for.
    slots: Vec<PlayerSlot>,
    /// The slot number the input function is given for each of them.
    polled: Vec<PlayerSlot>,
    sent: Vec<Option<G::Input>>,
}

impl<G: Game> LocalInput<G> {
    /// The input function gets the slots themselves.
    fn new(poll: InputFn<G>, slots: Vec<PlayerSlot>) -> Self {
        let polled = slots.clone();
        let sent = vec![None; slots.len()];
        Self { poll, slots, polled, sent }
    }

    /// The window has these seats from now on, and the input function gets the slots themselves.
    fn own(&mut self, slots: Vec<PlayerSlot>) {
        self.seated(slots);
        self.polled.clone_from(&self.slots);
    }

    /// The new bridge knows no input yet: send every input again.
    fn forget(&mut self) {
        self.sent.iter_mut().for_each(|sent| *sent = None);
    }

    /// The server gave this window its seat. It picked the slot, so the input function gets the number of the
    /// local player instead (0 for the one player of this window, which is the WASD layout).
    fn seated(&mut self, slots: Vec<PlayerSlot>) {
        self.polled = (0..slots.len()).map(|i| PlayerSlot(i as u8)).collect();
        self.sent = vec![None; slots.len()];
        self.slots = slots;
    }

    /// Polls every local slot and sends the inputs that changed.
    fn send(&mut self, keys: &InputContext, bridge: &mut dyn Bridge<G>) {
        for ((slot, polled), sent) in self.slots.iter().zip(&self.polled).zip(&mut self.sent) {
            let input = (self.poll)(keys, *polled);
            if *sent != Some(input) {
                *sent = Some(input);
                let _ = bridge.set_input(*slot, input);
            }
        }
    }
}

/// What a run draws: the 2D look or the 3D look, each with its view world, draw list and renderer.
enum Display {
    D2(Box<Display2>),
    D3(Box<Display3>),
}

struct Display2 {
    view: SharedView,
    world: ViewWorld<SharedView>,
    /// The poses of the view world, read again each frame for the entity views.
    poses: Vec<RenderItem>,
    items: Vec<RenderItem>,
    list: RenderList,
    images: Images,
    camera: Camera,
    /// `camera` without the shake of the picture, for the mouse: a shake must not move the aim.
    steady: Camera,
    delay: CameraDelay<2>,
    trails: Trails,
    renderer: Option<WindowRenderer<Wgpu>>,
    /// Draws the text of the overlay over the picture; made with the renderer.
    text: Option<TextPass>,
}

impl Display2 {
    fn new(view: Rc<dyn View2D>, images: Images) -> Self {
        let view = SharedView(view);
        Self {
            world: ViewWorld::new(view.clone(), ViewConfig::default()),
            view,
            poses: Vec::new(),
            items: Vec::new(),
            list: RenderList::new(),
            images,
            camera: Camera::new([0.0, 0.0], 1.0),
            steady: Camera::new([0.0, 0.0], 1.0),
            delay: CameraDelay::default(),
            trails: Trails::default(),
            renderer: None,
            text: None,
        }
    }
}

struct Display3 {
    view: SharedView3,
    world: ViewWorld3<SharedView3>,
    poses: Vec<RenderItem3>,
    items: Vec<RenderItem3>,
    list: RenderList3D,
    /// The models of the view assets that the entities of the last drawn frame ask for.
    models: Vec<ModelDraw>,
    /// Draws shapes and models together; made when the first model is drawn.
    scene: Option<ModelScene>,
    scene_failed: bool,
    camera: Option<Camera3D>,
    /// See [`Display2::steady`].
    steady: Option<Camera3D>,
    delay: CameraDelay<3>,
    trails: Trails,
    renderer: Option<WindowRenderer3D<Wgpu>>,
    images: Images,
    /// Which of the images `renderer` has for its shapes.
    shape_images: ShapeImages,
    text: Option<TextPass>,
}

impl Display3 {
    fn new(view: Rc<dyn View3D>, images: Images) -> Self {
        let view = SharedView3(view);
        Self {
            world: ViewWorld3::new(view.clone(), ViewConfig::default()),
            view,
            poses: Vec::new(),
            items: Vec::new(),
            list: RenderList3D::new(),
            models: Vec::new(),
            scene: None,
            scene_failed: false,
            camera: None,
            steady: None,
            delay: CameraDelay::default(),
            trails: Trails::default(),
            renderer: None,
            images,
            shape_images: ShapeImages::default(),
            text: None,
        }
    }

    /// The scene that draws models with the shapes, made on first use. `None` when the frame has
    /// no models, or when the GPU state for them could not be made (said once on stderr).
    fn model_scene(&mut self) -> Option<&mut ModelScene> {
        if self.models.is_empty() || self.scene_failed {
            return None;
        }
        if self.scene.is_none() {
            let renderer = &self.renderer.as_ref()?.renderer;
            match ModelScene::new(renderer.rhi().clone(), renderer.format(), renderer.settings()) {
                Ok(scene) => self.scene = Some(scene),
                Err(error) => {
                    eprintln!("models are not drawn: {error}");
                    self.scene_failed = true;
                }
            }
        }
        self.scene.as_mut()
    }
}

impl Display {
    /// Creates the renderer of the look for `window`.
    fn open(&mut self, window: Arc<Window>, size: (u32, u32), vsync: bool, quality: Quality) -> Result<(), String> {
        match self {
            Display::D2(d) => {
                let mut renderer = WindowRenderer::new(window, size, vsync)?;
                d.images.upload(&mut renderer.renderer);
                d.text = Some(TextPass::new(renderer.renderer.rhi().clone(), renderer.renderer.format(), d.images.set()));
                d.renderer = Some(renderer);
            }
            Display::D3(d) => {
                let renderer = WindowRenderer3D::new(window, size, vsync, quality.settings())?;
                d.text = Some(TextPass::new(renderer.renderer.rhi().clone(), renderer.renderer.format(), d.images.set()));
                d.renderer = Some(renderer);
                d.shape_images = ShapeImages::default();
            }
        }
        Ok(())
    }

    /// Draws the next pictures in another quality. A 2D look has only one.
    fn set_quality(&mut self, quality: Quality) {
        let Display::D3(d) = self else { return };
        if let Some(window) = &mut d.renderer {
            let (rhi, format) = (window.renderer.rhi().clone(), window.renderer.format());
            window.renderer = Renderer3D::with_settings(rhi, format, quality.settings());
            d.shape_images = ShapeImages::default();
        }
        if let Some(scene) = &mut d.scene {
            scene.set_settings(quality.settings());
        }
    }

    /// `false` where the system cannot show a picture without waiting for the display.
    fn can_skip_vsync(&self) -> bool {
        match self {
            Display::D2(d) => d.renderer.as_ref().is_some_and(|r| r.can_skip_vsync()),
            Display::D3(d) => d.renderer.as_ref().is_some_and(|r| r.can_skip_vsync()),
        }
    }

    fn set_vsync(&mut self, on: bool) {
        match self {
            Display::D2(d) => d.renderer.iter_mut().for_each(|r| r.set_vsync(on)),
            Display::D3(d) => d.renderer.iter_mut().for_each(|r| r.set_vsync(on)),
        }
    }

    fn resize(&mut self, width: u32, height: u32) {
        match self {
            Display::D2(d) => d.renderer.iter_mut().for_each(|r| r.resize(width, height)),
            Display::D3(d) => d.renderer.iter_mut().for_each(|r| r.resize(width, height)),
        }
    }

    /// A jump of the timeline: the entities show their new place at once.
    fn reset(&mut self) {
        match self {
            Display::D2(d) => {
                d.world.reset();
                d.delay.reset();
                d.trails.reset();
            }
            Display::D3(d) => {
                d.world.reset();
                d.delay.reset();
                d.trails.reset();
            }
        }
    }

    /// Moves the view world `dt` seconds forward with what the bridge delivered.
    fn advance<E>(&mut self, dt: f32, update: &ViewUpdate<E>) {
        // The entity views diff the poses themselves, so nobody reads the lifecycle queue: drop it every frame.
        match self {
            Display::D2(d) => {
                d.world.update_from_bridge(dt, update);
                drop(d.world.take_lifecycle());
            }
            Display::D3(d) => {
                d.world.update_from_bridge(dt, update);
                drop(d.world.take_lifecycle());
            }
        }
        // The view world starts anew too.
        if update.resync.is_some() || update.events.iter().any(|event| matches!(event, BridgeEvent::ViewResynced(_))) {
            match self {
                Display::D2(d) => {
                    d.delay.reset();
                    d.trails.reset();
                }
                Display::D3(d) => {
                    d.delay.reset();
                    d.trails.reset();
                }
            }
        }
    }

    /// How far the next picture is after the last one: a late camera and the trails move only as long as the game does.
    fn set_game_seconds(&mut self, seconds: f32) {
        match self {
            Display::D2(d) => (d.delay.seconds, d.trails.seconds) = (seconds, seconds),
            Display::D3(d) => (d.delay.seconds, d.trails.seconds) = (seconds, seconds),
        }
    }

    /// Calls the entity views and scene views with the poses of the view world.
    fn dispatch<G: Game>(&mut self, views: &mut Views<G>, bridge: &mut dyn Bridge<G>, update: &ViewUpdate<G::Event>) {
        match self {
            Display::D2(d) => {
                d.poses.clear();
                d.world.render_items(&mut d.poses);
                views.dispatch(bridge, update, &d.poses);
            }
            Display::D3(d) => {
                d.poses.clear();
                d.world.render_items(&mut d.poses);
                views.dispatch3(bridge, update, &d.poses);
            }
        }
    }

    /// Where the camera of the last picture hears from. It does not shake with the picture.
    fn ears(&self) -> Option<Ears> {
        match self {
            Display::D2(d) => Some(Ears::of_2d(&d.steady)),
            Display::D3(d) => d.steady.as_ref().map(Ears::of_3d),
        }
    }

    /// Builds the draw list of `frame`, adds the world items of the views' `overlay` to it, draws
    /// it and then the overlay text on top. `false` when there is no renderer yet.
    fn draw(&mut self, frame: FrameView<'_>, overlay: &Overlay) -> bool {
        match self {
            Display::D2(d) => {
                let [width, height] = overlay.screen_size();
                d.steady = fill_draw_list(&d.view, &d.world, frame, &mut d.items, &mut d.list, (width as u32, height as u32), &mut d.delay, &mut d.trails, overlay.shake());
                d.camera = shaken(d.steady, overlay.shake());
                d.images.report_missing(d.list.pictures.iter().map(|p| p.picture.image).chain(overlay.image_names()));
                overlay.add_to_list(&mut d.list);
                let d = &mut **d;
                let (Some(renderer), Some(text)) = (d.renderer.as_mut(), d.text.as_mut()) else { return false };
                renderer.render_with_overlay(&d.list, &d.camera, |_, view, size| text.draw(view, size, overlay, &Eye::D2(d.camera)));
                true
            }
            Display::D3(d) => {
                let steady = fill_draw_list3(&d.view, &d.world, frame, &mut d.items, &mut d.list, &mut d.models, &mut d.delay, &mut d.trails, &mut d.images);
                let camera = shaken3(steady, overlay.shake());
                d.steady = Some(steady);
                overlay.add_to_list3(&mut d.list);
                d.camera = Some(camera);
                d.images.report_missing(overlay.image_names());
                if d.renderer.is_none() {
                    return false;
                }
                // Models and shapes go through one composed pass; a frame without models keeps the plain pass.
                let view = d.view.0.clone();
                let composed = d.model_scene().is_some();
                match view.view_assets().filter(|_| composed) {
                    Some(assets) => {
                        let d = &mut **d;
                        let (scene, renderer) = (d.scene.as_mut().expect("made above"), d.renderer.as_mut().expect("checked above"));
                        let (list, models, images) = (&d.list, &d.models, &d.images);
                        let text = d.text.as_mut().expect("made with the renderer");
                        renderer.render_with(false, |_, target, size| {
                            scene.draw(target, size, list, &camera, models, assets, images);
                            text.draw(target, size, overlay, &Eye::D3(camera));
                        });
                    }
                    None => {
                        let d = &mut **d;
                        let (renderer, text) = (d.renderer.as_mut().expect("checked above"), d.text.as_mut().expect("made with the renderer"));
                        let list = &d.list;
                        d.shape_images.prepare(&mut renderer.renderer, &d.images, list);
                        renderer.render_with(false, |renderer3, target, size| {
                            renderer3.draw(target, size, list, &camera);
                            text.draw(target, size, overlay, &Eye::D3(camera));
                        });
                    }
                }
                true
            }
        }
    }

    /// Draws only `overlay`: there is no game yet.
    fn draw_without_game(&mut self, overlay: &Overlay) {
        match self {
            Display::D2(d) => {
                let d = &mut **d;
                let (Some(renderer), Some(text)) = (d.renderer.as_mut(), d.text.as_mut()) else { return };
                renderer.render_with_overlay(&RenderList::new(), &d.camera, |_, view, size| text.draw(view, size, overlay, &Eye::D2(d.camera)));
            }
            Display::D3(d) => {
                let d = &mut **d;
                let (Some(renderer), Some(text)) = (d.renderer.as_mut(), d.text.as_mut()) else { return };
                let camera = Camera3D::perspective([0.0, 0.0, 5.0], [0.0; 3], 60.0);
                renderer.render_with(false, |renderer3, target, size| {
                    renderer3.draw(target, size, &RenderList3D::new(), &camera);
                    text.draw(target, size, overlay, &Eye::D3(camera));
                });
            }
        }
    }

    /// The camera of the last picture, for the mouse: without its shake.
    fn eye(&self) -> Option<Eye> {
        match self {
            Display::D2(d) => Some(Eye::D2(d.steady)),
            Display::D3(d) => d.steady.map(Eye::D3),
        }
    }

    /// The last drawn list and overlay, drawn again into a picture of exactly `size` pixels (RGBA8).
    fn capture(&mut self, size: (u32, u32), overlay: &Overlay) -> Option<Vec<u8>> {
        match self {
            Display::D2(d) => {
                let d = &mut **d;
                let (renderer, text) = (d.renderer.as_mut()?, d.text.as_mut()?);
                Some(render_rgba(&mut renderer.renderer, text, overlay, &d.list, &d.camera, size))
            }
            Display::D3(d) => {
                let camera = d.camera?;
                d.renderer.as_ref()?;
                let view = d.view.0.clone();
                let composed = d.model_scene().is_some();
                if let Some(assets) = view.view_assets().filter(|_| composed) {
                    let d = &mut **d;
                    let scene = d.scene.as_mut().expect("made above");
                    let text = d.text.as_mut()?;
                    return Some(scene.capture(size, &d.list, &camera, &d.models, assets, &d.images, |view, size| text.draw(view, size, overlay, &Eye::D3(camera))));
                }
                let d = &mut **d;
                let (renderer, text) = (d.renderer.as_mut()?, d.text.as_mut()?);
                d.shape_images.prepare(&mut renderer.renderer, &d.images, &d.list);
                Some(render_rgba3(&mut renderer.renderer, text, overlay, &d.list, &camera, size))
            }
        }
    }
}

struct Runner<G: Game> {
    bridge: Driver<G>,
    display: Display,
    local: LocalInput<G>,
    keys: InputContext,
    /// The controllers; their events go to `keys` before every frame.
    #[cfg(feature = "gamepad")]
    pads: crate::gamepad::Pads,
    pacer: Pacer,
    args: Args,
    title: String,
    icon: Option<Icon>,
    window: Option<Arc<Window>>,
    clipboard: Clipboard,
    window_mode: WindowMode,
    frame_clock: FrameClock,
    /// The last session and timeline epoch shown (a change means a jump, not a movement).
    epoch: Option<(u64, u64)>,
    views: Views<G>,
    /// What a load needs to start a session again; `None` in a networked run.
    parts: Option<Parts<G>>,
    hotkeys: Vec<(KeyCode, Hot)>,
    /// The hotkeys pressed since the last frame.
    hot: Vec<Hot>,
    capture: Capture,
    /// Whether the game wants to stand still (see [`App::pause_when`]).
    pause: Option<Wanted>,
    /// The last answer of `pause` that the tool host was told (`--erp`).
    told_paused: bool,
    /// What to do when the player leaves (see [`App::on_leave`]).
    leave: Option<Leave>,
    focus: Focus,
    wheel_echo: WheelEcho,
    last_frame: Instant,
    error: Option<String>,
    /// What the builder set and no run took yet: a choice in the menu starts from it.
    app: App<G>,
    /// See [`App::start_menu`]. It is shown while the bridge is [`Driver::Choosing`].
    menu: Option<StartMenu>,
    /// See [`Runner::watch_replay`].
    replay: ReplayWatch,
    /// The keys of a replay that were pressed since the last frame.
    winds: Vec<Wind>,
    /// `--times`.
    times: Option<Times>,
    /// `--record` of a networked game, and its [`App::crash_report`].
    tape: Option<Tape<G>>,
    /// The server that this window joins or joined, unless it is its own.
    joining_at: Option<String>,
    /// The relay server of `--host`. Declared last so it stops after the bridge left the room.
    server: Option<Hosted>,
}

impl<G: Game> Runner<G> {
    /// Starts the game, or its join. `slot` and `token` are for [`RunMode::Connect`]. After an error nothing
    /// changed that another choice in the menu needs.
    fn enter(&mut self, mode: RunMode, slot: Option<u8>, token: u64) -> Result<(), Error> {
        let app = &mut self.app;
        let (tools, networked) = (self.args.erp.is_some(), mode != RunMode::Offline);
        let replayed = self.args.replay.is_some();
        let tape = (networked && (self.args.record.is_some() || crate::crash::wants_game())).then(Tape::default);
        let steps = self.times.as_ref().map(Times::steps);
        self.joining_at = None;
        match mode {
            RunMode::Offline if tools => self.bridge = app.tool_driver(&self.args)?,
            RunMode::Offline => {
                let bridge = match &self.args.replay {
                    Some(path) => app.build_replay(path)?,
                    None => app.build_bridge()?,
                };
                // The recording has no tick after its last one to wait for.
                self.args.ticks = self.args.ticks.map(|tick| if replayed { tick.min(bridge.host().session().last_tick()) } else { tick });
                self.bridge = Driver::Offline(Box::new(bridge));
                if replayed && self.args.screenshot.is_none() {
                    eprintln!("{}", recording::KEYS);
                }
            }
            RunMode::Host { bind } => {
                let (bridge, server) = app.build_hosted(bind, tape.clone(), steps)?;
                (self.bridge, self.server) = (bridge, Some(server));
            }
            RunMode::Connect { addr } => {
                self.bridge = app.build_joined(addr.clone(), slot, token, tape.clone(), steps)?;
                self.joining_at = Some(addr);
            }
        }
        self.tape = tape;
        self.parts = app.parts.take();
        match &self.parts {
            Some(parts) => {
                app.resolve_saves(&mut self.views, parts)?;
                self.views.allow_restart();
            }
            None if app.saves.is_some() && tools => eprintln!("save slots: a run with --erp has none"),
            None if app.saves.is_some() && replayed => eprintln!("save slots: a replay has none"),
            None if app.saves.is_some() => eprintln!("save slots: a networked run has none (networked games do not load saves)"),
            None => {}
        }
        // A networked window has no slots until it gets its seat.
        self.local.own(self.bridge.local_slots());
        self.pacer = if networked { Pacer::new(&self.args).following_clock() } else { Pacer::new(&self.args) };
        if !networked && !tools && !replayed {
            self.hotkeys = std::mem::take(&mut app.hotkeys);
        }
        // With --erp the player leaves the window to use the tools; the game must go on.
        if is_played(&self.args, networked) && !tools {
            self.leave = app.leave.take();
            if let Some((slot, every, label)) = app.autosave.take() {
                self.views.autosave_keeping(&slot, every, app.keep_autosaves, label);
            }
        }
        Ok(())
    }

    /// Shows the menu and does what the player chose there.
    fn choosing(&mut self, event_loop: &ActiveEventLoop) {
        let Some(menu) = &mut self.menu else { return };
        if menu.wants_finder() {
            let finder = self.app.build_hash().and_then(|game| Finder::start(game).map_err(|e| Error(e.to_string())));
            menu.look_with(finder.inspect_err(|e| eprintln!("cannot look for games in the network: {e}")).ok());
        }
        let (mode, token) = match menu.frame(&self.keys) {
            Some(Choice::Here) => (RunMode::Offline, 0),
            Some(Choice::Host) => (RunMode::Host { bind: (std::net::Ipv4Addr::UNSPECIFIED, start_menu::PORT).into() }, 0),
            Some(Choice::Join { address, token }) => (RunMode::Connect { addr: address }, token),
            None => {
                let mut overlay = self.blank_overlay();
                if let Some(menu) = &mut self.menu {
                    menu.draw(&mut overlay);
                }
                return self.display.draw_without_game(&overlay);
            }
        };
        let offline = mode == RunMode::Offline;
        match self.enter(mode, None, token) {
            Ok(()) if offline => {
                // The key that chose the row is not for the game.
                self.keys.release_all();
            }
            Ok(()) => {}
            // A game that cannot start on this computer (its level is broken) is not the choice of the player.
            Err(e) if offline => {
                self.error = Some(e.0);
                event_loop.exit();
            }
            Err(e) => {
                eprintln!("could not start the network game: {e}");
                if let Some(menu) = &mut self.menu {
                    menu.failed(&e.0);
                }
            }
        }
    }

    /// Escape in the menu, or in a join or a game that began there. `false`: there is nothing to go back to.
    fn go_back(&mut self) -> bool {
        let Some(menu) = &mut self.menu else { return false };
        match self.bridge {
            Driver::Choosing => return menu.back(),
            Driver::Joining(_) => self.leave_room(),
            // The views see one more frame, and `leave_game` follows it.
            _ => return self.views.ask_menu(),
        }
        true
    }

    fn leave_room(&mut self) {
        self.bridge = Driver::Choosing;
        self.tape = None;
        // After the bridge left the room.
        self.server = None;
    }

    /// The recording of the game in this window; `None` before its first tick, and with `--erp`.
    fn played(&self) -> Option<Vec<u8>> {
        match &self.bridge {
            Driver::Offline(bridge) => recording::of(bridge.host().session()),
            Driver::Net(_) => self.tape.as_ref().and_then(Tape::save_replay),
            _ => None,
        }
    }

    /// `--record`: writes the game that is over, or that another one replaces.
    fn keep_recording(&mut self) -> Result<(), Error> {
        let Some(path) = &self.args.record else { return Ok(()) };
        if let Some(played) = self.played() {
            let file = recording::keep(&played, path)?;
            eprintln!("recording: {} (watch it with --replay)", file.display());
        }
        Ok(())
    }

    /// The same where the run goes on after a failure.
    fn keep_recording_and_go_on(&mut self) {
        if let Err(error) = self.keep_recording() {
            eprintln!("recording: {error}");
        }
        self.keep_crashed_game(false);
    }

    /// [`App::crash_report`]: writes the game in which something failed. The rules of a networked game run on another
    /// thread, so their death does not end the run. `died`: the run ends by a failure that has no report yet.
    fn keep_crashed_game(&self, died: bool) {
        if crate::crash::wants_game() && (died || crate::crash::has_failed()) {
            if let Some(played) = self.played() {
                crate::crash::keep_game(&played);
            }
        }
    }

    /// `--replay`: the title of the window shows how far it is.
    fn watch_replay(&mut self) {
        if self.args.replay.is_none() {
            return;
        }
        if let (Driver::Offline(bridge), Some(window)) = (&self.bridge, &self.window) {
            if let Some(title) = self.replay.look(bridge.host().session(), &self.title) {
                window.set_title(title);
            }
        }
    }

    /// The key of a replay that `code` is. A picture is always the one of its tick.
    fn wind_key(&self, code: KeyCode) -> Option<Wind> {
        let shortcut = [KeyCode::ControlLeft, KeyCode::ControlRight, KeyCode::SuperLeft, KeyCode::SuperRight, KeyCode::AltLeft, KeyCode::AltRight];
        let replayed = self.args.replay.is_some() && self.args.screenshot.is_none();
        Wind::of(code).filter(|_| replayed && !self.keys.any_held(&shortcut))
    }

    /// Does what the keys of a replay asked for since the last frame. `true` when they did something.
    fn wind_replay(&mut self) -> bool {
        let winds = std::mem::take(&mut self.winds);
        let Driver::Offline(bridge) = &mut self.bridge else { return false };
        // On the way to the tick of `--ticks` they would stop at a tick that nobody chose.
        if winds.is_empty() || !self.pacer.arrived(bridge.host().session().head_tick()) {
            return false;
        }
        if self.pacer.has_target() {
            // It stood still there, whatever the session says.
            self.pacer.drop_target();
            let _ = bridge.control(ControlOp::Pause);
        }
        let jumps = winds.into_iter().filter(|wind| wind.turn(bridge)).count();
        self.epoch = None;
        if jumps > 0 {
            self.views.session_replaced();
        }
        true
    }

    /// Does the player hold the replay?
    fn replay_held(&self) -> bool {
        matches!(&self.bridge, Driver::Offline(bridge) if self.args.replay.is_some() && recording::is_held(bridge.host().session()))
    }

    /// From the game to the menu. What only an offline game has goes back to the builder for the next one.
    fn leave_game(&mut self) {
        self.keep_recording_and_go_on();
        self.views.game_left();
        self.leave_room();
        self.parts = None;
        self.hot.clear();
        if self.app.hotkeys.is_empty() {
            self.app.hotkeys = std::mem::take(&mut self.hotkeys);
        }
        self.app.leave = self.leave.take().or(self.app.leave.take());
        self.told_paused = false;
        self.epoch = None;
        self.display.reset();
        if let Some(window) = &self.window {
            self.capture.release(&**window, &mut self.keys);
        }
        if let Some(menu) = &mut self.menu {
            menu.reopen(&self.keys);
        }
    }

    /// The overlay of a screen without a game.
    fn blank_overlay(&self) -> Overlay {
        let mut overlay = Overlay::default();
        overlay.set_font(self.views.overlay().font().cloned());
        overlay.set_screen_size(self.screen_size());
        overlay
    }

    fn frame(&mut self, event_loop: &ActiveEventLoop) {
        let now = Instant::now();
        let real = now - self.last_frame;
        self.last_frame = now;
        if let Some(times) = &mut self.times {
            times.picture(now, real);
        }
        self.time_rules();

        #[cfg(feature = "gamepad")]
        {
            let mut events = Vec::new();
            self.pads.poll(&mut events);
            for event in events {
                let lost = self.keys.loses_used_pad(event);
                self.keys.apply_pad(event);
                if lost {
                    self.player_left();
                }
            }
        }
        let before_game = if matches!(self.bridge, Driver::Choosing) {
            self.choosing(event_loop);
            true
        } else {
            self.joining(event_loop)
        };
        if before_game {
            if self.menu.is_some() {
                self.views.menu_shown(real.as_secs_f32());
            }
            // What is pressed on this screen is not for the game.
            self.keys.end_motion();
            self.keys.ticked();
            return;
        }
        self.keys.set_frame_seconds(real.as_secs_f32());
        self.local.send(&self.keys, &mut self.bridge);
        self.keys.end_motion();
        self.mark(Part::Views);
        let wound = self.wind_replay();

        let head = self.bridge.snapshot().map_or(0, |s| s.tick());
        // After the input function: it may just have opened or closed the pause screen.
        let wants_pause = self.pause.as_ref().is_some_and(|paused| paused()) || self.replay_held();
        let advance = self.pacer.advance(head, wants_pause);
        if wants_pause != self.told_paused && self.bridge.set_paused(wants_pause) {
            self.told_paused = wants_pause;
        }
        if let Err(e) = self.bridge.report() {
            self.error = Some(e);
            event_loop.exit();
            return;
        }
        self.views.game_paused(advance == Advance::Paused);
        match advance {
            Advance::Realtime => self.bridge.update(real),
            Advance::Steps(n) => self.bridge.step(n),
            Advance::Frozen | Advance::Paused => {}
        }
        self.watch_replay();

        // Before the snapshot: a number that is late is seen in the next frame, one that is early is not.
        let sessions = self.bridge.sessions();
        let update = self.bridge.poll_view();
        let snapshot = update.snapshot.clone();
        self.mark(Part::Game);
        if self.bridge.held_by_tools() || presses_seen(advance, head, snapshot.as_ref().map(|s| s.tick())) {
            self.keys.ticked();
        }
        if let Some(epoch) = snapshot.as_ref().map(|s| s.timeline().map(|t| (sessions, t.epoch))) {
            if epoch != self.epoch {
                self.epoch = epoch;
                self.display.reset();
                // A new session (a tool stopped and started the game) knows no input yet.
                self.local.forget();
            }
        }
        // The picture of a replay that stopped is the one of the tick in the title, not on the way to it.
        let dt = if wound { 1.0 / self.bridge.tick_rate().max(1) as f32 } else { self.pacer.view_dt(advance, real.as_secs_f32(), self.bridge.tick_rate()) };
        self.display.advance(dt, &update);
        let game_seconds = match advance {
            Advance::Steps(n) => n as f32 / self.bridge.tick_rate().max(1) as f32,
            Advance::Frozen => 0.0, // the pictures after the last tick of `--ticks` all show that tick
            Advance::Paused | Advance::Realtime => dt,
        };
        self.views.set_game_seconds(game_seconds);
        self.display.set_game_seconds(game_seconds);

        let screen = self.screen_size();
        self.views.set_screen_size(screen);
        self.views.set_frame_seconds(self.pacer.frame_dt(real.as_secs_f32(), self.bridge.tick_rate()));
        let quality = matches!(self.display, Display::D3(_)).then(|| self.window_mode.quality());
        let vsync = self.display.can_skip_vsync().then(|| self.window_mode.vsync());
        let limit = self.window.as_ref().map(|_| self.window_mode.limit());
        self.views.set_picture(Picture { fullscreen: self.on_whole_screen(), quality, vsync, limit });
        if !self.views.is_empty() {
            self.display.dispatch(&mut self.views, &mut self.bridge, &update);
        }
        if self.views.take_menu() {
            self.change_picture();
            return self.leave_game();
        }
        self.run_hotkeys();
        self.change_session();
        self.change_picture();
        // Late in the frame: the input and the views may have opened or closed a screen.
        if let Some(window) = &self.window {
            self.capture.update(&**window, &mut self.keys);
        }
        let Some(snapshot) = snapshot else { return };

        self.views.poll_audio();
        self.mark(Part::Views);
        if let Some(times) = &self.times {
            times.draw(self.views.overlay_over_the_views());
        }
        let drawn = self.display.draw(snapshot.predicted(), self.views.overlay());
        if let Some(ears) = self.display.ears() {
            self.views.hear_from(ears);
        }
        if !drawn {
            return;
        }
        if let Some(times) = &mut self.times {
            times.drawn();
        }
        self.keys.see(self.display.eye(), (screen[0] as u32, screen[1] as u32));

        if self.pacer.frame_done(snapshot.tick()) == Outcome::Capture {
            if let (Some(path), Some(rgba)) = (&self.args.screenshot, self.display.capture(self.args.size, self.views.overlay())) {
                if let Err(e) = write_png(path, self.args.size, &rgba) {
                    self.error = Some(e);
                }
            }
            event_loop.exit();
        }
    }

    /// `--times` of an offline game. In every frame, because a load, a restart and the menu make a new session.
    fn time_rules(&mut self) {
        if let (Some(times), Driver::Offline(bridge)) = (&self.times, &mut self.bridge) {
            bridge.host_mut().session_mut().set_step_observer(Some(times.steps()));
        }
    }

    /// `--times`: what the time since the last mark was for.
    fn mark(&mut self, part: Part) {
        if let Some(times) = &mut self.times {
            times.mark(part);
        }
    }

    /// Shows how far the join of a networked window is. `false` when there is a game to show.
    fn joining(&mut self, event_loop: &ActiveEventLoop) -> bool {
        let Driver::Joining(lobby) = &mut self.bridge else { return false };
        match lobby.poll() {
            Progress::Joined(joined) => {
                self.take_seat(*joined);
                return false;
            }
            // Nobody closes the window of such a run.
            Progress::Failed(reason) if self.args.ticks.is_some() || self.args.screenshot.is_some() => {
                self.error = Some(reason);
                event_loop.exit();
                return true;
            }
            Progress::Failed(reason) => eprintln!("could not join: {reason}"),
            Progress::Waiting => {}
        }
        if self.menu.as_mut().is_some_and(|menu| menu.leaves(&self.keys)) {
            self.go_back();
            return true;
        }
        let mut overlay = self.blank_overlay();
        if let Driver::Joining(lobby) = &self.bridge {
            lobby.draw(&mut overlay);
        }
        self.display.draw_without_game(&overlay);
        true
    }

    fn take_seat(&mut self, joined: Joined<G>) {
        if let (Some(addr), Some(menu)) = (&self.joining_at, &mut self.menu) {
            menu.seated(addr, joined.token);
        }
        if let Some(addr) = &self.joining_at {
            eprintln!(
                "playing as slot {} of {}. To take the seat again after closing this window: --connect {} --slot {} --token {}",
                joined.slot, joined.players, addr, joined.slot, joined.token
            );
        }
        self.bridge = Driver::Net(Box::new(joined.bridge));
        self.local.seated(self.bridge.local_slots());
    }

    fn player_left(&mut self) {
        if let Some(left) = &mut self.leave {
            left();
        }
    }

    /// Does the saves and loads that keys asked for since the last frame.
    fn run_hotkeys(&mut self) {
        for hot in std::mem::take(&mut self.hot) {
            // The result is the notice that the views can show; a failed one changes nothing else.
            let _ = match hot {
                Hot::Save(slot) => self.views.save_game(&slot, "").map(drop),
                Hot::Load(slot) => self.views.load_game(&slot).map(drop),
            };
        }
    }

    /// A load that was accepted this frame, or a restart: a new offline session replaces the old one.
    fn change_session(&mut self) {
        let restart = self.views.take_restart();
        let load = self.views.take_load();
        let Some(parts) = &self.parts else { return };
        let bridge = match load {
            Some(save) => match parts.bridge_from_save(&save) {
                Ok(bridge) => bridge,
                Err(error) => return self.views.report_save_failure(error),
            },
            None if restart => parts.bridge_from_start(),
            None => return,
        };
        self.keep_recording_and_go_on();
        self.bridge = Driver::Offline(Box::new(bridge));
        self.epoch = None;
        self.display.reset();
        self.local.forget();
        self.views.session_replaced();
    }

    /// The size in pixels that the overlay lays its text out for: the picture of `--screenshot`,
    /// else the window.
    fn screen_size(&self) -> [f32; 2] {
        let (w, h) = match (&self.args.screenshot, &self.window) {
            (None, Some(window)) => {
                let size = window.inner_size();
                (size.width, size.height)
            }
            _ => self.args.size,
        };
        [w as f32, h as f32]
    }

    /// `None` without a window. The window is asked, not `window_mode`: the system can change it too (the green
    /// button of macOS).
    fn on_whole_screen(&self) -> Option<bool> {
        self.window.as_ref().map(|window| window.fullscreen().is_some())
    }

    fn set_fullscreen(&mut self, on: bool) {
        if let Some(window) = &self.window {
            window.set_fullscreen(borderless(on));
            self.window_mode.choose_fullscreen(on);
        }
    }

    fn set_quality(&mut self, quality: Quality) {
        self.window_mode.choose_quality(quality);
        self.display.set_quality(quality);
    }

    /// Carries out what the views asked of the window and the pictures in this frame.
    fn change_picture(&mut self) {
        let asked = self.views.take_picture();
        // A screenshot is always made in a window.
        if let Some(on) = asked.fullscreen.filter(|on| Some(*on) != self.on_whole_screen() && self.args.screenshot.is_none()) {
            self.set_fullscreen(on);
        }
        if let Some(quality) = asked.quality.filter(|quality| *quality != self.window_mode.quality()) {
            self.set_quality(quality);
        }
        if let Some(on) = asked.vsync.filter(|on| *on != self.window_mode.vsync()) {
            self.window_mode.choose_vsync(on);
            self.display.set_vsync(on);
        }
        if let Some(limit) = asked.limit.filter(|limit| *limit != self.window_mode.limit()) {
            self.window_mode.choose_limit(limit);
        }
    }

    /// Ctrl+V in the address of the menu, and Ctrl+C in the window that waits for the other players.
    fn edit(&mut self, edit: Edit) {
        let done = match (edit, &mut self.bridge, &mut self.menu) {
            (Edit::Paste, Driver::Choosing, Some(menu)) if menu.takes_text() => {
                let read = self.clipboard.read();
                // A picture is no address either.
                menu.paste(read.as_deref().unwrap_or_default());
                read.map(drop)
            }
            (Edit::Copy, Driver::Joining(lobby), _) => {
                let Some(invite) = lobby.invite() else { return };
                self.clipboard.write(invite).map(|()| lobby.copied())
            }
            _ => return,
        };
        if let Err(e) = done {
            eprintln!("clipboard: {e}");
        }
    }

    fn key(&mut self, code: KeyCode, down: bool, repeat: bool, event_loop: &ActiveEventLoop) {
        if code == KeyCode::Escape && down {
            // A held Escape goes back one screen, not out of the game.
            if !repeat && !self.go_back() {
                event_loop.exit();
            }
        } else if self.window_mode.is_key(code) {
            if let Some(on) = self.on_whole_screen().filter(|_| down && !repeat) {
                self.set_fullscreen(!on);
            }
        } else if self.window_mode.is_quality_key(code) {
            if down && !repeat {
                self.set_quality(self.window_mode.quality().next());
            }
        } else if let Some(wind) = self.wind_key(code) {
            // A held key winds on, at most one step a frame.
            if down && (!repeat || self.winds.is_empty() && wind != Wind::PlayOrPause) {
                self.winds.push(wind);
            }
        } else {
            if down && !repeat {
                self.hot.extend(self.hotkeys.iter().filter(|(key, _)| *key == code).map(|(_, hot)| hot.clone()));
            }
            self.keys.set(code, down);
        }
    }
}

/// See [`App::on_leave`].
type Leave = Box<dyn FnMut()>;

/// Whether the window has the focus. A new window is told that it has none before it gets it, and that is not
/// a player who leaves.
#[derive(Default)]
struct Focus(bool);

impl Focus {
    /// Takes the news of the window: `true` when it had the focus and has it no more.
    fn lost(&mut self, focused: bool) -> bool {
        std::mem::replace(&mut self.0, focused) && !focused
    }
}

/// Is this an offline run that a player plays (see [`App::on_leave`] and [`App::autosave`]), not one that goes
/// to a tick, makes a picture or shows a recording?
fn is_played(args: &Args, networked: bool) -> bool {
    !networked && args.ticks.is_none() && args.screenshot.is_none() && args.replay.is_none()
}

fn borderless(fullscreen: bool) -> Option<Fullscreen> {
    fullscreen.then_some(Fullscreen::Borderless(None))
}

/// The turn of the wheel in notches, away from the player positive. A touchpad reports the pixels that a page
/// would scroll, in the `scale` of the window.
fn notches(delta: MouseScrollDelta, scale: f64) -> f32 {
    /// About what a page scrolls for one notch.
    const PIXELS: f64 = 40.0;
    match delta {
        MouseScrollDelta::LineDelta(_, lines) => lines,
        MouseScrollDelta::PixelDelta(by) => (by.y / (PIXELS * scale)) as f32,
    }
}

impl<G: Game> ApplicationHandler for Runner<G> {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.window.is_some() {
            return;
        }
        let screen = event_loop.primary_monitor().map(|monitor| {
            let size = monitor.size().to_logical::<u32>(monitor.scale_factor());
            (size.width, size.height)
        });
        let (w, h) = self.window_mode.size(screen).unwrap_or(self.args.size);
        let attributes = Window::default_attributes()
            .with_title(self.title.as_str())
            .with_inner_size(LogicalSize::new(w, h))
            .with_maximized(self.window_mode.maximized())
            .with_fullscreen(borderless(self.window_mode.fullscreen()));
        let attributes = crate::icon::dress(attributes, self.icon.take());
        let window = match event_loop.create_window(attributes) {
            Ok(w) => Arc::new(w),
            Err(e) => {
                self.error = Some(format!("create_window: {e}"));
                event_loop.exit();
                return;
            }
        };
        let size = window.inner_size();
        match self.display.open(window.clone(), (size.width, size.height), self.window_mode.vsync(), self.window_mode.quality()) {
            Ok(()) => {
                if self.menu.is_some() || self.server.is_some() {
                    self.clipboard = Clipboard::of(&window);
                }
                self.window = Some(window);
                self.last_frame = Instant::now();
                self.window_mode.resized(self.last_frame);
            }
            Err(e) => {
                self.error = Some(e);
                event_loop.exit();
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        if matches!(event, WindowEvent::CursorMoved { .. } | WindowEvent::AxisMotion { .. }) {
            self.capture.pointer_moved();
        }
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => {
                self.display.resize(size.width, size.height);
                self.window_mode.resized(Instant::now());
            }
            WindowEvent::Focused(focused) => {
                if !focused {
                    self.keys.release_all();
                }
                if self.focus.lost(focused) {
                    self.player_left();
                }
                if let Some(window) = &self.window {
                    self.capture.focus(focused, &**window);
                }
            }
            WindowEvent::KeyboardInput { event, .. } => {
                if let PhysicalKey::Code(code) = event.physical_key {
                    let shortcut = [KeyCode::ControlLeft, KeyCode::ControlRight, KeyCode::SuperLeft, KeyCode::SuperRight];
                    if let Some(menu) = self.menu.as_mut().filter(|_| matches!(self.bridge, Driver::Choosing) && event.state == ElementState::Pressed) {
                        menu.key(code, event.text.as_deref().filter(|_| !self.keys.any_held(&shortcut)).unwrap_or_default());
                    }
                    let alone = !self.keys.any_held(&[KeyCode::AltLeft, KeyCode::AltRight]);
                    if event.state == ElementState::Pressed && !event.repeat && alone && self.keys.any_held(&shortcut) {
                        if let Some(edit) = clipboard::edit(&event.logical_key, code) {
                            self.edit(edit);
                        }
                    }
                    self.key(code, event.state == ElementState::Pressed, event.repeat, event_loop);
                }
            }
            // A pointer that happens to be over the window does not change a screenshot.
            WindowEvent::CursorMoved { position, .. } if self.args.screenshot.is_none() && !self.capture.held() => {
                self.keys.move_pointer(Some([position.x as f32, position.y as f32]));
            }
            WindowEvent::CursorLeft { .. } => self.keys.move_pointer(None),
            WindowEvent::MouseInput { state, button, .. } if self.args.screenshot.is_none() => {
                self.keys.set_mouse(button, state == ElementState::Pressed);
            }
            WindowEvent::MouseWheel { delta, .. } if self.args.screenshot.is_none() => {
                let scale = self.window.as_ref().map_or(1.0, |window| window.scale_factor());
                if !self.wheel_echo.repeats() {
                    self.keys.add_wheel(notches(delta, scale));
                }
            }
            WindowEvent::RedrawRequested => self.frame(event_loop),
            _ => {}
        }
    }

    fn device_event(&mut self, _event_loop: &ActiveEventLoop, _id: DeviceId, event: DeviceEvent) {
        match event {
            DeviceEvent::MouseMotion { delta: (x, y) } => {
                if let Some(by) = self.capture.moved([x, y]) {
                    self.keys.add_motion(by);
                }
            }
            DeviceEvent::Button { button, state } => self.wheel_echo.button(button, state == ElementState::Pressed),
            _ => {}
        }
    }

    fn about_to_wait(&mut self, event_loop: &ActiveEventLoop) {
        if let Some(window) = &self.window {
            if self.window_mode.has_settled(Instant::now())
                && window.fullscreen().is_none()
                && window.is_minimized() != Some(true)
            {
                let size = window.inner_size().to_logical::<u32>(window.scale_factor());
                self.window_mode.settled((size.width, size.height), window.is_maximized());
            }
            // The screen before the game stands still, so it needs few pictures.
            let limit = if matches!(self.bridge, Driver::Joining(_) | Driver::Choosing) { FrameLimit::new(Some(30)) } else { self.window_mode.limit() };
            if self.frame_clock.tick(Instant::now(), limit) {
                window.request_redraw();
            }
            event_loop.set_control_flow(self.frame_clock.due().map_or(ControlFlow::Poll, ControlFlow::WaitUntil));
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};

    use orr_games::physics_game::{register_reflect, PhysConfig, PhysGame, PhysInput, SceneMode, TICK_RATE};
    use orr_testgame::roster::{Avatar, Profile, Roster};

    use super::*;
    use crate::frame_limit::FrameLimit;
    use crate::screens::{Action, Labels, Screens};
    use crate::views::ViewContext;

    const DEMO_SCENE: &str = concat!(env!("CARGO_MANIFEST_DIR"), "/../../scenes/physics_demo.scene.yaml");

    fn physics() -> App<PhysGame> {
        App::with_config(PhysConfig::new(40, SceneMode::Rain)).tick_rate(TICK_RATE).players(2)
    }

    #[test]
    fn a_notch_of_the_wheel_is_a_line_or_its_pixels() {
        assert_eq!(notches(MouseScrollDelta::LineDelta(3.0, -1.0), 2.0), -1.0, "only up and down count");
        assert_eq!(notches(MouseScrollDelta::PixelDelta((0.0, 120.0).into()), 1.5), 2.0);
    }

    #[test]
    fn a_shake_moves_the_picture_and_not_what_the_mouse_points_at_or_the_ears() {
        struct Still;
        impl orr_view::Extractor for Still {
            fn extract(&self, _frame: FrameView<'_>, _out: &mut Vec<orr_view::Extracted>) {}
        }
        impl View2D for Still {
            fn camera(&self, _frame: FrameView<'_>) -> Camera {
                Camera::new([2.0, 1.0], 5.0)
            }
        }
        struct Still3;
        impl orr_view::Extractor3 for Still3 {
            fn extract(&self, _frame: FrameView<'_>, _out: &mut Vec<orr_view::Extracted3>) {}
        }
        impl View3D for Still3 {}

        let frame = orr_ecs::Frame::new(orr_ecs::ComponentRegistryBuilder::new().build());
        let frame = FrameView::of(&frame);
        let mut overlay = Overlay::default();
        overlay.set_shake([0.5, -0.25]);

        let mut flat = Display::D2(Box::new(Display2::new(Rc::new(Still), Images::default())));
        flat.draw(frame, &overlay); // there is no renderer, but the cameras are set
        let Display::D2(d) = &flat else { unreachable!() };
        assert_eq!(d.camera.center, [2.5, 0.75]);
        assert!(matches!(flat.eye(), Some(Eye::D2(eye)) if eye.center == [2.0, 1.0]));
        assert_eq!(flat.ears().unwrap().listener.position, [2.0, 1.0, 5.0]);

        let mut space = Display::D3(Box::new(Display3::new(Rc::new(Still3), Images::default())));
        assert!(space.ears().is_none(), "no picture yet");
        space.draw(frame, &overlay);
        let steady = crate::view3d::default_orbit().camera();
        let Display::D3(d) = &space else { unreachable!() };
        assert!(d.camera.is_some_and(|camera| camera.eye == steady.eye && camera.target != steady.target));
        assert!(matches!(space.eye(), Some(Eye::D3(eye)) if eye == steady));
        assert_eq!(space.ears(), Some(Ears::of_3d(&steady)));
    }

    #[test]
    fn a_window_loses_only_a_focus_that_it_had() {
        let mut focus = Focus::default();
        let lost = [false, true, true, false, false, true, false].map(|focused| focus.lost(focused));
        assert_eq!(lost, [false, false, false, true, false, false, true], "the first news comes before the window has it");
    }

    #[test]
    fn only_an_offline_run_without_a_target_waits_for_its_player() {
        let args = Args::default();
        assert!(is_played(&args, false));
        assert!(!is_played(&args, true), "the other players go on");
        assert!(!is_played(&Args { ticks: Some(60), ..Args::default() }, false));
        assert!(!is_played(&Args { screenshot: Some("a.png".into()), ..Args::default() }, false));
    }

    #[test]
    fn the_offline_bridge_steps_and_asks_the_bot_once_per_tick_for_every_other_slot() {
        let asked = Rc::new(Cell::new(0u64));
        let counter = asked.clone();
        let mut bridge = physics()
            .bot(move |slot, tick| {
                assert_eq!(slot, PlayerSlot(1));
                counter.set(counter.get() + 1);
                PhysInput::new(1, 0, 0, tick % 2 == 0)
            })
            .build_bridge()
            .unwrap();

        bridge.step(30);

        assert_eq!(bridge.snapshot().unwrap().tick(), 30);
        assert_eq!(bridge.tick_rate(), TICK_RATE);
        assert_eq!(bridge.player_count(), 2);
        assert_eq!(bridge.local_slot(), PlayerSlot(0));
        assert_eq!(asked.get(), 30);
    }

    #[test]
    fn the_player_data_of_the_app_is_the_start_data_of_every_local_player_and_not_of_the_others() {
        let mut bridge = App::<Roster>::new().players(3).local_players(2).player_data(Profile { color: 5, _pad: 0 }).build_bridge().unwrap();
        bridge.step(3);
        let snapshot = bridge.snapshot().unwrap();
        let mut avatars: Vec<(u32, u32)> = snapshot.predicted().dense::<Avatar>().1.iter().map(|a| (a.slot, a.color)).collect();
        avatars.sort_unstable();
        assert_eq!(avatars, [(0, 5), (1, 5), (2, 0)]);
    }

    #[test]
    fn local_players_are_polled_each_frame_and_the_bot_gets_only_the_other_slots() {
        let asked = Rc::new(std::cell::RefCell::new(Vec::new()));
        let log = asked.clone();
        let mut bridge = physics()
            .players(3)
            .local_players(2)
            .bot(move |slot, _tick| {
                log.borrow_mut().push(slot);
                PhysInput::default()
            })
            .build_bridge()
            .unwrap();
        assert_eq!(bridge.player_count(), 3);
        assert_eq!(bridge.local_slots(), vec![PlayerSlot(0), PlayerSlot(1)]);

        let polled = Rc::new(std::cell::RefCell::new(Vec::new()));
        let seen = polled.clone();
        let mut local = LocalInput::<PhysGame>::new(
            Box::new(move |keys, slot| {
                seen.borrow_mut().push(slot);
                let stick = keys.stick_for_slot(slot);
                PhysInput::new(stick.x, stick.y, 0, stick.action)
            }),
            bridge.local_slots(),
        );
        let mut keys = InputContext::default();
        keys.set(KeyCode::KeyD, true);
        keys.set(KeyCode::ArrowUp, true);
        local.send(&keys, &mut bridge);
        local.send(&keys, &mut bridge);
        assert_eq!(*polled.borrow(), vec![PlayerSlot(0), PlayerSlot(1), PlayerSlot(0), PlayerSlot(1)]);
        assert_eq!(local.sent, vec![Some(PhysInput::new(1, 0, 0, false)), Some(PhysInput::new(0, 1, 0, false))]);

        bridge.step(5);
        assert_eq!(*asked.borrow(), vec![PlayerSlot(2); 5]);
    }

    /// Runs 60 frames with W and D held. The input function is `poll`; `before` runs first in
    /// each frame with the frame number.
    fn held_run(mut poll: impl FnMut(&InputContext, PlayerSlot) -> PhysInput + 'static, mut before: impl FnMut(u32)) -> u64 {
        let mut bridge = physics().players(1).build_bridge().unwrap();
        let mut local = LocalInput::<PhysGame>::new(Box::new(move |keys, slot| poll(keys, slot)), bridge.local_slots());
        let mut keys = InputContext::default();
        keys.set(KeyCode::KeyD, true);
        keys.set(KeyCode::KeyW, true);
        for frame in 0..60 {
            before(frame);
            local.send(&keys, &mut bridge);
            bridge.step(1);
        }
        bridge.snapshot().unwrap().predicted().checksum()
    }

    #[test]
    fn a_tap_between_two_frames_reaches_the_simulation_once() {
        // Taps D before frame 3; frame 3 runs no tick, frame 4 does. Returns what the bridge was sent.
        let mut bridge = physics().players(1).build_bridge().unwrap();
        let mut local = LocalInput::<PhysGame>::new(Box::new(|keys, _| walk(keys)), bridge.local_slots());
        let mut keys = InputContext::default();
        let mut sent = Vec::new();
        for frame in 0..6 {
            if frame == 3 {
                keys.set(KeyCode::KeyD, true);
                keys.set(KeyCode::KeyD, false);
            }
            local.send(&keys, &mut bridge);
            sent.push(local.sent[0].unwrap() == PhysInput::new(1, 0, 0, false));
            let head = bridge.snapshot().unwrap().tick();
            if frame != 3 {
                bridge.step(1);
            }
            if presses_seen(Advance::Realtime, head, bridge.snapshot().map(|s| s.tick())) {
                keys.ticked();
            }
        }
        assert_eq!(sent, [false, false, false, true, true, false], "down until one tick ran with it");
    }

    #[test]
    fn a_paused_game_stands_still_and_ends_like_one_that_never_paused() {
        // Frames of one tick time with the keys held, as the window runs them, until 60 ticks ran.
        let run = |pauses: bool| {
            let screens = Screens::playing(Labels::default());
            let for_input = screens.clone();
            let mut bridge = physics().players(1).build_bridge().unwrap();
            let mut local = LocalInput::<PhysGame>::new(Box::new(move |keys, _| for_input.input(keys, walk)), bridge.local_slots());
            let mut keys = InputContext::default();
            keys.set(KeyCode::KeyD, true);
            let pacer = Pacer::new(&Args::default());
            let mut stopped = 0;
            for frame in 0..200 {
                // Taps of P that are shorter than a frame: the second one must work too.
                if pauses && (frame == 20 || frame == 90) {
                    keys.set(KeyCode::KeyP, true);
                    keys.set(KeyCode::KeyP, false);
                }
                local.send(&keys, &mut bridge);
                let head = bridge.snapshot().unwrap().tick();
                if head == 60 {
                    break;
                }
                let advance = pacer.advance(head, screens.is_paused());
                if advance == Advance::Realtime {
                    bridge.update(Duration::from_secs(1) / TICK_RATE + Duration::from_nanos(1));
                }
                let after = bridge.snapshot().unwrap().tick();
                stopped += u32::from(after == head);
                if presses_seen(advance, head, Some(after)) {
                    keys.ticked();
                }
            }
            let snapshot = bridge.snapshot().unwrap();
            (snapshot.tick(), stopped, snapshot.predicted().checksum())
        };
        let (tick, stopped, paused_sum) = run(true);
        assert_eq!((tick, stopped), (60, 70), "no tick while the pause screen was shown, and no burst after it");
        assert_eq!(run(false), (60, 0, paused_sum), "the simulation did not notice the pause");
    }

    fn walk(keys: &InputContext) -> PhysInput {
        let stick = keys.stick_for_slot(PlayerSlot(0));
        PhysInput::new(stick.x, stick.y, 0, stick.action)
    }

    #[test]
    fn a_screen_sends_the_neutral_input_to_the_simulation_and_the_checksum_proves_it() {
        // Frames 20..40 show the pause screen while the keys stay held.
        let screens = Screens::playing(Labels::default());
        let (for_input, for_frames) = (screens.clone(), screens.clone());
        let paused_run = held_run(
            move |keys, _| for_input.input(keys, walk),
            move |frame| {
                if frame == 20 || frame == 40 {
                    assert!(for_frames.act(Action::Pause));
                }
            },
        );

        // The same frames with the neutral input written by hand, and no screens.
        let frame = Rc::new(Cell::new(0u32));
        let counted = frame.clone();
        let neutral_run = held_run(
            move |keys, _| if (20..40).contains(&counted.get()) { PhysInput::default() } else { walk(keys) },
            move |n| frame.set(n),
        );
        assert_eq!(paused_run, neutral_run, "the simulation saw neutral input while the screen was shown");

        // The same frames with live input all the way: the keys do move the player.
        let live_run = held_run(|keys, _| walk(keys), |_| {});
        assert_ne!(paused_run, live_run, "the held keys would have changed the run");
    }

    #[test]
    fn local_players_raise_the_player_count_and_the_default_is_one() {
        let bridge = physics().players(1).local_players(2).build_bridge().unwrap();
        assert_eq!((bridge.player_count(), bridge.local_slots()), (2, vec![PlayerSlot(0), PlayerSlot(1)]));
        let bridge = physics().build_bridge().unwrap();
        assert_eq!(bridge.local_slots(), vec![PlayerSlot(0)]);
    }

    #[test]
    fn two_runs_of_the_same_app_reach_the_same_checksum() {
        let checksum = || {
            let mut bridge = physics().build_bridge().unwrap();
            bridge.step(45);
            bridge.snapshot().unwrap().predicted().checksum()
        };
        assert_eq!(checksum(), checksum());
    }

    #[test]
    fn a_scene_file_replaces_the_game_setup() {
        let mut types = TypeRegistry::new();
        register_reflect(&mut types);
        let scene = Scene::parse(&std::fs::read_to_string(DEMO_SCENE).unwrap(), &types).unwrap();

        let mut bridge = physics().scene(DEMO_SCENE, register_reflect).build_bridge().unwrap();
        bridge.step(1);

        let snapshot = bridge.snapshot().unwrap();
        assert_eq!(snapshot.predicted().alive_count() as usize, scene.entities.len());
    }

    #[test]
    fn scene_problems_are_errors_that_name_the_problem() {
        let missing = physics().scene("no/such.scene.yaml", register_reflect).build_bridge().err().unwrap();
        assert!(missing.to_string().contains("no/such.scene.yaml"), "{missing}");

        fn register_nothing(_: &mut TypeRegistry) {}
        let unregistered = physics().scene(DEMO_SCENE, register_nothing).build_bridge().err().unwrap();
        assert!(unregistered.to_string().contains("unknown component"), "{unregistered}");
    }

    #[test]
    fn a_run_without_a_view_or_input_is_refused_before_a_window_opens() {
        let no_view = physics().input(|_, _| PhysInput::default()).run_window(Args::default()).unwrap_err();
        assert!(no_view.to_string().contains(".view("), "{no_view}");
        let no_input = physics().view(NoLook).run_window(Args::default()).unwrap_err();
        assert!(no_input.to_string().contains(".input("), "{no_input}");
        let no_input_3d = physics().view3d(crate::Look3D::default()).run_window(Args::default()).unwrap_err();
        assert!(no_input_3d.to_string().contains(".input("), "{no_input_3d}");
    }

    #[test]
    fn a_run_cannot_draw_in_2d_and_in_3d_at_once() {
        let both = physics().input(|_, _| PhysInput::default()).view(NoLook).view3d(crate::Look3D::default()).run_window(Args::default()).unwrap_err();
        assert!(both.to_string().contains(".view3d("), "{both}");
    }

    struct NoLook;

    impl orr_view::Extractor for NoLook {
        fn extract(&self, _frame: orr_bridge::FrameView<'_>, _out: &mut Vec<orr_view::Extracted>) {}
    }

    impl View2D for NoLook {
        fn camera(&self, _frame: orr_bridge::FrameView<'_>) -> orr_render::Camera {
            orr_render::Camera::new([0.0, 0.0], 1.0)
        }
    }

    #[test]
    fn the_font_choices_resolve_to_a_font_or_the_bitmap_font_and_a_bad_font_is_an_error() {
        assert!(physics().bitmap_font().resolve_font().unwrap().is_none(), "the bitmap font is a choice, not a failure");
        assert!(physics().font("junk", vec![1, 2, 3]).resolve_font().unwrap_err().to_string().contains("junk"));
        let missing = std::env::temp_dir().join("orr_app_no_such_font.ttf");
        assert!(physics().font_file(&missing).resolve_font().unwrap_err().to_string().contains("orr_app_no_such_font.ttf"));
        // The default is the system font when there is one, and still a run when there is none.
        assert_eq!(physics().resolve_font().unwrap().is_some(), crate::font::system_font().is_some());
        if let Some(path) = crate::font::system_font_candidates().into_iter().find(|p| p.exists()) {
            let font = physics().font_file(&path).resolve_font().unwrap().expect("a font file gives a font");
            let bytes = std::fs::read(&path).unwrap();
            let from_bytes = physics().font("copy", bytes).resolve_font().unwrap().unwrap();
            assert_eq!(font.advance('가', 20.0), from_bytes.advance('가', 20.0));
        }
    }

    /// A 16-bit mono WAV file of `samples` at 22050 Hz.
    fn wav_bytes(samples: &[i16]) -> Vec<u8> {
        let data: Vec<u8> = samples.iter().flat_map(|s| s.to_le_bytes()).collect();
        let mut out = b"RIFF".to_vec();
        out.extend_from_slice(&(36 + data.len() as u32).to_le_bytes());
        out.extend_from_slice(b"WAVEfmt ");
        out.extend_from_slice(&16u32.to_le_bytes());
        for field in [1u16, 1] {
            out.extend_from_slice(&field.to_le_bytes());
        }
        out.extend_from_slice(&22_050u32.to_le_bytes());
        out.extend_from_slice(&44_100u32.to_le_bytes());
        for field in [2u16, 16] {
            out.extend_from_slice(&field.to_le_bytes());
        }
        out.extend_from_slice(b"data");
        out.extend_from_slice(&(data.len() as u32).to_le_bytes());
        out.extend_from_slice(&data);
        out
    }

    #[test]
    fn a_bad_image_stops_a_2d_and_a_3d_run_with_the_reason_and_both_take_a_good_one() {
        let start = |app: App<PhysGame>| app.input(|_, _| Default::default()).bitmap_font().into_runner(Args::default()).err().map(|e| e.to_string());
        let good = include_bytes!("../../orr_cli/templates/new_game/icon.png").as_slice();
        for app in [|| physics().view(Nothing), || physics().view3d(crate::Look3D::new())] {
            let missing = start(app().image_file("hero", "no/such/hero.png")).unwrap();
            assert!(missing.contains("hero") && missing.contains("no/such/hero.png"), "{missing}");
            assert_eq!(start(app().image_bytes("icon", good)), None);
        }
    }

    #[test]
    fn wav_sounds_are_read_when_the_run_starts_and_a_bad_one_stops_it_with_its_name() {
        let dir = std::env::temp_dir().join(format!("orr_app_wav_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let good = dir.join("pickup.wav");
        std::fs::write(&good, wav_bytes(&[0, 8000, -8000, 0])).unwrap();
        let bad = dir.join("bad.wav");
        std::fs::write(&bad, b"RIFF....nope").unwrap();

        // A view asks the audio of its context which sounds exist.
        struct Ask(Rc<Cell<[bool; 3]>>);
        impl crate::SceneView<PhysGame> for Ask {
            fn on_update(&mut self, ctx: &mut crate::ViewContext<'_, PhysGame>) {
                self.0.set([ctx.audio().has_sound("pickup"), ctx.audio().has_sound("embedded"), ctx.audio().has_sound("other")]);
            }
        }
        let mut app = physics().sound_file("pickup", &good).sound_wav("embedded", wav_bytes(&[1, 2, 3, 4]));
        let heard = Rc::new(Cell::new([true; 3]));
        app.views.scene_view(Ask(heard.clone()));
        let mut bridge = app.build_bridge().unwrap();
        bridge.step(1);
        let update = bridge.poll_view();
        app.views.dispatch(&mut bridge, &update, &[]);
        assert_eq!(heard.get(), [false; 3], "nothing is read before the run");
        app.resolve_sounds().unwrap();
        let update = bridge.poll_view();
        app.views.dispatch(&mut bridge, &update, &[]);
        assert_eq!(heard.get(), [true, true, false], "both sounds are registered after the run reads them");

        let missing = physics().sound_file("gone", dir.join("missing.wav")).resolve_sounds().unwrap_err().to_string();
        assert!(missing.contains("gone") && missing.contains("missing.wav"), "{missing}");
        let refused = physics().sound_file("broken", &bad).resolve_sounds().unwrap_err().to_string();
        assert!(refused.contains("broken") && refused.contains("bad.wav") && refused.contains("WAV"), "{refused}");
        let embedded = physics().sound_wav("junk", vec![1, 2, 3]).resolve_sounds().unwrap_err().to_string();
        assert!(embedded.contains("junk") && embedded.contains("embedded bytes"), "{embedded}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn an_ogg_sound_is_known_by_its_content_and_a_cut_one_stops_the_run_with_its_name() {
        const BLIP: &[u8] = include_bytes!("../tests/assets/blip_mono.ogg");
        let dir = std::env::temp_dir().join(format!("orr_app_ogg_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let (good, cut) = (dir.join("theme.music"), dir.join("cut.ogg"));
        std::fs::write(&good, BLIP).unwrap();
        std::fs::write(&cut, &BLIP[..BLIP.len() - 9]).unwrap();
        physics().sound_file("theme", &good).sound_bytes("blip", BLIP).resolve_sounds().unwrap();
        let refused = physics().sound_file("broken", &cut).resolve_sounds().unwrap_err().to_string();
        assert!(refused.contains("broken") && refused.contains("cut.ogg") && refused.contains("cut off"), "{refused}");
        let mp3 = physics().sound_bytes("song", b"ID3\x04".to_vec()).resolve_sounds().unwrap_err().to_string();
        assert!(mp3.contains("song") && mp3.contains("Ogg Vorbis"), "{mp3}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_run_reads_the_remembered_volumes_and_a_screenshot_does_not() {
        let dir = std::env::temp_dir().join(format!("orr_app_volumes_{}", std::process::id()));
        std::fs::create_dir_all(&dir).unwrap();
        let path = dir.join("audio.txt");
        let chosen = "orrery-audio 1\nmaster 1\neffects 1\nmusic 0.25\nspeech 1\n";
        std::fs::write(&path, chosen).unwrap();

        // A view that reads the music volume and then turns it to 0.75.
        struct Turn(Rc<Cell<f32>>);
        impl crate::SceneView<PhysGame> for Turn {
            fn on_update(&mut self, ctx: &mut crate::ViewContext<'_, PhysGame>) {
                self.0.set(ctx.audio().bus_volume(Bus::Music));
                ctx.audio().set_bus_volume(Bus::Music, 0.75);
            }
        }
        for (screenshot, found, left) in [(true, 0.5, chosen.to_string()), (false, 0.25, chosen.replace("0.25", "0.75"))] {
            // The default of the game loses to the file, whatever the order of the calls.
            let mut app = physics().remember_audio_file(&path).bus_volume(Bus::Music, 0.5);
            let seen = Rc::new(Cell::new(0.0));
            app.views.scene_view(Turn(seen.clone()));
            app.resolve_audio(screenshot).unwrap();
            let mut bridge = app.build_bridge().unwrap();
            bridge.step(1);
            let update = bridge.poll_view();
            app.views.dispatch(&mut bridge, &update, &[]);
            app.views.store_audio();
            assert_eq!(seen.get(), found, "screenshot: {screenshot}");
            assert_eq!(std::fs::read_to_string(&path).unwrap(), left, "screenshot: {screenshot}");
        }
        let refused = physics().remember_audio("../physics").resolve_audio(false).unwrap_err().to_string();
        assert!(refused.contains("../physics"), "{refused}");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_run_reads_the_remembered_keys_and_a_screenshot_does_not() {
        let path = std::env::temp_dir().join(format!("orr_app_run_keys_{}", std::process::id()));
        std::fs::write(&path, "orrery-keys 1\nKeyW KeyI\n").unwrap();
        let screens = || Screens::default().with_keys(&[crate::KeyRow::new(KeyCode::KeyW, "UP")], crate::KeyWords::default());
        for (screenshot, hotkey, found) in [(true, KeyCode::F5, KeyCode::KeyW), (false, KeyCode::F5, KeyCode::KeyI), (false, KeyCode::KeyI, KeyCode::KeyW)] {
            // A key that saves the game cannot move the player too, also when it is set after `remember_keys`.
            let screens = screens();
            physics().remember_keys_file(&path, &screens).save_key(hotkey, "quick").resolve_keys(screenshot).unwrap();
            assert_eq!(screens.key(KeyCode::KeyW), found, "screenshot: {screenshot}, save key: {hotkey:?}");
        }
        assert!(physics().remember_keys("../physics", &screens()).resolve_keys(false).is_err());
        assert!(physics().remember_keys("physics", &Screens::default()).resolve_keys(false).is_err(), "no key screen");
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn a_run_reads_the_remembered_mouse_settings_and_a_screenshot_does_not() {
        let path = std::env::temp_dir().join(format!("orr_app_run_mouse_{}", std::process::id()));
        std::fs::write(&path, "orrery-mouse 1\nspeed 200\nflip on\n").unwrap();
        let mut moved = InputContext::default();
        moved.add_motion([3.0, 4.0]);
        for (screenshot, found) in [(true, [3.0, 4.0]), (false, [6.0, -8.0])] {
            let screens = Screens::playing(crate::Labels::default()).with_mouse(crate::MouseWords::default());
            physics().remember_mouse_file(&path, &screens).resolve_mouse(screenshot).unwrap();
            assert_eq!(screens.input(&moved, |input| input.mouse_motion()), found, "screenshot: {screenshot}");
        }
        let screens = Screens::default().with_mouse(crate::MouseWords::default());
        assert!(physics().remember_mouse("../physics", &screens).resolve_mouse(false).is_err());
        assert!(physics().remember_mouse("physics", &Screens::default()).resolve_mouse(false).is_err(), "no mouse screen");
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn a_run_opens_as_the_player_left_it_and_a_screenshot_stays_in_a_window() {
        let path = std::env::temp_dir().join(format!("orr_app_run_window_{}", std::process::id()));
        std::fs::write(&path, "orrery-window 1\nfullscreen on\nsize 1200x700\n").unwrap();
        let app = || physics().fullscreen_key(KeyCode::F11).remember_window_file(&path);
        assert!(app().resolve_window(&Args::default()).unwrap().fullscreen());
        assert_eq!(app().resolve_window(&Args::default()).unwrap().size(None), Some((1200, 700)));
        let sized = Args::parse(["--size", "640x480"].map(String::from)).unwrap();
        assert_eq!(app().resolve_window(&sized).unwrap().size(None), None);
        let shot = Args { screenshot: Some("a.png".into()), ..Args::default() };
        for app in [app(), physics().fullscreen_key(KeyCode::F11).fullscreen()] {
            let opened = { app }.resolve_window(&shot).unwrap();
            assert!(!opened.fullscreen() && !opened.is_key(KeyCode::F11));
        }
        assert!(physics().fullscreen().resolve_window(&Args::default()).unwrap().fullscreen());

        // A screenshot has the quality of the game or of the command line, never the one of the player.
        std::fs::write(&path, "orrery-window 1\nfullscreen off\nquality low\n").unwrap();
        let app = || app().quality(Quality::Medium).quality_key(KeyCode::F10);
        let opened = |args: &Args| app().resolve_window(args).unwrap().quality();
        assert_eq!((opened(&Args::default()), opened(&shot)), (Quality::Low, Quality::Medium));
        assert_eq!(opened(&Args { quality: Some(Quality::High), ..shot.clone() }), Quality::High);
        assert!(!app().resolve_window(&shot).unwrap().is_quality_key(KeyCode::F10));
        std::fs::write(&path, "orrery-window 1\nfullscreen off\nvsync off\n").unwrap();
        assert!(!app().resolve_window(&Args::default()).unwrap().vsync() && app().resolve_window(&shot).unwrap().vsync());
        assert!(!app().resolve_window(&Args { vsync: false, ..shot.clone() }).unwrap().vsync());
        assert!(physics().remember_window("../physics").resolve_window(&Args::default()).is_err());

        // The player cannot give this key to an action of the game.
        std::fs::write(&path, "orrery-keys 1\nKeyW KeyI\n").unwrap();
        let screens = Screens::default().with_keys(&[crate::KeyRow::new(KeyCode::KeyW, "UP")], crate::KeyWords::default());
        physics().remember_keys_file(&path, &screens).fullscreen_key(KeyCode::KeyI).resolve_keys(false).unwrap();
        assert_eq!(screens.key(KeyCode::KeyW), KeyCode::KeyW);
        physics().remember_keys_file(&path, &screens).quality_key(KeyCode::KeyI).resolve_keys(false).unwrap();
        assert_eq!(screens.key(KeyCode::KeyW), KeyCode::KeyW);
        let _ = std::fs::remove_file(path);
    }

    /// What a view with the graphics screen of `Screens` and one that asks by itself want in one frame of `now`.
    #[test]
    fn views_ask_only_for_settings_that_the_run_has() {
        struct Own(Screens);
        impl SceneView<PhysGame> for Own {
            fn on_update(&mut self, ctx: &mut ViewContext<'_, PhysGame>) {
                self.0.serve_graphics(ctx);
                if ctx.tick() == 2 {
                    ctx.set_fullscreen(true);
                    ctx.set_quality(Quality::Low);
                    ctx.set_vsync(false);
                    ctx.set_fps_limit(Some(60));
                    assert_eq!(ctx.fps_limit(), ctx.fullscreen().and(Some(60)));
                }
            }
        }
        let has = Picture { fullscreen: Some(false), quality: Some(Quality::High), vsync: Some(true), limit: Some(FrameLimit::NONE) };
        let wants = Picture { fullscreen: Some(true), quality: Some(Quality::Low), vsync: Some(false), limit: Some(FrameLimit::new(Some(60))) };
        for (now, own) in [(has, wants), (Picture { quality: None, vsync: None, ..has }, Picture { quality: None, vsync: None, ..wants }), (Picture::default(), Picture::default())] {
            let screens = Screens::default().with_graphics(crate::GraphicsWords::default());
            let mut bridge = physics().build_bridge().unwrap();
            let mut views = Views::<PhysGame>::new();
            views.scene_view(Own(screens.clone()));
            let mut frame = |presses: &[Action]| {
                for action in presses {
                    screens.act(*action);
                }
                bridge.step(1);
                views.set_picture(now);
                let update = bridge.poll_view();
                views.dispatch(&mut bridge, &update, &[]);
                views.take_picture()
            };
            assert_eq!(frame(&[Action::Graphics]), Picture::default(), "nobody asked");
            assert_eq!(frame(&[]), own, "{now:?}");
            assert_eq!(frame(&[]), Picture::default(), "asked once");
            assert_eq!(screens.act(Action::Graphics), now != Picture::default());
            let toggled = Picture { fullscreen: now.fullscreen.map(|on| !on), ..Picture::default() };
            assert_eq!(frame(&[Action::Confirm]), toggled, "{now:?}");
        }
    }

    #[test]
    fn a_load_starts_a_new_offline_bridge_that_has_the_saved_checksum_and_the_same_future() {
        let dir = std::env::temp_dir().join(format!("orr_app_load_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let bot = |slot: PlayerSlot, tick: u64| {
            assert_eq!(slot, PlayerSlot(1));
            PhysInput::new(1, 0, 0, tick % 2 == 0)
        };

        // The straight run: 60 ticks.
        let mut straight = physics().bot(bot).build_bridge().unwrap();
        straight.step(60);
        let straight_sum = straight.snapshot().unwrap().predicted().checksum();

        // The run that saves at tick 30 and goes on from the load. The new bridge must not announce the players again.
        let mut app = physics().bot(bot);
        let mut bridge = app.build_bridge().unwrap();
        let parts = app.parts.take().expect("an offline bridge leaves its parts");
        bridge.step(30);
        let mut views = Views::<PhysGame>::new();
        views.enable_saves(SaveStore::at(&dir, "physics", 1).unwrap(), parts.players, parts.tick_rate);
        let update = bridge.poll_view();
        views.dispatch(&mut bridge, &update, &[]);
        let saved = views.save_game("quick", "tick 30").unwrap();
        assert_eq!(saved.tick, 30);
        bridge.step(10); // the old run moves on; the load must not see it

        let loaded = views.load_game("quick").unwrap();
        assert_eq!(loaded.checksum, saved.checksum);
        let save = views.take_load().expect("an accepted load");
        let mut restarted = parts.bridge_from_save(&save).unwrap();
        let first = restarted.poll_view().snapshot.expect("a snapshot at once");
        assert_eq!((first.tick(), first.predicted().checksum()), (30, saved.checksum), "the checksum after the load is the saved one");
        restarted.step(30);
        assert_eq!(restarted.snapshot().unwrap().tick(), 60);
        assert_eq!(restarted.snapshot().unwrap().predicted().checksum(), straight_sum, "30 ticks, a save, a load and 30 ticks are 60 ticks");
        let _ = std::fs::remove_dir_all(dir);
    }

    #[test]
    fn a_restart_plays_the_run_again_from_its_first_frame() {
        let mut app = physics().scene(DEMO_SCENE, register_reflect);
        let mut bridge = app.build_bridge().unwrap();
        let parts = app.parts.take().unwrap();
        let first = bridge.snapshot().unwrap().predicted().checksum();
        bridge.step(40);
        let sum = bridge.snapshot().unwrap().predicted().checksum();
        assert_ne!(sum, first);

        let mut again = parts.bridge_from_start();
        assert_eq!((again.snapshot().unwrap().tick(), again.snapshot().unwrap().predicted().checksum()), (0, first));
        again.step(40);
        assert_eq!(again.snapshot().unwrap().predicted().checksum(), sum);
    }

    #[test]
    fn a_restart_announces_the_players_with_their_data_again() {
        let mut app = App::<Roster>::new().players(3).local_players(2).player_data(Profile { color: 5, _pad: 0 });
        let mut bridge = app.build_bridge().unwrap();
        bridge.step(5);
        let mut again = app.parts.take().unwrap().bridge_from_start();
        again.step(5);
        let sum = |bridge: &Offline<Roster>| bridge.snapshot().unwrap().predicted().checksum();
        assert_eq!(sum(&again), sum(&bridge));
        assert_eq!(again.snapshot().unwrap().predicted().dense::<Avatar>().1.len(), 3);
    }

    #[test]
    fn a_view_can_restart_only_where_the_run_allows_it() {
        struct Again(Rc<Cell<(bool, u32)>>);
        impl crate::SceneView<PhysGame> for Again {
            fn on_load(&mut self, _ctx: &mut ViewContext<'_, PhysGame>) {
                self.0.set((self.0.get().0, self.0.get().1 + 1));
            }
            fn on_update(&mut self, ctx: &mut ViewContext<'_, PhysGame>) {
                assert_eq!(ctx.can_restart(), self.0.get().0);
                assert_eq!(ctx.restart_game(), ctx.can_restart());
            }
        }
        let seen = Rc::new(Cell::new((false, 0)));
        let mut bridge = physics().build_bridge().unwrap();
        let mut views = Views::<PhysGame>::new();
        views.scene_view(Again(seen.clone()));
        let mut frame = |views: &mut Views<PhysGame>| {
            let update = bridge.poll_view();
            views.dispatch(&mut bridge, &update, &[]);
            views.take_restart()
        };
        assert!(!frame(&mut views), "a run on a server or with tools");
        views.allow_restart();
        seen.set((true, 0));
        assert!(frame(&mut views));
        assert!(!views.take_restart(), "asked once");
        assert_eq!(seen.get().1, 0);
        views.session_replaced();
        frame(&mut views);
        assert_eq!(seen.get().1, 1, "the views hear of it as of a load");
    }

    #[test]
    fn a_load_of_a_game_with_players_does_not_announce_them_again() {
        let dir = std::env::temp_dir().join(format!("orr_app_load_players_{}", std::process::id()));
        let _ = std::fs::remove_dir_all(&dir);
        let mut app = App::<Roster>::new().players(3).local_players(2).player_data(Profile { color: 5, _pad: 0 });
        let mut bridge = app.build_bridge().unwrap();
        let parts = app.parts.take().unwrap();
        bridge.step(5);
        let mut views = Views::<Roster>::new();
        views.enable_saves(SaveStore::at(&dir, "roster", 1).unwrap(), parts.players, parts.tick_rate);
        let update = bridge.poll_view();
        views.dispatch(&mut bridge, &update, &[]);
        views.save_game("p", "").unwrap();
        views.load_game("p").unwrap();
        let mut restarted = parts.bridge_from_save(&views.take_load().unwrap()).unwrap();
        restarted.step(5);
        let snapshot = restarted.snapshot().unwrap();
        let mut avatars: Vec<(u32, u32)> = snapshot.predicted().dense::<Avatar>().1.iter().map(|a| (a.slot, a.color)).collect();
        avatars.sort_unstable();
        assert_eq!(avatars, [(0, 5), (1, 5), (2, 0)], "three avatars, not six");
        let _ = std::fs::remove_dir_all(dir);
    }

    /// Sees a run through the eyes of its views.
    #[derive(Default)]
    struct Diary {
        /// Loads, restarts allowed, saves enabled, a start menu, entity views alive.
        now: Cell<(u32, bool, bool, bool, i32)>,
        starts: Cell<u32>,
    }
    struct Writes(Rc<Diary>);
    impl crate::SceneView<Roster> for Writes {
        fn on_start(&mut self, _ctx: &mut ViewContext<'_, Roster>) {
            self.0.starts.set(self.0.starts.get() + 1);
        }
        fn on_load(&mut self, _ctx: &mut ViewContext<'_, Roster>) {
            let now = self.0.now.get();
            self.0.now.set((now.0 + 1, now.1, now.2, now.3, now.4));
        }
        fn on_update(&mut self, ctx: &mut ViewContext<'_, Roster>) {
            let now = self.0.now.get();
            self.0.now.set((now.0, ctx.can_restart(), ctx.saves_enabled(), ctx.has_start_menu(), now.4));
        }
    }
    struct Alive(Rc<Diary>);
    impl crate::EntityView<Roster> for Alive {
        fn on_create(&mut self, _ctx: &mut ViewContext<'_, Roster>, _entity: orr_ecs::Entity) {
            let now = self.0.now.get();
            self.0.now.set((now.0, now.1, now.2, now.3, now.4 + 1));
        }
        fn on_destroy(&mut self, _ctx: &mut ViewContext<'_, Roster>, _entity: orr_ecs::Entity) {
            let now = self.0.now.get();
            self.0.now.set((now.0, now.1, now.2, now.3, now.4 - 1));
        }
    }
    struct Nothing;
    impl orr_view::Extractor for Nothing {
        fn extract(&self, _frame: FrameView<'_>, _out: &mut Vec<orr_view::Extracted>) {}
    }
    impl View2D for Nothing {
        fn camera(&self, _frame: FrameView<'_>) -> Camera {
            Camera::new([0.0, 0.0], 1.0)
        }
    }

    /// One frame of views; `true` when the game goes on.
    fn show(runner: &mut Runner<Roster>) -> bool {
        let update = runner.bridge.poll_view();
        runner.views.dispatch(&mut runner.bridge, &update, &[]);
        if runner.views.take_menu() {
            runner.leave_game();
        }
        !matches!(runner.bridge, Driver::Choosing)
    }

    #[test]
    fn the_start_menu_starts_one_game_after_another() {
        let folder = tempfile::tempdir().unwrap();
        let diary = Rc::new(Diary::default());
        let for_views = diary.clone();
        let mut runner = App::<Roster>::new()
            .local_players(1)
            .player_data(Profile { color: 5, _pad: 0 })
            .players(1)
            .bot(|_, _| Default::default())
            .start_menu(StartWords::default())
            .saves("roster", 1)
            .save_folder(folder.path())
            .save_key(KeyCode::F5, "quick")
            .autosave("auto", Duration::from_secs(600), || Some(String::new()))
            .on_leave(|| {})
            .bitmap_font()
            .input(|_, _| Default::default())
            .view(Nothing)
            .scene_view(Writes(diary.clone()))
            .entity_view::<Avatar>(move || Alive(for_views.clone()))
            .into_runner(Args::default())
            .unwrap();
        assert!(matches!(runner.bridge, Driver::Choosing));
        assert!(!runner.go_back(), "Escape in the menu closes the window");

        let offline = |runner: &mut Runner<Roster>| {
            runner.enter(RunMode::Offline, None, 0).unwrap();
            for _ in 0..5 {
                runner.bridge.step(1);
                assert!(show(runner));
            }
            assert_eq!((runner.hotkeys.len(), runner.leave.is_some()), (1, true));
            runner.bridge.snapshot().unwrap().predicted().checksum()
        };
        let first = offline(&mut runner);
        assert_eq!(diary.now.get(), (0, true, true, true, 1));
        assert!(runner.go_back(), "Escape in the game");
        assert!(!show(&mut runner));
        assert_eq!(diary.now.get().4, 0, "the entity views end with the game");
        let auto = || SaveStore::at(folder.path(), "roster", 1).unwrap().list().unwrap().len();
        assert_eq!(auto(), 1, "the time since the last autosave is not lost");

        // A hosted game has none of what only an offline one has. Twice: the port and the room are free again.
        let port = std::net::TcpListener::bind("127.0.0.1:0").unwrap().local_addr().unwrap();
        for loads in 1..=2 {
            runner.enter(RunMode::Host { bind: port }, None, 0).unwrap();
            assert_eq!((runner.hotkeys.len(), runner.leave.is_some(), runner.parts.is_none()), (0, false, true));
            let end = Instant::now() + Duration::from_secs(10);
            loop {
                assert!(Instant::now() < end);
                std::thread::sleep(Duration::from_millis(5));
                let Driver::Joining(lobby) = &mut runner.bridge else {
                    show(&mut runner);
                    if diary.now.get().4 == 1 {
                        break;
                    }
                    continue;
                };
                match lobby.poll() {
                    Progress::Joined(joined) => runner.take_seat(*joined),
                    Progress::Failed(reason) => panic!("{reason}"),
                    Progress::Waiting => {}
                }
            }
            assert_eq!(diary.now.get(), (loads, false, false, true, 1));
            assert!(runner.go_back());
            assert!(!show(&mut runner) && runner.server.is_none());
        }
        assert_eq!(auto(), 1);

        assert_eq!(offline(&mut runner), first, "the same game from its first frame, with the data of the player");
        assert_eq!((diary.now.get(), diary.starts.get()), ((3, true, true, true, 1), 1));
    }

    /// How loud the left and the right side are after `pictures` 60ths of a second.
    fn hear(mixer: &RefCell<orr_audio::OfflineAudio>, pictures: usize, mut picture: impl FnMut()) -> [f32; 2] {
        let mut last = vec![0.0; 2 * 800];
        for _ in 0..pictures {
            picture();
            mixer.borrow_mut().render(&mut last).unwrap();
        }
        [0, 1].map(|side| last[last.len() - 100..].iter().skip(side).step_by(2).fold(0.0f32, |peak, v| peak.max(v.abs())))
    }

    /// The menu plays on the left side, the game on the right one.
    #[test]
    fn the_music_goes_from_the_menu_to_the_game_and_back() {
        let near = |heard: [f32; 2], expected: [f32; 2]| {
            assert!(heard.iter().zip(expected).all(|(heard, expected)| (heard - expected).abs() < 0.03), "heard {heard:?}, expected {expected:?}");
        };
        let run = |menu: Option<&str>, game: Option<&'static str>| {
            let side = |left, right| Clip::from_stereo(48_000, vec![[left, right]; 2400]).unwrap();
            let mut app = App::<Roster>::new()
                .players(1)
                .start_menu(StartWords::default())
                .sound("title", side(0.4, 0.0))
                .sound("level", side(0.0, 0.6))
                .bitmap_font()
                .input(|_, _| Default::default())
                .view(Nothing);
            if let Some(name) = menu {
                app = app.menu_music(name);
            }
            if let Some(name) = game {
                app = app.music(move |_| Some(name));
            }
            let mut runner = app.into_runner(Args::default()).unwrap();
            let mixer = Rc::new(RefCell::new(orr_audio::OfflineAudio::new_offline(Default::default(), 48_000).unwrap()));
            runner.views.set_sound_out(mixer.clone());
            (runner, mixer)
        };
        let in_menu = |runner: &mut Runner<Roster>| runner.views.menu_shown(1.0 / 60.0);
        let in_game = |runner: &mut Runner<Roster>| {
            runner.bridge.step(1);
            assert!(!runner.views.is_empty(), "the window would not ask the views");
            show(runner);
        };
        let leave = |runner: &mut Runner<Roster>| {
            assert!(runner.go_back());
            assert!(!show(runner));
        };

        let (mut runner, mixer) = run(Some("title"), Some("level"));
        near(hear(&mixer, 3, || in_menu(&mut runner)), [0.4, 0.0]);
        runner.enter(RunMode::Offline, None, 0).unwrap();
        // Half of the way: the sine of 45 degrees.
        near(hear(&mixer, 30, || in_game(&mut runner)), [0.283, 0.424]);
        near(hear(&mixer, 40, || in_game(&mut runner)), [0.0, 0.6]);
        leave(&mut runner);
        near(hear(&mixer, 30, || in_menu(&mut runner)), [0.283, 0.424]);
        near(hear(&mixer, 40, || in_menu(&mut runner)), [0.4, 0.0]);

        // The same track goes on.
        let (mut runner, mixer) = run(Some("title"), Some("title"));
        near(hear(&mixer, 3, || in_menu(&mut runner)), [0.4, 0.0]);
        runner.enter(RunMode::Offline, None, 0).unwrap();
        for _ in 0..10 {
            near(hear(&mixer, 1, || in_game(&mut runner)), [0.4, 0.0]);
        }
        leave(&mut runner);
        for _ in 0..10 {
            near(hear(&mixer, 1, || in_menu(&mut runner)), [0.4, 0.0]);
        }

        // A game without music.
        let (mut runner, mixer) = run(Some("title"), None);
        near(hear(&mixer, 3, || in_menu(&mut runner)), [0.4, 0.0]);
        runner.enter(RunMode::Offline, None, 0).unwrap();
        near(hear(&mixer, 70, || in_game(&mut runner)), [0.0, 0.0]);

        // A menu without music.
        let (mut runner, mixer) = run(None, Some("level"));
        near(hear(&mixer, 3, || in_menu(&mut runner)), [0.0, 0.0]);
        runner.enter(RunMode::Offline, None, 0).unwrap();
        near(hear(&mixer, 3, || in_game(&mut runner)), [0.0, 0.6]);
        leave(&mut runner);
        near(hear(&mixer, 10, || in_menu(&mut runner)), [0.0, 0.0]);
    }

    /// Two games on the same [`Screens`], each left with a pad.
    #[test]
    fn a_pad_goes_from_the_screens_to_the_start_menu() {
        struct Menus(Screens);
        impl crate::SceneView<Roster> for Menus {
            fn on_load(&mut self, _ctx: &mut ViewContext<'_, Roster>) {
                self.0.resume();
            }
            fn on_update(&mut self, ctx: &mut ViewContext<'_, Roster>) {
                self.0.serve_start_menu(ctx);
                self.0.draw(ctx.draw());
            }
        }
        for (args, from_menu) in [(Args::default(), true), (Args { ticks: Some(60), ..Args::default() }, false)] {
            let screens = Screens::playing(crate::Labels::default()).with_start_menu("LEFT TRIGGER: START MENU");
            let for_input = screens.clone();
            let mut runner = App::<Roster>::new()
                .start_menu(StartWords::default())
                .bitmap_font()
                .input(move |keys, _| for_input.input(keys, |_| Default::default()))
                .view(Nothing)
                .scene_view(Menus(screens.clone()))
                .into_runner(args)
                .unwrap();
            for _ in 0..if from_menu { 2 } else { 1 } {
                if from_menu {
                    runner.enter(RunMode::Offline, None, 0).unwrap();
                }
                let mut tap = |button| {
                    let mut goes_on = true;
                    for down in [true, false] {
                        runner.keys.apply_pad(crate::PadEvent::Button { pad: 0, button, down });
                        runner.local.send(&runner.keys, &mut runner.bridge);
                        runner.keys.ticked();
                        runner.bridge.step(1);
                        goes_on = show(&mut runner);
                        if !goes_on {
                            break;
                        }
                    }
                    goes_on
                };
                assert!(tap(crate::PadButton::LeftTrigger) && screens.is_playing(), "a free button in the game");
                assert!(tap(crate::PadButton::Start) && screens.is_paused());
                assert_eq!(tap(crate::PadButton::LeftTrigger), !from_menu, "to the menu, when there is one");
                runner.keys.apply_pad(crate::PadEvent::Button { pad: 0, button: crate::PadButton::LeftTrigger, down: false });
            }
        }
    }

    #[test]
    fn a_run_from_the_command_line_has_no_menu_to_go_back_to() {
        let args = Args { ticks: Some(5), ..Args::default() };
        let app = App::<Roster>::new().start_menu(StartWords::default()).bitmap_font().input(|_, _| Default::default()).view(Nothing);
        let mut runner = app.into_runner(args).unwrap();
        assert!(matches!(runner.bridge, Driver::Offline(_)) && !runner.go_back());
        assert!(show(&mut runner));
    }

    thread_local! {
        /// Stands for a change of the rules between a recording and its replay.
        static STEP: Cell<u32> = const { Cell::new(1) };
    }
    /// Counts what its player holds, and dies at 13.
    struct Counts;
    #[repr(C)]
    #[derive(Clone, Copy, bytemuck::Pod, bytemuck::Zeroable)]
    struct Total(u32);
    impl Game for Counts {
        type Input = u32;
        type Command = ();
        type Event = ();
        type Config = ();
        fn register(builder: &mut orr_ecs::ComponentRegistryBuilder) {
            builder.register_component::<Total>("Total");
        }
        fn setup(frame: &mut Frame, _config: &()) {
            let total = frame.spawn();
            frame.add(total, Total(0));
        }
        fn systems() -> Vec<Box<dyn orr_sim::System<Self>>> {
            fn count(ctx: &mut orr_sim::SimContext<Counts>) {
                let held = *ctx.inputs.input(PlayerSlot(0));
                for (_, (total,)) in ctx.frame.query::<(&mut Total,)>() {
                    total.0 += held * STEP.get();
                    assert_ne!(total.0, 13, "thirteen");
                }
            }
            orr_sim::fn_systems![count]
        }
    }

    fn counts(line: &str, folder: &Path) -> Result<Runner<Counts>, Error> {
        let words = line.split_whitespace().map(|word| if word.ends_with(".orrp") { folder.join(word).display().to_string() } else { word.to_string() });
        App::<Counts>::new()
            .start_menu(StartWords::default())
            .saves("counts", 1)
            .save_folder(folder.join("saves"))
            .save_key(KeyCode::F5, "quick")
            .autosave("auto", Duration::from_secs(600), || Some(String::new()))
            .bitmap_font()
            .input(|_, _| 0)
            .view(Nothing)
            .into_runner(Args::parse(words).unwrap())
    }

    fn hold(runner: &mut Runner<Counts>, held: u32, ticks: u32) {
        // A replay refuses it.
        assert_eq!(runner.bridge.set_input(PlayerSlot(0), held).is_ok(), runner.args.replay.is_none());
        runner.bridge.step(ticks);
    }

    fn total(runner: &Runner<Counts>) -> (u64, u32) {
        let snapshot = runner.bridge.snapshot().unwrap();
        (snapshot.tick(), snapshot.predicted().dense::<Total>().1[0].0)
    }

    fn session(runner: &Runner<Counts>) -> &PlaySession<Counts> {
        let Driver::Offline(bridge) = &runner.bridge else { panic!("an offline game") };
        bridge.host().session()
    }

    #[test]
    fn every_offline_game_of_a_run_is_recorded_and_plays_again() {
        let folder = tempfile::tempdir().unwrap();
        let there = |name: &str| folder.path().join(name).exists();
        let mut runner = counts("--record a.orrp", folder.path()).unwrap();
        assert!(matches!(runner.bridge, Driver::Choosing), "the player still gets the menu");
        runner.enter(RunMode::Offline, None, 0).unwrap();
        runner.keep_recording().unwrap();
        assert!(!there("a.orrp"), "nothing was played");
        hold(&mut runner, 1, 5);
        hold(&mut runner, 0, 60);

        // A restart begins another game, and the first one is not lost.
        runner.views.ask_restart();
        runner.change_session();
        hold(&mut runner, 2, 3);
        runner.leave_game();
        assert!(there("a.orrp") && there("a-2.orrp") && !there("a-3.orrp"));

        for (file, ticks, sum) in [("a.orrp", 65, 5), ("a-2.orrp", 3, 6)] {
            let mut replay = counts(&format!("--replay {file}"), folder.path()).unwrap();
            assert!(replay.menu.is_none() && replay.hotkeys.is_empty() && replay.parts.is_none(), "no menu, no saves, no restart");
            assert!(!folder.path().join("saves").exists());
            hold(&mut replay, 9, 1); // what is pressed now does not count
            replay.bridge.update(Duration::from_millis(100)); // it plays with the clock
            assert!(total(&replay).0 > 1);
            replay.bridge.step(100);
            assert_eq!((total(&replay), session(&replay).first_mismatch()), ((ticks, sum), None));
        }

        // `--ticks` after the end holds at the end, so that `--screenshot` gets its picture.
        assert_eq!(counts("--replay a.orrp --ticks 999", folder.path()).unwrap().args.ticks, Some(65));

        STEP.set(2);
        let mut changed = counts("--replay a.orrp", folder.path()).unwrap();
        let mut watch = ReplayWatch::default();
        assert_eq!(watch.look(session(&changed), "counts"), Some("counts - replay 0:00 / 0:01"));
        assert_eq!(watch.look(session(&changed), "counts"), None);
        changed.bridge.step(100);
        assert_eq!(watch.look(session(&changed), "counts"), Some("counts - replay 0:01 / 0:01 (different from tick 1)"));
        STEP.set(1);
    }

    #[test]
    fn the_keys_of_a_replay_wind_it_with_the_rules_of_this_build() {
        let folder = tempfile::tempdir().unwrap();
        let mut runner = counts("--record a.orrp --ticks 1", folder.path()).unwrap();
        hold(&mut runner, 1, 5);
        hold(&mut runner, 0, 395);
        runner.keep_recording().unwrap();

        fn press(replay: &mut Runner<Counts>, keys: &str) -> (u64, u32) {
            for key in keys.chars() {
                let code = match key {
                    'K' => KeyCode::KeyK,
                    'J' => KeyCode::KeyJ,
                    'L' => KeyCode::KeyL,
                    ',' => KeyCode::Comma,
                    _ => KeyCode::Period,
                };
                let wind = replay.wind_key(code).expect("a key of the replay");
                replay.winds.push(wind);
            }
            replay.wind_replay();
            total(replay)
        }
        // The rules changed: 2 for each tick, where the recording has 1.
        STEP.set(2);
        let mut replay = counts("--replay a.orrp", folder.path()).unwrap();
        assert_eq!(press(&mut replay, "L"), (60, 10));
        assert!(session(&replay).is_playing(), "a jump goes on");
        assert_eq!(session(&replay).first_mismatch(), Some(1));
        assert_eq!(press(&mut replay, "LLLL"), (300, 10), "from no recorded frame");
        assert_eq!(press(&mut replay, "JJJJ"), (60, 10));
        assert_eq!(press(&mut replay, "J"), (0, 0));
        assert_eq!(press(&mut replay, "J"), (0, 0));
        assert_eq!(press(&mut replay, ".."), (2, 4));
        assert!(replay.replay_held());
        assert_eq!(press(&mut replay, ","), (1, 2));
        assert_eq!(ReplayWatch::default().look(session(&replay), "counts"), Some("counts - replay 0:00 / 0:06, paused at tick 1 (different from tick 1)"));
        press(&mut replay, "K");
        assert!(!replay.replay_held());
        press(&mut replay, "K");
        assert!(replay.replay_held());
        // The end is no pause, and from there it plays again.
        assert_eq!(press(&mut replay, "LLLLLLLL"), (400, 10));
        assert!(!replay.replay_held() && !session(&replay).is_playing());
        assert_eq!(press(&mut replay, "."), (400, 10));
        assert_eq!(press(&mut replay, "K"), (0, 0));
        assert!(session(&replay).is_playing());
        STEP.set(1);

        // `--ticks`: the keys wait until the replay is there, and take it on from there.
        let mut replay = counts("--replay a.orrp --ticks 90", folder.path()).unwrap();
        assert_eq!(press(&mut replay, "L"), (0, 0));
        replay.bridge.step(90);
        assert_eq!(press(&mut replay, ","), (89, 5));
        assert_eq!(replay.pacer.advance(89, replay.replay_held()), Advance::Paused);
        press(&mut replay, "K");
        assert_eq!(replay.pacer.advance(89, replay.replay_held()), Advance::Realtime);

        replay.keys.set(KeyCode::ControlLeft, true);
        assert_eq!(replay.wind_key(KeyCode::KeyK), None);
        assert_eq!(counts("--replay a.orrp --screenshot a.png", folder.path()).unwrap().wind_key(KeyCode::KeyK), None);
        assert_eq!(counts("", folder.path()).unwrap().wind_key(KeyCode::KeyK), None, "a game has its own keys");
    }

    #[test]
    fn a_game_that_dies_is_recorded_with_the_tick_that_kills_it() {
        let folder = tempfile::tempdir().unwrap();
        let dies = |runner: &mut Runner<Counts>, ticks| catch_unwind(AssertUnwindSafe(|| hold(runner, 1, ticks))).is_err();
        let mut runner = counts("--record bug.orrp --ticks 100", folder.path()).unwrap();
        assert!(dies(&mut runner, 100));
        runner.keep_recording().unwrap();

        let mut replay = counts("--replay bug.orrp", folder.path()).unwrap();
        assert!(!dies(&mut replay, 12));
        assert_eq!(total(&replay), (12, 12));
        assert!(dies(&mut replay, 1));
    }

    /// Hosts a game of one player on this computer and waits until it runs.
    fn hosts(runner: &mut Runner<Counts>) {
        runner.enter(RunMode::Host { bind: "127.0.0.1:0".parse().unwrap() }, None, 0).unwrap();
        let joined = loop {
            let Driver::Joining(lobby) = &mut runner.bridge else { panic!("a window that joins") };
            match lobby.poll() {
                Progress::Joined(joined) => break joined,
                Progress::Failed(why) => panic!("{why}"),
                Progress::Waiting => std::thread::sleep(Duration::from_millis(2)),
            }
        };
        runner.take_seat(*joined);
    }

    /// The names of the lines that `--times` prints at the end.
    fn timed(runner: &mut Runner<Counts>) -> Vec<String> {
        let summary = runner.times.as_mut().unwrap().summary().unwrap_or_default();
        summary.lines().map(|line| line.split('\t').next().unwrap().to_string()).collect()
    }

    #[test]
    fn the_rules_of_an_offline_and_of_a_networked_game_are_timed_by_name() {
        let folder = tempfile::tempdir().unwrap();
        let mut runner = counts("--times", folder.path()).unwrap();
        runner.enter(RunMode::Offline, None, 0).unwrap();
        runner.time_rules();
        assert!(timed(&mut runner).is_empty(), "no tick yet");
        hold(&mut runner, 0, 5);
        assert_eq!(timed(&mut runner), ["tick", "  count"]);

        let mut runner = counts("--times", folder.path()).unwrap();
        hosts(&mut runner);
        while total(&runner).0 < 3 {
            std::thread::sleep(Duration::from_millis(2));
        }
        assert_eq!(timed(&mut runner), ["tick", "  count"]);
        assert!(counts("", folder.path()).unwrap().times.is_none());
    }

    #[test]
    fn every_networked_game_of_a_run_is_recorded_and_plays_again() {
        let folder = tempfile::tempdir().unwrap();
        let wait = || std::thread::sleep(Duration::from_millis(2));
        let mut runner = counts("--record net.orrp", folder.path()).unwrap();
        hosts(&mut runner);
        runner.bridge.set_input(PlayerSlot(0), 1).unwrap();
        while total(&runner).1 < 3 {
            wait();
        }
        runner.bridge.set_input(PlayerSlot(0), 0).unwrap();
        let end = total(&runner).0 + 30;
        while runner.bridge.snapshot().unwrap().verified_tick() < end {
            wait();
        }
        let (_, sum) = total(&runner);
        runner.leave_game();
        assert!(runner.tape.is_none());
        let mut replay = counts("--replay net.orrp", folder.path()).unwrap();
        replay.bridge.step(1000);
        let (tick, again) = total(&replay);
        assert!(tick >= end && again == sum && session(&replay).first_mismatch().is_none(), "{tick} {again}");

        // The next game of the window dies in a tick that only it has seen so far.
        hosts(&mut runner);
        runner.bridge.set_input(PlayerSlot(0), 1).unwrap();
        while runner.bridge.is_alive() {
            wait();
        }
        runner.keep_recording().unwrap();
        let mut replay = counts("--replay net-2.orrp", folder.path()).unwrap();
        assert!(catch_unwind(AssertUnwindSafe(|| replay.bridge.step(1000))).is_err());
        assert_eq!(total(&replay).1, 12, "the tick before the one that kills it");
        assert!(!folder.path().join("net-3.orrp").exists());
    }

    /// The run of the test below, in a process of its own: the crash report belongs to a process.
    #[test]
    fn crashing_child() {
        let (Ok(how), Some(folder)) = (std::env::var("ORR_CRASH_GAME"), std::env::var_os("ORR_CRASH_FOLDER")) else { return };
        let folder = Path::new(&folder);
        crate::crash::install(Place::File(folder.join("crash.txt")), "1").unwrap();
        let mut runner = counts("", folder).unwrap();
        if how == "network" {
            hosts(&mut runner);
            runner.bridge.set_input(PlayerSlot(0), 1).unwrap();
            while runner.bridge.is_alive() {
                std::thread::sleep(Duration::from_millis(2));
            }
            // The window goes on without its game, and the player leaves it for another one.
            runner.leave_game();
            runner.enter(RunMode::Offline, None, 0).unwrap();
            hold(&mut runner, 0, 5);
            runner.keep_crashed_game(false);
            return;
        }
        runner.enter(RunMode::Offline, None, 0).unwrap();
        hold(&mut runner, 1, 5);
        // A game that ends well leaves nothing.
        runner.keep_crashed_game(false);
        assert!(!folder.join("crash.orrp").exists());
        runner.views.ask_restart();
        runner.change_session();
        assert!(catch_unwind(AssertUnwindSafe(|| hold(&mut runner, 1, 100))).is_err());
        runner.keep_crashed_game(true);
    }

    #[test]
    fn a_game_that_dies_leaves_its_recording_beside_the_crash_report() {
        for how in ["here", "network"] {
            let folder = tempfile::tempdir().unwrap();
            let mut child = std::process::Command::new(std::env::current_exe().unwrap());
            child.args(["--exact", "app::tests::crashing_child", "--nocapture"]).env("ORR_CRASH_GAME", how).env("ORR_CRASH_FOLDER", folder.path());
            let output = child.output().unwrap();
            assert!(output.status.success(), "{how}: {}", String::from_utf8_lossy(&output.stderr));

            let report = std::fs::read_to_string(folder.path().join("crash.txt")).unwrap();
            assert!(report.contains("\nrecording crash.orrp\n") && report.contains("thirteen"), "{how}: {report}");
            let mut replay = counts("--replay crash.orrp", folder.path()).unwrap();
            assert!(catch_unwind(AssertUnwindSafe(|| replay.bridge.step(1000))).is_err(), "{how}");
            assert_eq!(total(&replay).1, 12, "{how}: the tick before the one that kills it");
        }
    }

    #[test]
    fn a_recording_that_cannot_be_written_or_played_stops_the_run_at_once() {
        let folder = tempfile::tempdir().unwrap();
        let fails = |line: &str| counts(line, folder.path()).err().expect(line).0;
        assert!(fails("--record none/a.orrp").contains("there is no folder"));
        std::fs::create_dir(folder.path().join("dir.orrp")).unwrap();
        assert!(fails("--record dir.orrp").contains("needs a file name"));
        assert!(fails("--replay none.orrp").contains("cannot read"));
        std::fs::write(folder.path().join("text.orrp"), "hello").unwrap();
        assert!(fails("--replay text.orrp").contains("not an ORRP"));

        let mut other = physics().build_bridge().unwrap();
        other.step(3);
        recording::keep(&recording::of(other.host().session()).unwrap(), &folder.path().join("other.orrp")).unwrap();
        assert!(fails("--replay other.orrp").contains("another game"));
    }
}

#[cfg(test)]
#[path = "level_tests.rs"]
mod level_tests;
