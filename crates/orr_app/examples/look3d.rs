//! First person on `orr_app`: `cargo run -p orr_app --release --example look3d`.
//! The mouse turns the view, W A S D walk, a left click paints the post under the cross.
//! On a pad the right stick turns, the left stick or the D-pad walks and the right trigger paints.
//! P (Start) pauses and gives the pointer back for the menu, M (or the right stick, pressed in) there sets the
//! speed of the mouse and the stick, G (or the left stick, pressed in) the whole screen and the quality of the
//! pictures, Escape quits.
#![allow(clippy::float_arithmetic)]
use bytemuck::{Pod, Zeroable};
use orr_app::{
    fp_to_f32, App, Camera3D, Extracted3, Extractor3, FrameView, GraphicsWords, InputContext, InterpMode, KeyLayout, Labels, MouseButton, MouseLook, MouseWords, PadButton, PlayerSlot, SceneView,
    Screens, Shape3, Style3, Transform3, View3D, ViewContext,
};
use orr_sim::{fn_systems, ComponentRegistryBuilder, Frame, Game, SimContext, System, FP};

/// Where the player looks (not how the mouse moved), in 65536ths of a turn, and the keys.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
struct Steer {
    yaw: u16,
    pitch: i16,
    right: i8,
    ahead: i8,
    fire: u8,
    /// 0 on a game screen: the player keeps the direction.
    playing: u8,
}

fn steer(input: &InputContext, look: &mut MouseLook) -> Steer {
    // The mouse and the first pad work side by side.
    look.turn(input);
    look.turn_by_pad(input, 0, 180.0);
    let (keys, pad) = (input.stick(&KeyLayout::WASD), input.pad_stick(0));
    let [right, ahead] = [keys.x + pad.x, keys.y + pad.y].map(|step| step.signum() as i8);
    let fire = u8::from(input.mouse_held(MouseButton::Left) || input.pad_button(0, PadButton::RightTrigger));
    Steer { yaw: look.yaw_units(), pitch: look.pitch_units(), right, ahead, fire, playing: 1 }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Pos {
    x: FP,
    z: FP,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Walker {
    /// 65536ths of a turn. Yaw 0 looks along -z, more turns right.
    yaw: i32,
    pitch: i32,
    /// Was the button down the tick before? One click is one shot.
    fired: u32,
    shots: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Post {
    painted: u32,
}

struct LookGame;

impl Game for LookGame {
    type Input = Steer;
    type Command = ();
    type Event = ();
    type Config = ();

    fn register(builder: &mut ComponentRegistryBuilder) {
        builder.register_component::<Pos>("Pos");
        builder.register_component::<Walker>("Walker");
        builder.register_component::<Post>("Post");
    }

    fn setup(frame: &mut Frame, _config: &()) {
        let walker = frame.spawn();
        frame.add(walker, Pos { x: FP::ZERO, z: FP::ZERO });
        frame.add(walker, Walker { yaw: 0, pitch: 0, fired: 0, shots: 0 });
        for i in 0..8 {
            let (sin, cos) = (FP::TWO_PI * FP::from_int(i)).div_int(8).sin_cos();
            let post = frame.spawn();
            frame.add(post, Pos { x: sin.mul_int(8), z: -cos.mul_int(8) });
            frame.add(post, Post { painted: 0 });
        }
    }

    fn systems() -> Vec<Box<dyn System<Self>>> {
        fn_systems([walk])
    }
}

fn walk(ctx: &mut SimContext<LookGame>) {
    let steer = *ctx.inputs.input(PlayerSlot(0));
    if steer.playing == 0 {
        return;
    }
    let mut shot = None;
    for (_, (pos, walker)) in ctx.frame.query::<(&mut Pos, &mut Walker)>() {
        (walker.yaw, walker.pitch) = (i32::from(steer.yaw), i32::from(steer.pitch));
        // One unit of a raw `FP` is 1/65536: the yaw is that fraction of a turn.
        let (sin, cos) = (FP::from_raw(i64::from(steer.yaw)) * FP::TWO_PI).sin_cos();
        let (right, ahead) = (i32::from(steer.right), i32::from(steer.ahead));
        pos.x += (sin.mul_int(ahead) + cos.mul_int(right)).div_int(15);
        pos.z += (sin.mul_int(right) - cos.mul_int(ahead)).div_int(15);
        if u32::from(steer.fire) > walker.fired {
            walker.shots += 1;
            shot = Some((*pos, sin, cos));
        }
        walker.fired = u32::from(steer.fire);
    }
    let Some((from, sin, cos)) = shot else { return };
    let mut hit = None;
    for (entity, (pos, _)) in ctx.frame.query::<(&Pos, &Post)>() {
        let (x, z) = (pos.x - from.x, pos.z - from.z);
        let (along, beside) = (x * sin - z * cos, x * cos + z * sin);
        if along > FP::ZERO && beside.abs() < FP::HALF && hit.is_none_or(|(_, best)| along < best) {
            hit = Some((entity, along));
        }
    }
    if let Some(post) = hit.and_then(|(entity, _)| ctx.frame.get_mut::<Post>(entity)) {
        post.painted ^= 1;
    }
}

struct Look;

impl Extractor3 for Look {
    fn extract(&self, frame: FrameView<'_>, out: &mut Vec<Extracted3>) {
        for (entity, pos) in frame.iter::<Pos>() {
            let mut placed = Transform3::default();
            (placed.pos.x, placed.pos.z) = (fp_to_f32(pos.x), fp_to_f32(pos.z));
            // The walker carries the floor: nobody sees the own body.
            let style = match frame.get::<Post>(entity) {
                Some(post) => {
                    placed.pos.y = 1.5;
                    Style3::new(Shape3::Box { half: [0.5, 1.5, 0.5] }, if post.painted == 0 { [0.75, 0.75, 0.8] } else { [0.95, 0.35, 0.1] })
                }
                None => Style3 { checker: true, ..Style3::new(Shape3::Plane { half_x: 60.0, half_z: 60.0 }, [0.3, 0.45, 0.35]) },
            };
            out.push(Extracted3 { entity, transform: placed, mode: InterpMode::Prediction, style });
        }
    }
}

impl View3D for Look {
    /// From the frame and not from the mouse: a replay shows the same picture.
    fn camera(&self, frame: FrameView<'_>) -> Camera3D {
        let Some((entity, walker)) = frame.iter::<Walker>().next() else { return Camera3D::perspective([0.0; 3], [0.0, 0.0, -1.0], 70.0) };
        let at = frame.get::<Pos>(entity).map_or([0.0, 1.6, 0.0], |pos| [fp_to_f32(pos.x), 1.6, fp_to_f32(pos.z)]);
        let [yaw, pitch] = [walker.yaw, walker.pitch].map(|units| units as f32 / 65536.0 * std::f32::consts::TAU);
        let ahead = [yaw.sin() * pitch.cos(), pitch.sin(), -yaw.cos() * pitch.cos()];
        Camera3D::perspective(at, [at[0] + ahead[0], at[1] + ahead[1], at[2] + ahead[2]], 70.0)
    }
}

/// The cross in the middle, the numbers, and the pause screen.
struct Hud(Screens);

impl SceneView<LookGame> for Hud {
    fn on_update(&mut self, ctx: &mut ViewContext<'_, LookGame>) {
        let painted = ctx.predicted().iter::<Post>().filter(|(_, post)| post.painted != 0).count();
        let (yaw, pitch, shots) =
            ctx.predicted().iter::<Walker>().next().map_or((0, 0, 0), |(_, w)| (w.yaw * 360 / 65536, w.pitch * 360 / 65536, w.shots));
        ctx.draw().text([16.0, 16.0], 24.0, [1.0; 4], &format!("YAW {yaw}  PITCH {pitch}  SHOTS {shots}  PAINTED {painted}"));
        let [w, h] = ctx.screen_size();
        ctx.draw().text([w * 0.5 - 7.0, h * 0.5 - 12.0], 24.0, [1.0; 4], "+");
        self.0.serve_graphics(ctx);
        self.0.draw(ctx.draw());
    }
}

fn main() -> Result<(), orr_app::Error> {
    let screens = Screens::playing(Labels::default()).with_mouse(MouseWords::with_stick()).with_graphics(GraphicsWords::default());
    let (for_input, for_pointer, for_pause, for_leave) = (screens.clone(), screens.clone(), screens.clone(), screens.clone());
    let mut look = MouseLook::new(0.1);
    App::<LookGame>::new()
        .capture_pointer(move || for_pointer.is_playing())
        .pause_when(move || for_pause.is_paused())
        .on_leave(move || {
            for_leave.pause();
        })
        .input(move |input, _slot| for_input.input(input, |input| steer(input, &mut look)))
        .view3d(Look)
        .scene_view(Hud(screens))
        .title("Orrery first person (orr_app)")
        .run()
}
