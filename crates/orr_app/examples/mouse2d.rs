//! The mouse on `orr_app`: `cargo run -p orr_app --release --example mouse2d`.
//! The ship flies to the pointer. The left button drops a flag, the right button picks all flags up.
//! P pauses: a click on the pause screen does not reach the game. Escape quits.
#![allow(clippy::float_arithmetic)]
use bytemuck::{Pod, Zeroable};
use orr_app::{
    fp_to_f32, solid_quad, App, Camera, Extracted, Extractor, FrameView, InputContext, InterpMode, Labels, MouseButton, PlayerSlot, RenderItem, SceneView,
    Screens, Shape, Style, Transform2, Vec2, View2D, ViewContext,
};
use orr_sim::{fn_systems, ComponentRegistryBuilder, Frame, Game, SimContext, System, FP};

/// What the mouse says, in whole numbers: the simulation has no floats. `x` and `y` are hundredths of a unit.
#[repr(C)]
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq, Pod, Zeroable)]
struct Aim {
    x: i16,
    y: i16,
    /// Is the pointer in the window? Else the ship stays where it is.
    aimed: u8,
    buttons: u8,
}

const DROP: u8 = 1;
const CLEAR: u8 = 2;

fn read_mouse(input: &InputContext) -> Aim {
    let buttons = if input.mouse_held(MouseButton::Left) { DROP } else { 0 } | if input.mouse_held(MouseButton::Right) { CLEAR } else { 0 };
    match input.pointer_world() {
        Some([x, y]) => Aim { x: (x * 100.0).round() as i16, y: (y * 100.0).round() as i16, aimed: 1, buttons },
        None => Aim { buttons, ..Aim::default() },
    }
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Pos {
    x: FP,
    y: FP,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Ship {
    /// The buttons of the tick before: a flag drops once per press.
    last: u32,
}

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable)]
struct Flag {
    number: u32,
}

struct Mouse2d;

impl Game for Mouse2d {
    type Input = Aim;
    type Command = ();
    type Event = ();
    type Config = ();

    fn register(builder: &mut ComponentRegistryBuilder) {
        builder.register_component::<Pos>("Pos");
        builder.register_component::<Ship>("Ship");
        builder.register_component::<Flag>("Flag");
    }

    fn setup(frame: &mut Frame, _config: &()) {
        let ship = frame.spawn();
        frame.add(ship, Pos { x: FP::ZERO, y: FP::ZERO });
        frame.add(ship, Ship { last: 0 });
    }

    fn systems() -> Vec<Box<dyn System<Self>>> {
        fn_systems([fly])
    }
}

/// Every tick the ship goes an eighth of the way to the pointer.
fn fly(ctx: &mut SimContext<Mouse2d>) {
    let aim = *ctx.inputs.input(PlayerSlot(0));
    let mut dropped = None;
    let mut clear = false;
    for (_, (pos, ship)) in ctx.frame.query::<(&mut Pos, &mut Ship)>() {
        if aim.aimed != 0 {
            let target = Pos { x: FP::from_int(i32::from(aim.x)).div_int(100), y: FP::from_int(i32::from(aim.y)).div_int(100) };
            pos.x += (target.x - pos.x).div_int(8);
            pos.y += (target.y - pos.y).div_int(8);
        }
        let pressed = u32::from(aim.buttons) & !ship.last;
        ship.last = u32::from(aim.buttons);
        if pressed & u32::from(DROP) != 0 {
            dropped = Some(*pos);
        }
        clear = pressed & u32::from(CLEAR) != 0;
    }
    let flags: Vec<_> = ctx.frame.query::<(&Flag,)>().map(|(entity, _)| entity).collect();
    if clear {
        for flag in &flags {
            ctx.frame.despawn(*flag);
        }
    }
    if let Some(pos) = dropped {
        let flag = ctx.frame.spawn();
        ctx.frame.add(flag, pos);
        ctx.frame.add(flag, Flag { number: flags.len() as u32 });
    }
}

struct Look;

impl Extractor for Look {
    fn extract(&self, frame: FrameView<'_>, out: &mut Vec<Extracted>) {
        for (entity, pos) in frame.iter::<Pos>() {
            let (shape, size, color) = match frame.get::<Flag>(entity) {
                Some(_) => (Shape::Quad, 0.15, [0.95, 0.8, 0.3, 1.0]),
                None => (Shape::Circle, 0.3, [0.35, 0.7, 0.95, 1.0]),
            };
            out.push(Extracted {
                entity,
                transform: Transform2::new(Vec2::new(fp_to_f32(pos.x), fp_to_f32(pos.y)), 0.0),
                mode: InterpMode::Prediction,
                style: Style { shape, size, half_y: size, color },
            });
        }
    }
}

impl View2D for Look {
    fn camera(&self, _frame: FrameView<'_>) -> Camera {
        Camera::new([0.0, 0.0], 5.0)
    }

    fn backdrop(&self, _frame: FrameView<'_>, out: &mut Vec<RenderItem>) {
        out.push(solid_quad([0.0, 0.0], [4.8, 4.8], [0.09, 0.10, 0.15, 1.0]));
    }
}

/// The number of flags, and the pause screen.
struct Hud(Screens);

impl SceneView<Mouse2d> for Hud {
    fn on_update(&mut self, ctx: &mut ViewContext<'_, Mouse2d>) {
        let flags = ctx.predicted().iter::<Flag>().count();
        ctx.draw().text([16.0, 16.0], 24.0, [1.0; 4], &format!("FLAGS {flags}"));
        self.0.draw(ctx.draw());
    }
}

fn main() -> Result<(), orr_app::Error> {
    let screens = Screens::playing(Labels::default());
    let for_input = screens.clone();
    App::<Mouse2d>::new()
        .input(move |input, _slot| for_input.input(input, read_mouse))
        .view(Look)
        .scene_view(Hud(screens))
        .title("Orrery mouse (orr_app)")
        .run()
}
