//! Move the blue square with the arrow keys, W A S D or a gamepad and collect the yellow coins.

use std::path::PathBuf;
use std::time::Duration;

use bytemuck::{Pod, Zeroable};
use orr_app::{
    fp_to_f32, solid_quad, Anchor, App, Burst, Bus, Camera, Extracted, Extractor, FrameView, GraphicsWords, InputContext, InterpMode, KeyCode, KeyRow,
    KeyWords, Labels, Picture, RenderItem, SaveNotice, SaveWords, SceneView, Screens, Shape, SoundRow, SoundWords, Style, Transform2, Vec2,
    View2D, ViewContext, Volume,
};
use orr_reflect::{Reflect, TypeRegistry};
use orr_sim::{fn_systems, fp, ComponentRegistryBuilder, Entity, Frame, Game, PlayerSlot, SimContext, System, FP};

// ---- Simulation: the game rules. Use FP here, never f32, so every computer gets the same result. ----

const HALF: FP = fp!(4.5); // half of the field width and height
const STEP: FP = fp!(0.1); // how far the player moves in one tick
const REACH: FP = fp!(0.7); // a coin this close on both axes is collected
const SPAWN_EVERY: u64 = 30; // ticks between two new coins (60 ticks are one second)
const MAX_COINS: u32 = 5;

/// What the player presses: -1, 0 or 1 on each axis.
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug, Pod, Zeroable)]
pub struct Move {
    pub dx: i32,
    pub dy: i32,
}

#[repr(C)]
#[derive(Clone, Copy, PartialEq, Debug, Pod, Zeroable, Reflect)]
pub struct Pos {
    pub x: FP,
    pub y: FP,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Reflect)]
pub struct Score {
    pub points: u32,
}

/// Marks an entity as a coin.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Reflect)]
pub struct Coin {
    pub value: u32,
}

/// Event: a coin was collected. The rules tell the window what happened, and the window plays the sound and shows the burst.
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Debug, Pod, Zeroable)]
pub struct Picked {
    pub at: Pos,
    pub value: u64,
}

pub struct Collect;

impl Game for Collect {
    type Input = Move;
    type Command = ();
    type Event = Picked;
    type Config = ();

    fn register(builder: &mut ComponentRegistryBuilder) {
        builder.register_component::<Pos>("Pos");
        builder.register_component::<Score>("Score");
        builder.register_component::<Coin>("Coin");
    }

    // The player and the first coins are in scenes/level.scene.yaml.
    fn setup(_frame: &mut Frame, _config: &()) {}

    fn systems() -> Vec<Box<dyn System<Self>>> {
        fn_systems![spawn_coins, move_player, collect_coins] // run in this order every tick
    }
}

fn spawn_coins(ctx: &mut SimContext<Collect>) {
    if ctx.tick % SPAWN_EVERY != 0 || ctx.frame.count::<Coin>() >= MAX_COINS {
        return;
    }
    // Random numbers come from the game state, so a replay places the same coins.
    let edge = HALF - fp!(0.5);
    let x = ctx.rng().range_fp(-edge, edge);
    let y = ctx.rng().range_fp(-edge, edge);
    let coin = ctx.frame.spawn();
    ctx.frame.add(coin, Pos { x, y });
    ctx.frame.add(coin, Coin { value: 1 });
}

fn move_player(ctx: &mut SimContext<Collect>) {
    let input = *ctx.inputs.input(PlayerSlot(0));
    let (dx, dy) = (input.dx.clamp(-1, 1), input.dy.clamp(-1, 1)); // input may come from another computer
    for (_, (pos, _)) in ctx.frame.query::<(&mut Pos, &Score)>() {
        pos.x = (pos.x + STEP.mul_int(dx)).clamp(-HALF, HALF);
        pos.y = (pos.y + STEP.mul_int(dy)).clamp(-HALF, HALF);
    }
}

fn collect_coins(ctx: &mut SimContext<Collect>) {
    let coins: Vec<(Entity, Pos, u32)> = ctx.frame.query::<(&Pos, &Coin)>().map(|(entity, (pos, coin))| (entity, *pos, coin.value)).collect();
    let mut taken: Vec<(Entity, Picked)> = Vec::new();
    for (_, (pos, score)) in ctx.frame.query::<(&Pos, &mut Score)>() {
        for &(coin, at, value) in &coins {
            if (pos.x - at.x).abs() < REACH && (pos.y - at.y).abs() < REACH {
                score.points += value;
                taken.push((coin, Picked { at, value: value.into() }));
            }
        }
    }
    for (coin, picked) in taken {
        ctx.frame.despawn(coin);
        ctx.emit(picked);
    }
}

/// The names the scene file uses; they match `register` above.
fn scene_types(types: &mut TypeRegistry) {
    types.register_component::<Pos>("Pos");
    types.register_component::<Score>("Score");
    types.register_component::<Coin>("Coin");
}

// ---- View: draws the game state and never changes it. f32 is fine here. ----

const FIELD: [f32; 4] = [0.09, 0.10, 0.15, 1.0];
const COIN: [f32; 4] = [1.0, 0.85, 0.25, 1.0]; // the color of the score
const SPARK: [f32; 3] = [1.0, 0.85, 0.25];
const AS_PAINTED: [f32; 4] = [1.0; 4]; // another color tints a picture
const COIN_CELLS: u16 = 8; // drawings side by side in assets/coin.png

struct Look;

impl Extractor for Look {
    fn extract(&self, frame: FrameView<'_>, out: &mut Vec<Extracted>) {
        for (entity, pos) in frame.iter::<Pos>() {
            // The names are those of `image_file` in `main`. `Shape::Quad` and `Shape::Circle` need no image.
            let (picture, size) = match frame.get::<Coin>(entity) {
                // The next drawing every 6 ticks. The coin stops with the game, because the tick does.
                Some(_) => (Picture::new("coin").cell(COIN_CELLS, 1, frame.tick() / 6), 0.27),
                None => (Picture::new("player"), 0.42),
            };
            out.push(Extracted {
                entity,
                transform: Transform2::new(Vec2::new(fp_to_f32(pos.x), fp_to_f32(pos.y)), 0.0),
                mode: InterpMode::Prediction, // smooth movement between two ticks
                style: Style { shape: Shape::Picture(picture), size, half_y: 0.0, color: AS_PAINTED }, // `size` is half the width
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

/// The score in the top left corner, and the pause screen.
pub struct Hud(pub Screens);

impl SceneView<Collect> for Hud {
    /// The music plays from the first picture on, also on the pause screen, until the window closes.
    fn on_start(&mut self, ctx: &mut ViewContext<'_, Collect>) {
        ctx.audio().play_named_with("theme", 1.0, true); // full volume, in a loop
    }

    fn on_update(&mut self, ctx: &mut ViewContext<'_, Collect>) {
        let Some(frame) = ctx.verified() else { return };
        let points: u32 = frame.iter::<Score>().map(|(_, score)| score.points).sum();
        let scale = ctx.ui_scale();
        ctx.draw().text([16.0 * scale, 14.0 * scale], 24.0 * scale, COIN, &format!("Score {points}"));
        if self.0.take_restart() {
            ctx.restart_game(); // back to the start of the level
        }
        // What a save or a load did, for a moment.
        if let Some(notice) = ctx.save_notice() {
            let text = match notice {
                SaveNotice::Saved { .. } => "Saved".to_string(),
                SaveNotice::Loaded { .. } => "Loaded".to_string(),
                SaveNotice::Failed(why) => format!("Not saved or loaded: {why}"),
            };
            ctx.draw().text_anchored(Anchor::Bottom, [0.0, -18.0 * scale], 20.0 * scale, [1.0; 4], &text);
        }
        self.0.serve_saves(ctx, &format!("SCORE {points}")); // the text of a new save in the list
        self.0.serve_graphics(ctx);
        self.0.serve_sound(ctx);
        self.0.draw(ctx.draw());
    }

    /// A save was loaded: close the menu and play on from there.
    fn on_load(&mut self, _ctx: &mut ViewContext<'_, Collect>) {
        self.0.resume();
    }
}

/// The keyboard, or the left stick or D-pad of the first gamepad.
pub fn read_input(keys: &InputContext) -> Move {
    let pad = keys.pad_stick(0);
    let dx = pad.x + keys.axis(&[KeyCode::KeyA, KeyCode::ArrowLeft], &[KeyCode::KeyD, KeyCode::ArrowRight]);
    let dy = pad.y + keys.axis(&[KeyCode::KeyS, KeyCode::ArrowDown], &[KeyCode::KeyW, KeyCode::ArrowUp]);
    Move { dx: dx.clamp(-1, 1), dy: dy.clamp(-1, 1) }
}

/// The pause screen (P). On it S saves the game and L loads a save. G opens the graphics settings, V the sound settings and C the keys.
/// `Screens::new` in place of `Screens::playing` starts with a title screen. `Labels` holds the words.
/// The docs of `orr_app::Screens` list the other menus, such as the one for the mouse.
pub fn screens() -> Screens {
    let volumes = [
        SoundRow::new(Volume::Master, "ALL"),
        SoundRow::new(Volume::Bus(Bus::Music), "MUSIC"),
        SoundRow::new(Volume::Bus(Bus::Effects), "EFFECTS").sample("pickup"), // heard after each change
    ];
    // The keys the player can change. `read_input` keeps reading the ones written here; add a row for each key you add there.
    // The arrow keys have no row, so they always work unless the player picks one for a row.
    let keys = [
        KeyRow::new(KeyCode::KeyW, "UP"),
        KeyRow::new(KeyCode::KeyS, "DOWN"),
        KeyRow::new(KeyCode::KeyA, "LEFT"),
        KeyRow::new(KeyCode::KeyD, "RIGHT"),
        KeyRow::pause(KeyCode::KeyP, "PAUSE"),
    ];
    Screens::playing(Labels::default())
        .with_saves(&[("slot1", "SLOT 1"), ("slot2", "SLOT 2"), ("slot3", "SLOT 3")], SaveWords::default())
        .with_graphics(GraphicsWords::default())
        .with_sound(&volumes, SoundWords::default())
        .with_keys(&keys, KeyWords::default())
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

/// The version of the saves. Raise it when an old save no longer fits the game, for example after you add or change a
/// component. Old saves are then refused, unless `App::migrate_saves` converts them.
const SAVE_VERSION: u32 = 1;

fn main() -> Result<(), orr_app::Error> {
    let level = data_file("scenes/level.scene.yaml");
    let screens = screens();
    let (for_input, for_pause, for_leave, for_autosave) = (screens.clone(), screens.clone(), screens.clone(), screens.clone());
    App::<Collect>::new()
        .scene(level, scene_types)
        .pause_when(move || for_pause.is_paused())
        .on_leave(move || {
            for_leave.pause(); // when the player goes to another window
        })
        .input(move |keys, _slot| for_input.input(keys, read_input))
        .view(Look)
        .image_file("player", data_file("assets/player.png"))
        .image_file("coin", data_file("assets/coin.png"))
        .remember_keys("{{name}}", &screens) // the keys the player chose, for the next run
        .scene_view(Hud(screens))
        .saves("{{name}}", SAVE_VERSION)
        .autosave("auto", Duration::from_secs(30), move || {
            // Also when the player closes the window. The text is empty: the list shows the slot and its age.
            (for_autosave.is_playing() || for_autosave.is_paused()).then(String::new)
        })
        .keep_autosaves(3) // the two before the newest are `auto-2` and `auto-3`
        .sound_file("pickup", data_file("assets/pickup.wav")) // WAV or Ogg Vorbis
        .on_event_sound(|_: &Picked| Some("pickup"))
        .on_event_burst(|picked: &Picked| Some(Burst::flat([fp_to_f32(picked.at.x), fp_to_f32(picked.at.y)], SPARK))) // dots that fly apart
        .sound_file("theme", data_file("assets/theme.ogg"))
        .sound_bus("theme", Bus::Music) // the MUSIC row of the sound settings
        .bus_volume(Bus::Music, 0.5) // until the player chooses another volume
        .remember_audio("{{name}}") // the volumes, for the next run
        .title("{{name}}")
        .icon(data_file("assets/icon.png"))
        .remember_window("{{name}}") // the window size, full screen, vertical sync and the frame limit, for the next run
        .crash_report("{{name}}", env!("CARGO_PKG_VERSION"))
        .run()
}

#[cfg(test)]
mod tests; // src/tests.rs
