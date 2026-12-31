//! Roll the blue ball with the arrow keys, W A S D or a gamepad, push the crates around and collect the gold gems.

use std::path::PathBuf;
use std::time::Duration;

use bytemuck::{Pod, Zeroable};
use orr_app::{
    fp_to_f32, fp_to_transform3, Anchor, App, Burst, Bus, Camera3D, Extracted3, Extractor3, FrameView, GraphicsWords, InputContext, InterpMode, KeyCode,
    KeyRow, KeyWords, Labels, RenderItem3, SaveNotice, SaveWords, SceneView, Screens, Shape3, SoundRow, SoundWords, Style3, View3D,
    ViewContext, Volume,
};
use orr_physics3d::{Body, Collider, PhysicsSystem, BODY_STATIC, SHAPE_BOX, SHAPE_CAPSULE, SHAPE_SPHERE};
use orr_reflect::TypeRegistry;
use orr_sim::{fn_systems, fp, ComponentRegistryBuilder, Entity, FPVec3, Frame, Game, PlayerSlot, SimContext, System, FP};

// ---- Simulation: the game rules. Use FP here, never f32, so every computer gets the same result. ----

const PUSH: FP = fp!(0.3); // speed the keys add in one tick (60 ticks are one second)
const TOP_SPEED: FP = fp!(7); // the keys add no speed above this, on each axis
const REACH: FP = fp!(0.9); // a gem whose center is this close to the ball's center is collected

// The collision layer of a body says what it is. Everything else is on layer 1.
const PLAYER_LAYER: u32 = 2;
const GEM_LAYER: u32 = 4; // gems have `mask: 0` in the level, so nothing bumps into them

/// What the player presses: -1, 0 or 1 to the right (x) and toward the camera (z).
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Eq, Default, Debug, Pod, Zeroable)]
pub struct Move {
    pub dx: i32,
    pub dz: i32,
}

/// One number for the whole game, not for one entity.
#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
pub struct Score {
    pub gems: u32,
}

/// Event: a gem was collected. The rules tell the window what happened, and the window plays the sound and shows the burst.
#[repr(C)]
#[derive(Clone, Copy, PartialEq, Debug, Pod, Zeroable)]
pub struct Picked {
    /// Where the gem was.
    pub at: FPVec3,
    /// The score after this gem.
    pub gems: u64,
}

pub struct Roll;

impl Game for Roll {
    type Input = Move;
    type Command = ();
    type Event = Picked;
    type Config = ();

    fn register(builder: &mut ComponentRegistryBuilder) {
        orr_physics3d::register(builder); // bodies and colliders
        orr_gfx::register(builder); // the light
        builder.register_singleton::<Score>("Score");
    }

    // The ball, the floor, the walls, the crates, the gems and the light are in scenes/level.scene.yaml.
    fn setup(_frame: &mut Frame, _config: &()) {}

    fn systems() -> Vec<Box<dyn System<Self>>> {
        // Run in this order every tick.
        let mut systems = fn_systems![push_player];
        systems.push(Box::new(PhysicsSystem::new())); // gravity, movement and collisions
        systems.extend(fn_systems![collect_gems]);
        systems
    }
}

fn push_player(ctx: &mut SimContext<Roll>) {
    let input = *ctx.inputs.input(PlayerSlot(0));
    let (dx, dz) = (input.dx.clamp(-1, 1), input.dz.clamp(-1, 1)); // input may come from another computer
    for (_, (body, collider)) in ctx.frame.query::<(&mut Body, &Collider)>() {
        if collider.layer != PLAYER_LAYER {
            continue;
        }
        // Only the velocity changes here. The physics step moves the ball, so walls and crates stop it.
        if body.vel.x.mul_int(dx) < TOP_SPEED {
            body.vel.x += PUSH.mul_int(dx);
        }
        if body.vel.z.mul_int(dz) < TOP_SPEED {
            body.vel.z += PUSH.mul_int(dz);
        }
    }
}

fn collect_gems(ctx: &mut SimContext<Roll>) {
    let bodies: Vec<(Entity, u32, FPVec3)> =
        ctx.frame.query::<(&Body, &Collider)>().map(|(entity, (body, collider))| (entity, collider.layer, body.pos)).collect();
    for &(gem, layer, at) in &bodies {
        let touched = bodies.iter().any(|&(_, other, ball)| other == PLAYER_LAYER && (ball - at).length_sq() < REACH * REACH);
        if layer == GEM_LAYER && touched {
            ctx.frame.despawn(gem);
            let score = ctx.frame.singleton_mut::<Score>();
            score.gems += 1;
            let gems = score.gems.into();
            ctx.emit(Picked { at, gems });
        }
    }
}

/// The names the scene file uses.
fn scene_types(types: &mut TypeRegistry) {
    orr_physics3d::register_reflect(types);
    orr_gfx::register_reflect(types);
}

// ---- View: draws the game state and never changes it. f32 is fine here. ----

const FLOOR: [f32; 3] = [0.09, 0.20, 0.15];
const WALL: [f32; 3] = [0.13, 0.16, 0.32];
const CRATE: [f32; 3] = [0.55, 0.20, 0.04];
const BALL: [f32; 3] = [0.03, 0.30, 0.85];
const GEM: [f32; 3] = [1.0, 0.68, 0.05];
const CAMERA_OFFSET: [f32; 3] = [0.0, 11.0, 9.0]; // above and behind the ball

struct Look;

impl Extractor3 for Look {
    fn extract(&self, frame: FrameView<'_>, out: &mut Vec<Extracted3>) {
        for (entity, body) in frame.iter::<Body>() {
            let Some(collider) = frame.get::<Collider>(entity) else { continue };
            let shape = &collider.shape;
            let drawn = match shape.kind {
                SHAPE_SPHERE => Shape3::Sphere { radius: fp_to_f32(shape.radius) },
                SHAPE_CAPSULE => Shape3::Capsule { half_length: fp_to_f32(shape.half.y), radius: fp_to_f32(shape.radius) },
                SHAPE_BOX => Shape3::Box { half: [fp_to_f32(shape.half.x), fp_to_f32(shape.half.y), fp_to_f32(shape.half.z)] },
                _ => continue,
            };
            let fixed = body.kind == BODY_STATIC;
            let floor = fixed && body.pos.y < FP::ZERO; // a static body below height 0
            let color = match collider.layer {
                PLAYER_LAYER => BALL,
                GEM_LAYER => GEM,
                _ if floor => FLOOR,
                _ if fixed => WALL,
                _ => CRATE,
            };
            let mut style = Style3::new(drawn, color);
            style.checker = floor;
            style.roughness = if collider.layer == 1 { 0.9 } else { 0.35 }; // the ball and the gems shine
            // Prediction: smooth movement between two ticks.
            out.push(Extracted3 { entity, transform: fp_to_transform3(body.pos, body.rot), mode: InterpMode::Prediction, style });
        }
    }
}

impl View3D for Look {
    /// The camera follows the ball as it is drawn, between two ticks.
    fn follow_camera(&self, frame: FrameView<'_>, drawn: &[RenderItem3]) -> Camera3D {
        let is_ball = |item: &&RenderItem3| frame.get::<Collider>(item.entity).is_some_and(|c| c.layer == PLAYER_LAYER);
        let at = drawn.iter().find(is_ball).map_or([0.0; 3], |item| item.transform.pos.to_array());
        let target = [at[0], at[1], at[2] - 1.5]; // a little ahead, to see where the ball goes
        let eye = [target[0] + CAMERA_OFFSET[0], target[1] + CAMERA_OFFSET[1], target[2] + CAMERA_OFFSET[2]];
        Camera3D::perspective(eye, target, 50.0)
    }
}

/// The score in the top left corner, and the pause and win screens.
pub struct Hud(pub Screens);

impl SceneView<Roll> for Hud {
    /// The music plays from the first picture on, also on the pause screen, until the window closes.
    fn on_start(&mut self, ctx: &mut ViewContext<'_, Roll>) {
        ctx.audio().play_named_with("theme", 1.0, true); // full volume, in a loop
    }

    fn on_update(&mut self, ctx: &mut ViewContext<'_, Roll>) {
        let Some(frame) = ctx.verified() else { return };
        let taken = frame.singleton::<Score>().gems;
        let left = frame.iter::<Collider>().filter(|(_, c)| c.layer == GEM_LAYER).count();
        let text = if left == 0 { "All gems collected!".to_string() } else { format!("Gems {taken} / {}", taken as usize + left) };
        let scale = ctx.ui_scale();
        // A dark copy behind the text keeps it readable on any color.
        for (offset, color) in [(3.0, [0.0, 0.0, 0.0, 0.8]), (0.0, [1.0, 0.9, 0.3, 1.0])] {
            ctx.draw().text([(20.0 + offset) * scale, (18.0 + offset) * scale], 30.0 * scale, color, &text);
            // For a moment after F10.
            if let Some(quality) = ctx.quality_notice() {
                let text = format!("Graphics: {}", quality.name());
                ctx.draw().text([(20.0 + offset) * scale, (66.0 + offset) * scale], 20.0 * scale, color, &text);
            }
        }
        if self.0.take_restart() {
            ctx.restart_game(); // back to the start of the level
        } else if left == 0 && ctx.can_restart() {
            self.0.win(); // "YOU WIN" and play again; a game on a server only shows the text above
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
        self.0.serve_saves(ctx, &format!("GEMS {taken}")); // the text of a new save in the list
        self.0.serve_graphics(ctx);
        self.0.serve_sound(ctx);
        self.0.draw(ctx.draw());
    }

    /// A save was loaded: close the menu and play on from there.
    fn on_load(&mut self, _ctx: &mut ViewContext<'_, Roll>) {
        self.0.resume();
    }
}

/// The keyboard, or the left stick or D-pad of the first gamepad.
pub fn read_input(keys: &InputContext) -> Move {
    let pad = keys.pad_stick(0); // its y points up, away from the camera
    let dx = pad.x + keys.axis(&[KeyCode::KeyA, KeyCode::ArrowLeft], &[KeyCode::KeyD, KeyCode::ArrowRight]);
    let dz = keys.axis(&[KeyCode::KeyW, KeyCode::ArrowUp], &[KeyCode::KeyS, KeyCode::ArrowDown]) - pad.y;
    Move { dx: dx.clamp(-1, 1), dz: dz.clamp(-1, 1) }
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
        KeyRow::new(KeyCode::KeyW, "FORWARD"),
        KeyRow::new(KeyCode::KeyS, "BACK"),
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
    App::<Roll>::new()
        .scene(level, scene_types)
        .pause_when(move || for_pause.is_paused())
        .on_leave(move || {
            for_leave.pause(); // when the player goes to another window
        })
        .input(move |keys, _slot| for_input.input(keys, read_input))
        .view3d(Look)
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
        .on_event_burst(|picked: &Picked| {
            // Dots that fly apart, first up and then down again.
            let at = [fp_to_f32(picked.at.x), fp_to_f32(picked.at.y), fp_to_f32(picked.at.z)];
            Some(Burst::new(at, GEM).push([0.0, 3.0, 0.0]).gravity(9.8))
        })
        .sound_file("theme", data_file("assets/theme.ogg"))
        .sound_bus("theme", Bus::Music) // the MUSIC row of the sound settings
        .bus_volume(Bus::Music, 0.5) // until the player chooses another volume
        .remember_audio("{{name}}") // the volumes, for the next run
        .title("{{name}}")
        .icon(data_file("assets/icon.png"))
        .quality_key(KeyCode::F10) // simpler pictures for a slow computer
        .remember_window("{{name}}") // the quality, the window size, full screen, vertical sync and the frame limit, for the next run
        .crash_report("{{name}}", env!("CARGO_PKG_VERSION"))
        .run()
}

#[cfg(test)]
mod tests; // src/tests.rs
