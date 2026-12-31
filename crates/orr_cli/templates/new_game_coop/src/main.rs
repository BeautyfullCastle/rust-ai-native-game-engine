//! Two players collect coins together: on one screen, or in two windows over the network.

use std::cell::Cell;
use std::path::PathBuf;
use std::rc::Rc;

use bytemuck::{Pod, Zeroable};
use orr_app::{
    fp_to_f32, solid_quad, Align, App, Burst, Bus, Camera, EntityView, Extracted, Extractor, FrameView, GraphicsWords, InputContext, InterpMode, KeyCode, KeyRow, KeyWords,
    Labels, Overlay, Popup, RenderItem, SceneView, Screen, ScreenRect, Screens, Shape, SoundRow, SoundWords, StartWords, Style, Transform2,
    Vec2, View2D, ViewContext, Volume,
};
use orr_reflect::{Reflect, TypeRegistry};
use orr_sim::{
    decode_pod, encode_pod, fn_systems, fp, player_signals, ComponentRegistryBuilder, Entity, Frame, Game, PlayerSignal, PlayerSlot, Players,
    SimCommand, SimContext, System, FP,
};

// ---- Simulation: the game rules. Use FP here, never f32, so every computer gets the same result. ----
//
// Over the network every window runs these rules. A window does not wait for the other player: it guesses the
// input, and when the real one arrives and differs, the engine goes back and runs the ticks again. The rules need
// nothing for this, as long as they use only the frame, the inputs, the commands and `ctx.rng()`.

const PLAYERS: u8 = 2;
const HALF: FP = fp!(4.5); // half of the field width and height
const STEP: FP = fp!(0.1); // how far a player moves in one tick
const REACH: FP = fp!(0.7); // a coin this close on both axes is touched
const SPAWN_EVERY: u64 = 40; // ticks between two new coins (60 ticks are one second)
const BIG_EVERY: u64 = 240; // ticks between two new big coins; a multiple of SPAWN_EVERY
const MAX_COINS: u32 = 6;
/// The players win when they have this many points together.
pub const GOAL: u32 = 30;

/// What one player presses: -1, 0 or 1 on each axis.
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug, Pod, Zeroable)]
pub struct Move {
    pub dx: i32,
    pub dy: i32,
}

/// Starts a new round. A command reaches the rules of every window in the same tick, like the inputs.
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Debug, Pod, Zeroable)]
pub struct Restart {
    pub unused: u32,
}

impl SimCommand for Restart {
    fn encode(&self, out: &mut Vec<u8>) {
        encode_pod(self, out);
    }

    fn decode(bytes: &[u8]) -> Option<Self> {
        decode_pod(bytes)
    }
}

#[repr(C)]
#[derive(Clone, Copy, PartialEq, Debug, Pod, Zeroable, Reflect)]
pub struct Pos {
    pub x: FP,
    pub y: FP,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Reflect)]
pub struct Player {
    pub slot: u32, // whose input moves it: 0 or 1
    pub points: u32,
    pub away: u32, // 1 while the player has no connection
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Reflect)]
pub struct Coin {
    pub value: u32, // for each player who takes it
    pub hands: u32, // how many players must touch it at the same time
}

/// Event: a coin was collected. The rules tell the window what happened, and the window plays the sound and shows the effects.
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Debug, Pod, Zeroable)]
pub struct Picked {
    pub at: Pos,
    pub value: u64,
}

pub struct Together;

impl Game for Together {
    type Input = Move;
    type Command = Restart;
    type Event = Picked;
    type Config = ();

    fn register(builder: &mut ComponentRegistryBuilder) {
        builder.register_component::<Pos>("Pos");
        builder.register_component::<Player>("Player");
        builder.register_component::<Coin>("Coin");
    }

    // The players and the first coins are in scenes/level.scene.yaml.
    fn setup(_frame: &mut Frame, _config: &()) {}

    fn systems() -> Vec<Box<dyn System<Self>>> {
        let mut systems = vec![player_signals::<Self>()]; // calls `on_player` below
        systems.extend(fn_systems![restart, spawn_coins, move_players, collect_coins]); // run in this order every tick
        systems
    }
}

impl Players for Together {
    type Player = (); // what a window can tell about its player when it joins, such as a color: `App::player_data`

    /// A player joined, lost the connection, came back or was removed.
    fn on_player(frame: &mut Frame, signal: PlayerSignal<()>) {
        let away = match signal {
            PlayerSignal::Added { .. } | PlayerSignal::Reconnected { .. } => 0,
            PlayerSignal::Disconnected { .. } | PlayerSignal::Removed { .. } => 1,
        };
        for (_, (player,)) in frame.query::<(&mut Player,)>() {
            if player.slot == u32::from(signal.slot().0) {
                player.away = away;
            }
        }
    }
}

fn is_won(frame: &mut Frame) -> bool {
    frame.query::<(&Player,)>().map(|(_, (player,))| player.points).sum::<u32>() >= GOAL
}

/// Any player can start a new round. The players stay where they are.
fn restart(ctx: &mut SimContext<Together>) {
    if ctx.inputs.commands().is_empty() {
        return;
    }
    let coins: Vec<Entity> = ctx.frame.query::<(&Coin,)>().map(|(coin, _)| coin).collect();
    for coin in coins {
        ctx.frame.despawn(coin);
    }
    for (_, (player,)) in ctx.frame.query::<(&mut Player,)>() {
        player.points = 0;
    }
}

fn spawn_coins(ctx: &mut SimContext<Together>) {
    if ctx.tick % SPAWN_EVERY != 0 || is_won(ctx.frame) {
        return;
    }
    let big_ones = ctx.frame.query::<(&Coin,)>().filter(|(_, (coin,))| coin.hands > 1).count() as u32;
    let small_ones = ctx.frame.count::<Coin>() - big_ones;
    // One big coin at a time, and it takes no place of a small one: a player who is alone for a while can go on.
    let coin = if ctx.tick % BIG_EVERY == 0 && big_ones == 0 {
        Coin { value: 3, hands: 2 }
    } else if small_ones < MAX_COINS - 1 {
        Coin { value: 1, hands: 1 }
    } else {
        return;
    };
    // Random numbers come from the game state, so every window places the same coins.
    let edge = HALF - fp!(0.5);
    let x = ctx.rng().range_fp(-edge, edge);
    let y = ctx.rng().range_fp(-edge, edge);
    let entity = ctx.frame.spawn();
    ctx.frame.add(entity, Pos { x, y });
    ctx.frame.add(entity, coin);
}

fn move_players(ctx: &mut SimContext<Together>) {
    let inputs = ctx.inputs;
    for (_, (pos, player)) in ctx.frame.query::<(&mut Pos, &Player)>() {
        if player.away != 0 || player.slot >= u32::from(inputs.player_count()) {
            continue;
        }
        let input = inputs.input(PlayerSlot(player.slot as u8));
        let (dx, dy) = (input.dx.clamp(-1, 1), input.dy.clamp(-1, 1)); // input may come from another computer
        pos.x = (pos.x + STEP.mul_int(dx)).clamp(-HALF, HALF);
        pos.y = (pos.y + STEP.mul_int(dy)).clamp(-HALF, HALF);
    }
}

fn collect_coins(ctx: &mut SimContext<Together>) {
    if is_won(ctx.frame) {
        return;
    }
    let coins: Vec<(Entity, Pos, Coin)> = ctx.frame.query::<(&Pos, &Coin)>().map(|(entity, (pos, coin))| (entity, *pos, *coin)).collect();
    let players: Vec<(Entity, Pos)> =
        ctx.frame.query::<(&Pos, &Player)>().filter(|(_, (_, player))| player.away == 0).map(|(entity, (pos, _))| (entity, *pos)).collect();
    for (entity, at, coin) in coins {
        let near = |pos: &Pos| (pos.x - at.x).abs() < REACH && (pos.y - at.y).abs() < REACH;
        // As many players as the coin needs take it. The others get nothing from it.
        let takers: Vec<Entity> = players.iter().filter(|(_, pos)| near(pos)).map(|(player, _)| *player).take(coin.hands as usize).collect();
        if takers.is_empty() || takers.len() < coin.hands as usize {
            continue;
        }
        for taker in takers {
            if let Some(player) = ctx.frame.get_mut::<Player>(taker) {
                player.points += coin.value;
            }
        }
        ctx.frame.despawn(entity);
        ctx.emit(Picked { at, value: coin.value.into() });
    }
}

/// The names the scene file uses; they match `register` above.
pub fn scene_types(types: &mut TypeRegistry) {
    types.register_component::<Pos>("Pos");
    types.register_component::<Player>("Player");
    types.register_component::<Coin>("Coin");
}

// ---- View: draws the game state and never changes it. f32 is fine here. ----

const FIELD: [f32; 4] = [0.09, 0.10, 0.15, 1.0];
const COLORS: [[f32; 4]; PLAYERS as usize] = [[0.35, 0.70, 0.95, 1.0], [0.95, 0.55, 0.30, 1.0]];
const AWAY: [f32; 4] = [0.5, 0.5, 0.5, 0.5];
const COIN: [f32; 4] = [1.0, 0.85, 0.25, 1.0];
const BIG_COIN: [f32; 4] = [0.45, 0.90, 0.50, 1.0];
const SPARK: [f32; 3] = [1.0, 0.85, 0.25];

fn color_of(player: &Player) -> [f32; 4] {
    if player.away != 0 {
        return AWAY;
    }
    COLORS[player.slot as usize % COLORS.len()]
}

struct Look;

impl Extractor for Look {
    fn extract(&self, frame: FrameView<'_>, out: &mut Vec<Extracted>) {
        for (entity, pos) in frame.iter::<Pos>() {
            let (shape, size, color) = match (frame.get::<Player>(entity), frame.get::<Coin>(entity)) {
                (Some(player), _) => (Shape::Quad, 0.4, color_of(player)),
                (None, Some(coin)) if coin.hands > 1 => (Shape::Circle, 0.45, BIG_COIN),
                _ => (Shape::Circle, 0.25, COIN),
            };
            out.push(Extracted {
                entity,
                transform: Transform2::new(Vec2::new(fp_to_f32(pos.x), fp_to_f32(pos.y)), 0.0),
                mode: InterpMode::Prediction, // smooth movement between two ticks
                style: Style { shape, size, half_y: 0.0, color },
            });
        }
    }
}

impl View2D for Look {
    fn camera(&self, _frame: FrameView<'_>) -> Camera {
        Camera::new([0.0, 0.0], 5.5)
    }

    fn backdrop(&self, _frame: FrameView<'_>, out: &mut Vec<RenderItem>) {
        out.push(solid_quad([0.0, 0.0], [4.5, 4.5], FIELD));
    }
}

/// The name over a player. There is one view for each entity with a `Player`.
#[derive(Default)]
pub struct NameTag;

impl EntityView<Together> for NameTag {
    /// `pose` is where the player is drawn, between two ticks.
    fn on_update(&mut self, ctx: &mut ViewContext<'_, Together>, entity: Entity, pose: Option<Transform2>) {
        let (Some(pose), Some(player)) = (pose, ctx.predicted().get::<Player>(entity).copied()) else { return };
        let alone = ctx.local_players().len() == 1;
        let name = if alone && ctx.is_local(PlayerSlot(player.slot as u8)) { "YOU".to_string() } else { format!("P{}", player.slot + 1) };
        let size = 14.0 * ctx.ui_scale();
        ctx.draw().label([pose.pos.x, pose.pos.y + 0.5], size, color_of(&player), &name);
    }
}

/// The points in the top left corner, and the pause and win screens.
pub struct Hud {
    screens: Screens,
    /// `true` while this window has one player, as over the network. `read_input` then gives it all controls.
    alone: Rc<Cell<bool>>,
    /// This window asked for a new round, and the rules have not started it yet.
    asked: bool,
}

impl Hud {
    pub fn new(screens: Screens, alone: Rc<Cell<bool>>) -> Self {
        Self { screens, alone, asked: false }
    }
}

impl SceneView<Together> for Hud {
    /// The music plays from the first picture on, also on the pause screen, until the window closes.
    fn on_start(&mut self, ctx: &mut ViewContext<'_, Together>) {
        ctx.audio().play_named_with("theme", 1.0, true); // full volume, in a loop
    }

    /// Another game from the start menu: the screens of the last one are over.
    fn on_load(&mut self, _ctx: &mut ViewContext<'_, Together>) {
        self.screens.resume();
        self.asked = false;
    }

    fn on_update(&mut self, ctx: &mut ViewContext<'_, Together>) {
        self.alone.set(ctx.local_players().len() == 1);
        // The verified frame has the real inputs of all players, so these points never go back.
        let Some(frame) = ctx.verified() else { return };
        let mut players: Vec<Player> = frame.iter::<Player>().map(|(_, player)| *player).collect();
        players.sort_by_key(|player| player.slot);
        let points: u32 = players.iter().map(|player| player.points).sum();
        let scale = ctx.ui_scale();
        ctx.draw().text([16.0 * scale, 14.0 * scale], 24.0 * scale, COIN, &format!("Together {points} / {GOAL}"));
        for (line, player) in players.iter().enumerate() {
            let mut text = format!("Player {}: {}", player.slot + 1, player.points);
            if player.away != 0 {
                text += " (away)";
            } else if self.alone.get() && ctx.is_local(PlayerSlot(player.slot as u8)) {
                text += " (you)";
            }
            let y = (46.0 + 26.0 * line as f32) * scale;
            ctx.draw().text([16.0 * scale, y], 18.0 * scale, color_of(player), &text);
        }

        self.screens.serve_start_menu(ctx);
        if ctx.connection_lost() {
            // On the pause screen the left trigger goes to the start menu, whatever screen was open.
            self.screens.resume();
            self.screens.pause();
            let has_menu = ctx.has_start_menu();
            draw_connection_lost(ctx.draw(), has_menu);
            return; // the game stands still from now on, so no screen of it is of use
        }
        if self.screens.take_restart() {
            self.asked = ctx.send_command(Restart { unused: 0 }).is_ok();
        }
        if points < GOAL {
            self.asked = false;
            if self.screens.screen() == Screen::Win {
                self.screens.resume(); // the other player started a new round
            }
        } else if !self.asked {
            self.screens.win();
        }
        self.screens.serve_graphics(ctx);
        self.screens.serve_sound(ctx);
        self.screens.draw(ctx.draw());
    }
}

/// Over the network: the host closed the game, or this window lost its connection.
fn draw_connection_lost(overlay: &mut Overlay, has_menu: bool) {
    let (screen, scale) = (overlay.screen_rect(), overlay.ui_scale());
    overlay.panel(screen, [0.0, 0.0, 0.0, 0.6]);
    let mut area = ScreenRect::new(24.0 * scale, screen.h * 0.35, (screen.w - 48.0 * scale).max(0.0), 0.0);
    // A window that `--connect` opened has no menu to go back to.
    let escape = if has_menu { "Press Escape or the left trigger to go back to the menu." } else { "Press Escape to close this window." };
    let lines = [(40.0, "CONNECTION LOST"), (20.0, "The host closed the game, or the network failed."), (20.0, escape)];
    for (size, text) in lines {
        let [_, used] = overlay.text_box(area, size * scale, [1.0; 4], text, Align::Center);
        area.y += used + 12.0 * scale;
    }
}

/// The controls of one player. On one screen player 1 has W A S D or the second gamepad, and player 2 has the arrow keys
/// or the first gamepad. A player who is `alone` in the window can use all of them (then `slot` is 0).
pub fn read_input(keys: &InputContext, slot: PlayerSlot, alone: bool) -> Move {
    let wasd = (keys.axis(&[KeyCode::KeyA], &[KeyCode::KeyD]), keys.axis(&[KeyCode::KeyS], &[KeyCode::KeyW]));
    let arrows = (keys.axis(&[KeyCode::ArrowLeft], &[KeyCode::ArrowRight]), keys.axis(&[KeyCode::ArrowDown], &[KeyCode::ArrowUp]));
    let (pad_1, pad_2) = (keys.pad_stick(0), keys.pad_stick(1));
    let mut used = Vec::new();
    if alone || slot.0 == 0 {
        used.extend([wasd, (pad_2.x, pad_2.y)]);
    }
    if alone || slot.0 == 1 {
        used.extend([arrows, (pad_1.x, pad_1.y)]);
    }
    let sum = |axis: fn(&(i32, i32)) -> i32| used.iter().map(axis).sum::<i32>().clamp(-1, 1);
    Move { dx: sum(|stick| stick.0), dy: sum(|stick| stick.1) }
}

/// The pause screen (P). On it G opens the graphics settings, V the sound settings and C the keys.
/// `Screens::new` in place of `Screens::playing` starts with a title screen. `Labels` holds the words.
pub fn screens() -> Screens {
    let volumes = [
        SoundRow::new(Volume::Master, "ALL"),
        SoundRow::new(Volume::Bus(Bus::Music), "MUSIC"),
        SoundRow::new(Volume::Bus(Bus::Effects), "EFFECTS").sample("pickup"), // heard after each change
    ];
    // The keys the players can change. `read_input` keeps reading the ones written here; add a row for each key you add there.
    let keys = [
        KeyRow::new(KeyCode::KeyW, "PLAYER 1 UP"),
        KeyRow::new(KeyCode::KeyS, "PLAYER 1 DOWN"),
        KeyRow::new(KeyCode::KeyA, "PLAYER 1 LEFT"),
        KeyRow::new(KeyCode::KeyD, "PLAYER 1 RIGHT"),
        KeyRow::new(KeyCode::ArrowUp, "PLAYER 2 UP"),
        KeyRow::new(KeyCode::ArrowDown, "PLAYER 2 DOWN"),
        KeyRow::new(KeyCode::ArrowLeft, "PLAYER 2 LEFT"),
        KeyRow::new(KeyCode::ArrowRight, "PLAYER 2 RIGHT"),
        KeyRow::pause(KeyCode::KeyP, "PAUSE"),
    ];
    // Escape leaves the game: back to the start menu, or out of a window that `--host` or `--connect` opened.
    let labels = Labels { paused_hint: format!("ESC: LEAVE   {}", Labels::default().paused_hint), ..Labels::default() };
    Screens::playing(labels)
        .with_graphics(GraphicsWords::default())
        .with_sound(&volumes, SoundWords::default())
        .with_keys(&keys, KeyWords::default())
        .with_start_menu("LEFT TRIGGER: START MENU") // a click on it works too; only in a game from the start menu
}

/// A data file of the game: next to the program (`orr pack`), else in the project folder (`cargo run`).
/// `orr pack` copies the folders `scenes` and `assets`.
fn data_file(path: &str) -> PathBuf {
    let program_folder = std::env::current_exe().ok().and_then(|exe| exe.parent().map(PathBuf::from)).unwrap_or_default();
    let beside = program_folder.join(path);
    match std::env::var_os("CARGO_MANIFEST_DIR") {
        Some(project) if !beside.is_file() => PathBuf::from(project).join(path),
        _ => beside,
    }
}

fn main() -> Result<(), orr_app::Error> {
    let level = data_file("scenes/level.scene.yaml");
    let screens = screens();
    let (for_input, for_pause, for_leave) = (screens.clone(), screens.clone(), screens.clone());
    let alone = Rc::new(Cell::new(false));
    let for_hud = alone.clone();
    App::<Together>::new()
        .scene(level, scene_types)
        .start_menu(StartWords::default()) // on this computer, host, or join; Escape in the game comes back here; the words can be changed
        .remember_join("{{name}}") // the last host and the seat there, to come back after a lost connection
        .local_players(PLAYERS) // on one screen; over the network each window has one of them
        .pause_when(move || for_pause.is_paused()) // over the network the game goes on: the other player still plays
        .on_leave(move || {
            for_leave.pause(); // when the players go to another window
        })
        .input(move |keys, slot| for_input.input(keys, |keys| read_input(keys, slot, alone.get())))
        .view(Look)
        .entity_view::<Player>(NameTag::default) // the names over the players
        .remember_keys("{{name}}", &screens) // the keys the players chose, for the next run
        .scene_view(Hud::new(screens, for_hud))
        .sound_file("pickup", data_file("assets/pickup.wav")) // WAV or Ogg Vorbis
        .on_event_sound(|_: &Picked| Some("pickup"))
        // Dots that fly apart, more of them for a big coin. A burst that a window guessed wrong goes away by itself.
        .on_event_burst(|picked: &Picked| Some(Burst::flat([fp_to_f32(picked.at.x), fp_to_f32(picked.at.y)], SPARK).count(12 * picked.value as u32)))
        // The points it gave, rising from the same place.
        .on_event_popup(|picked: &Picked| Some(Popup::flat([fp_to_f32(picked.at.x), fp_to_f32(picked.at.y) + 0.3], SPARK, format!("+{}", picked.value))))
        .sound_file("theme", data_file("assets/theme.ogg"))
        .sound_bus("theme", Bus::Music) // the MUSIC row of the sound settings
        .bus_volume(Bus::Music, 0.5) // until the players choose another volume
        .remember_audio("{{name}}") // the volumes, for the next run
        .title("{{name}}")
        .icon(data_file("assets/icon.png"))
        .remember_window("{{name}}") // the window size, full screen, vertical sync and the frame limit, for the next run
        .crash_report("{{name}}", env!("CARGO_PKG_VERSION"))
        .run()
}

#[cfg(test)]
mod tests; // src/tests.rs
