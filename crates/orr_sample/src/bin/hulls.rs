//! Convex hull colliders (wedges, rocks, box shaped hulls) falling with a box,
//! a sphere and a capsule.
//!
//! ```text
//! cargo run -p orr_sample --release --bin hulls -- [options]
//!   --size WxH               window or picture size (default 1280x720)
//!   --seconds N              close the window after N seconds
//!   --frames N               close after N frames; each frame advances the sim one fixed tick
//!   --screenshot FILE.png    no window: draw frame N of --frames (default 180) offscreen
//! ```
//! In the window: drag the left mouse button to orbit, wheel to zoom, Escape quits.
// View layer: floats and the wall clock are fine here.
#![allow(clippy::float_arithmetic, clippy::disallowed_types)]

use std::path::PathBuf;
use std::process::ExitCode;
use std::sync::Arc;
use std::time::Instant;

use orr_render::orr_rhi::{Rhi, TextureFormat, Wgpu, WgpuOptions};
use orr_render::{OffscreenTarget, OrbitCamera, Renderer3D, Settings3D, WindowRenderer3D};
use orr_sample::hull_yard_game::hulls;
use orr_sample::hull_yard_view::{hull_yard_camera, HullYardRun};
use orr_sample::yard3d_app::write_png;
use winit::application::ApplicationHandler;
use winit::dpi::LogicalSize;
use winit::event::{ElementState, MouseButton, MouseScrollDelta, WindowEvent};
use winit::event_loop::{ActiveEventLoop, ControlFlow, EventLoop};
use winit::keyboard::{KeyCode, PhysicalKey};
use winit::window::{Window, WindowId};

struct Options {
    size: (u32, u32),
    seconds: Option<f32>,
    frames: Option<u64>,
    screenshot: Option<PathBuf>,
}

fn options() -> Result<Options, String> {
    let mut o = Options { size: (1280, 720), seconds: None, frames: None, screenshot: None };
    let mut args = std::env::args().skip(1);
    while let Some(arg) = args.next() {
        let mut value = || args.next().ok_or_else(|| format!("{arg} needs a value"));
        match arg.as_str() {
            "--size" => {
                let v = value()?;
                let (w, h) = v.split_once('x').ok_or("--size needs WxH, for example 1280x720")?;
                let number = |s: &str| s.parse::<u32>().map_err(|e| format!("--size: {e}"));
                o.size = (number(w)?, number(h)?);
            }
            "--seconds" => o.seconds = Some(value()?.parse().map_err(|e| format!("--seconds: {e}"))?),
            "--frames" => o.frames = Some(value()?.parse().map_err(|e| format!("--frames: {e}"))?),
            "--screenshot" => o.screenshot = Some(PathBuf::from(value()?)),
            other => return Err(format!("unknown option '{other}' (see the header of this file)")),
        }
    }
    Ok(o)
}

fn screenshot(o: &Options, path: &std::path::Path) -> Result<(), String> {
    let gpu = Wgpu::headless(WgpuOptions::default())?;
    let target = OffscreenTarget::new(&gpu, o.size.0, o.size.1, TextureFormat::Rgba8UnormSrgb);
    let mut renderer = Renderer3D::new(gpu.clone(), target.format());
    renderer.set_hull_meshes(&orr_gfx_view::hull_meshes(hulls()));
    let mut run = HullYardRun::default();
    let frames = o.frames.unwrap_or(180).max(1);
    for _ in 1..frames {
        run.fixed_frame();
    }
    target.render3d(&mut renderer, run.fixed_frame(), &hull_yard_camera().camera());
    let (w, h) = target.size();
    write_png(path, w, h, &target.read_rgba8())?;
    println!("screenshot     : {} ({w}x{h}, tick {}, {})", path.display(), run.tick(), gpu.adapter_name());
    Ok(())
}

struct App {
    options: Options,
    gfx: Option<(Arc<Window>, WindowRenderer3D<Wgpu>)>,
    run: HullYardRun,
    orbit: OrbitCamera,
    cursor: [f32; 2],
    dragging: bool,
    frames: u64,
    started: Instant,
    last_frame: Instant,
    error: Option<String>,
}

impl App {
    fn frame(&mut self, event_loop: &ActiveEventLoop) {
        let Some((_, renderer)) = &mut self.gfx else { return };
        let now = Instant::now();
        let list = if self.options.frames.is_some() { self.run.fixed_frame() } else { self.run.frame(now - self.last_frame) };
        self.last_frame = now;
        renderer.render(list, &self.orbit.camera());
        self.frames += 1;
        let done = self.options.frames.is_some_and(|n| self.frames >= n)
            || self.options.seconds.is_some_and(|s| self.started.elapsed().as_secs_f32() >= s);
        if done {
            event_loop.exit();
        }
    }
}

impl ApplicationHandler for App {
    fn resumed(&mut self, event_loop: &ActiveEventLoop) {
        if self.gfx.is_some() {
            return;
        }
        let (w, h) = self.options.size;
        let attributes = Window::default_attributes().with_title("Orrery hulls").with_inner_size(LogicalSize::new(f64::from(w), f64::from(h)));
        let created = event_loop.create_window(attributes).map_err(|e| format!("create_window: {e}")).and_then(|window| {
            let window = Arc::new(window);
            let size = window.inner_size();
            let renderer = WindowRenderer3D::new(window.clone(), (size.width, size.height), true, Settings3D::default())?;
            Ok((window, renderer))
        });
        match created {
            Ok((window, mut renderer)) => {
                renderer.renderer.set_hull_meshes(&orr_gfx_view::hull_meshes(hulls()));
                println!("adapter: {}", renderer.adapter_name());
                self.gfx = Some((window, renderer));
                self.started = Instant::now();
                self.last_frame = self.started;
            }
            Err(e) => {
                self.error = Some(e);
                event_loop.exit();
            }
        }
    }

    fn window_event(&mut self, event_loop: &ActiveEventLoop, _id: WindowId, event: WindowEvent) {
        match event {
            WindowEvent::CloseRequested => event_loop.exit(),
            WindowEvent::Resized(size) => {
                if let Some((_, renderer)) = &mut self.gfx {
                    renderer.resize(size.width, size.height);
                }
            }
            WindowEvent::KeyboardInput { event, .. } if event.physical_key == PhysicalKey::Code(KeyCode::Escape) => event_loop.exit(),
            WindowEvent::CursorMoved { position, .. } => {
                let now = [position.x as f32, position.y as f32];
                if self.dragging {
                    self.orbit.orbit([now[0] - self.cursor[0], now[1] - self.cursor[1]]);
                }
                self.cursor = now;
            }
            WindowEvent::MouseInput { state, button: MouseButton::Left, .. } => self.dragging = state == ElementState::Pressed,
            WindowEvent::MouseWheel { delta, .. } => self.orbit.zoom(match delta {
                MouseScrollDelta::LineDelta(_, y) => y,
                MouseScrollDelta::PixelDelta(p) => p.y as f32 / 40.0,
            }),
            WindowEvent::RedrawRequested => self.frame(event_loop),
            _ => {}
        }
    }

    fn about_to_wait(&mut self, _event_loop: &ActiveEventLoop) {
        if let Some((window, _)) = &self.gfx {
            window.request_redraw();
        }
    }
}

fn run() -> Result<(), String> {
    let options = options()?;
    if let Some(path) = options.screenshot.clone() {
        return screenshot(&options, &path);
    }
    let event_loop = EventLoop::new().map_err(|e| format!("event loop: {e}"))?;
    event_loop.set_control_flow(ControlFlow::Poll);
    let now = Instant::now();
    let mut app = App {
        options,
        gfx: None,
        run: HullYardRun::default(),
        orbit: hull_yard_camera(),
        cursor: [0.0; 2],
        dragging: false,
        frames: 0,
        started: now,
        last_frame: now,
        error: None,
    };
    event_loop.run_app(&mut app).map_err(|e| format!("run: {e}"))?;
    println!("frames         : {} (sim tick {})", app.frames, app.run.tick());
    app.error.map_or(Ok(()), Err)
}

fn main() -> ExitCode {
    match run() {
        Ok(()) => ExitCode::SUCCESS,
        Err(e) => {
            eprintln!("error: {e}");
            ExitCode::FAILURE
        }
    }
}
