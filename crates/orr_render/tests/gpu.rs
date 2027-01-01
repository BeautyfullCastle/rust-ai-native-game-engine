//! Headless GPU tests: render to a texture, read the pixels back, compare.
//!
//! They skip (with a message) when no adapter exists, for example on a CI
//! runner without a GPU. Set `ORR_REQUIRE_GPU=1` to fail instead of skipping.
//! Hardware is preferred; a software adapter (WARP, llvmpipe) is the fallback.
#![allow(clippy::float_arithmetic)] // a view-layer test: pixel colors are floats

mod offscreen;

use orr_render::orr_rhi::{TextureFormat, Wgpu, WgpuOptions};
use orr_render::{Camera, OffscreenTarget, PictureImage, RenderList, Renderer};
use orr_view::Picture;
use std::sync::{Mutex, MutexGuard};

const BLACK: [f64; 4] = [0.0, 0.0, 0.0, 1.0];

/// Tests run one at a time: several devices created and polled in parallel
/// on the same adapter hung on this machine (DX12).
static SERIAL: Mutex<()> = Mutex::new(());

fn gpu_with(opts: WgpuOptions) -> Option<(MutexGuard<'static, ()>, Wgpu)> {
    let guard = SERIAL.lock().unwrap_or_else(|e| e.into_inner());
    match Wgpu::headless(opts) {
        Ok(g) => {
            eprintln!("gpu test adapter: {} (software: {})", orr_render::orr_rhi::Rhi::adapter_name(&g), g.is_software());
            Some((guard, g))
        }
        Err(e) => {
            assert!(std::env::var_os("ORR_REQUIRE_GPU").is_none(), "ORR_REQUIRE_GPU is set but no adapter: {e}");
            eprintln!("SKIP: no GPU adapter ({e})");
            None
        }
    }
}

fn gpu() -> Option<(MutexGuard<'static, ()>, Wgpu)> {
    gpu_with(WgpuOptions::default())
}

fn baseline_gpu() -> Option<(MutexGuard<'static, ()>, Wgpu)> {
    let force_software = match std::env::var("ORR_BASELINE_GPU_MODE").as_deref() {
        Ok("software") => true,
        Ok("hardware") | Err(_) => false,
        Ok(other) => {
            panic!("ORR_BASELINE_GPU_MODE must be 'hardware' or 'software', got {other:?}")
        }
    };
    gpu_with(WgpuOptions {
        force_software,
        ..WgpuOptions::default()
    })
}

fn json_escape(value: &str) -> String {
    let mut escaped = String::with_capacity(value.len() + 2);
    for ch in value.chars() {
        match ch {
            '"' => escaped.push_str("\\\""),
            '\\' => escaped.push_str("\\\\"),
            '\n' => escaped.push_str("\\n"),
            '\r' => escaped.push_str("\\r"),
            '\t' => escaped.push_str("\\t"),
            c if c.is_control() => escaped.push_str(&format!("\\u{:04x}", c as u32)),
            c => escaped.push(c),
        }
    }
    escaped
}

fn duration_ms(value: Option<std::time::Duration>) -> String {
    value.map_or_else(
        || "null".to_owned(),
        |d| format!("{:.6}", d.as_secs_f64() * 1000.0),
    )
}

fn emit_baseline_frame(
    gpu: &Wgpu,
    frame_class: &str,
    frame_index: u32,
    wall_ms: f64,
    stats: orr_render::FrameStats,
) {
    let info = gpu.adapter().get_info();
    let name = json_escape(&info.name);
    let driver = json_escape(&info.driver);
    let driver_info = json_escape(&info.driver_info);
    eprintln!(
        "ORR_BASELINE {{\"schema_version\":1,\"suite\":\"renderer\",\"case\":\"frame\",\"renderer\":\"2d\",\"preset\":\"default\",\"scene_id\":\"grid_1000_v1\",\"instance_count\":1000,\"resolution_px\":[640,360],\"target_format\":\"Rgba8Unorm\",\"adapter_name\":\"{name}\",\"adapter_backend\":\"{:?}\",\"adapter_device_type\":\"{:?}\",\"adapter_vendor\":{},\"adapter_device\":{},\"driver\":\"{driver}\",\"driver_info\":\"{driver_info}\",\"software\":{},\"frame_class\":\"{frame_class}\",\"frame_index\":{frame_index},\"wall_scope\":\"render_call_return_not_gpu_completion\",\"wall_ms\":{wall_ms:.6},\"cpu_prepare_ms\":{},\"cpu_encode_ms\":{},\"cpu_submit_ms\":{},\"shape_instances\":{},\"mesh_instances\":{},\"line_instances\":{},\"main\":{{\"passes\":{},\"draw_calls\":{},\"instances\":{}}},\"shadow\":{{\"passes\":{},\"draw_calls\":{},\"instances\":{}}},\"upload_calls\":{},\"upload_bytes\":{},\"buffer_reallocations\":{},\"attachment_allocations\":{},\"attachment_reallocations\":{},\"msaa_samples\":{}}}",
        info.backend,
        info.device_type,
        info.vendor,
        info.device,
        gpu.is_software(),
        duration_ms(stats.cpu_prepare_time),
        duration_ms(stats.cpu_encode_time),
        duration_ms(stats.cpu_submit_time),
        stats.shape_instances,
        stats.mesh_instances,
        stats.line_instances,
        stats.main.passes,
        stats.main.draw_calls,
        stats.main.instances,
        stats.shadow.passes,
        stats.shadow.draw_calls,
        stats.shadow.instances,
        stats.upload_calls,
        stats.upload_bytes,
        stats.buffer_reallocations,
        stats.attachment_allocations,
        stats.attachment_reallocations,
        stats.msaa_samples,
    );
}

/// Opt-in only: run three fresh processes per adapter mode for comparable release samples.
#[test]
#[ignore = "opt-in release baseline; run serially with --ignored --exact"]
#[expect(clippy::disallowed_types, reason = "Wall clocks measure this view-only benchmark and its separate readback latency.")]
fn release_baseline_2d() {
    let Some((_guard, gpu)) = baseline_gpu() else {
        return;
    };
    const W: u32 = 640;
    const H: u32 = 360;
    let target = OffscreenTarget::new(&gpu, W, H, TextureFormat::Rgba8Unorm);
    let mut renderer = Renderer::new(gpu.clone(), target.format());
    renderer.clear = Some(BLACK);
    let camera = Camera::new([0.0, 0.0], 32.0);
    let mut list = RenderList::new();
    for y in 0..25u32 {
        for x in 0..40u32 {
            let color = [
                x as f32 / 39.0,
                y as f32 / 24.0,
                ((x * 7 + y * 13) % 40) as f32 / 39.0,
                1.0,
            ];
            list.quad([x as f32 - 19.5, y as f32 - 12.0], [0.35, 0.35], 0.0, color);
        }
    }
    assert_eq!(list.shapes.len(), 1000);
    eprintln!(
        "ORR_BASELINE {{\"schema_version\":1,\"suite\":\"renderer\",\"case\":\"metadata\",\"renderer\":\"2d\",\"preset\":\"default\",\"scene_id\":\"grid_1000_v1\",\"instance_count\":1000,\"resolution_px\":[{W},{H}],\"target_format\":\"Rgba8Unorm\",\"renderer_initialization_included\":false,\"target_creation_included\":false,\"cold_scope\":\"first_frame_after_renderer_construction\",\"adapter_name\":\"{}\",\"adapter_backend\":\"{:?}\",\"adapter_device_type\":\"{:?}\",\"adapter_vendor\":{},\"adapter_device\":{},\"driver\":\"{}\",\"driver_info\":\"{}\",\"software\":{}}}",
        json_escape(&gpu.adapter().get_info().name),
        gpu.adapter().get_info().backend,
        gpu.adapter().get_info().device_type,
        gpu.adapter().get_info().vendor,
        gpu.adapter().get_info().device,
        json_escape(&gpu.adapter().get_info().driver),
        json_escape(&gpu.adapter().get_info().driver_info),
        gpu.is_software(),
    );
    for (frame_class, count) in [("cold", 1), ("warmup", 10), ("steady", 30)] {
        for frame_index in 0..count {
            let start = std::time::Instant::now();
            target.render(&mut renderer, &list, &camera);
            let wall_ms = start.elapsed().as_secs_f64() * 1000.0;
            emit_baseline_frame(
                &gpu,
                frame_class,
                frame_index,
                wall_ms,
                renderer.last_frame_stats(),
            );
        }
    }
    let read_start = std::time::Instant::now();
    let image = target.read_rgba8();
    let readback_ms = read_start.elapsed().as_secs_f64() * 1000.0;
    assert_eq!(image.len(), (W * H * 4) as usize);
    assert!(
        image
            .chunks_exact(4)
            .any(|px| px[0] != 0 || px[1] != 0 || px[2] != 0),
        "baseline scene produced no visible pixels"
    );
    let checksum = image.iter().fold(0xcbf29ce484222325u64, |hash, byte| {
        (hash ^ u64::from(*byte)).wrapping_mul(0x100000001b3)
    });
    eprintln!(
        "ORR_BASELINE {{\"schema_version\":1,\"suite\":\"renderer\",\"case\":\"readback\",\"renderer\":\"2d\",\"preset\":\"default\",\"scene_id\":\"grid_1000_v1\",\"resolution_px\":[{W},{H}],\"readback_ms\":{readback_ms:.6},\"pixel_bytes\":{},\"fnv1a64\":\"{checksum:016x}\",\"timing_included_in_frame_samples\":false}}",
        image.len()
    );
}

/// Renders `list` into a linear RGBA8 target of `w` x `h` and returns the pixels.
fn render(gpu: &Wgpu, w: u32, h: u32, list: &RenderList, camera: &Camera) -> Vec<u8> {
    let target = OffscreenTarget::new(gpu, w, h, TextureFormat::Rgba8Unorm);
    let mut renderer = Renderer::new(gpu.clone(), target.format());
    renderer.clear = Some(BLACK);
    target.render(&mut renderer, list, camera);
    target.read_rgba8()
}

fn px(bytes: &[u8], w: u32, x: u32, y: u32) -> [u8; 4] {
    let i = ((y * w + x) * 4) as usize;
    [bytes[i], bytes[i + 1], bytes[i + 2], bytes[i + 3]]
}

/// Sum of coverage in 0..1 over the whole image, judged by the red channel of a red shape on black.
fn red_area(bytes: &[u8]) -> f32 {
    bytes.chunks_exact(4).map(|p| f32::from(p[0]) / 255.0).sum()
}

fn near(a: [u8; 4], b: [u8; 4], tol: u8) -> bool {
    a.iter().zip(&b).all(|(x, y)| x.abs_diff(*y) <= tol)
}

const RED: [f32; 4] = [1.0, 0.0, 0.0, 1.0];

#[test]
fn circle_at_a_known_position_covers_the_expected_pixels() {
    let Some((_guard, gpu)) = gpu() else { return };
    // 64x64, half_extent 8: 4 px per world unit. Circle at (2, 0), r = 3: center pixel (40, 32), r = 12 px.
    let camera = Camera::new([0.0, 0.0], 8.0);
    let mut list = RenderList::new();
    list.circle([2.0, 0.0], 3.0, RED);
    let img = render(&gpu, 64, 64, &list, &camera);
    // Center pixel is the plain color: the rotation dot is 6.6 px to the right.
    assert!(near(px(&img, 64, 40, 32), [255, 0, 0, 255], 2), "{:?}", px(&img, 64, 40, 32));
    // The +x dot is darker.
    assert!(px(&img, 64, 47, 32)[0] < 200, "{:?}", px(&img, 64, 47, 32));
    // Just outside the circle on each side.
    for (x, y) in [(40 + 14, 32), (40 - 14, 32), (40, 32 + 14), (40, 32 - 14), (5, 5)] {
        assert_eq!(px(&img, 64, x, y), [0, 0, 0, 255], "pixel {x},{y}");
    }
    // Just inside.
    for (x, y) in [(40 - 10, 32), (40, 32 + 10), (40, 32 - 10)] {
        assert!(px(&img, 64, x, y)[0] > 240, "pixel {x},{y}");
    }
    // Area: pi * 11.5^2 = 415 (the edge fade sits inside the radius, the dot removes a little red).
    let area = red_area(&img);
    assert!((area - 405.0).abs() < 405.0 * 0.08, "area {area}");
}

#[test]
fn capsule_covers_its_stadium() {
    let Some((_guard, gpu)) = gpu() else { return };
    // 4 px per unit. Half length 4, radius 2: body 32 x 16 px plus two caps: 48 x 16 px overall.
    let camera = Camera::new([0.0, 0.0], 8.0);
    let expected_area = 32.0 * 16.0 + std::f32::consts::PI * 8.0 * 8.0; // 713
    let mut list = RenderList::new();
    list.capsule([0.0, 0.0], 4.0, 2.0, 0.0, RED);
    let img = render(&gpu, 64, 64, &list, &camera);
    assert!(near(px(&img, 64, 32, 32), [255, 0, 0, 255], 2));
    assert!(px(&img, 64, 32 + 22, 32)[0] > 200, "inside the +x cap");
    assert!(px(&img, 64, 32 - 22, 32)[0] > 200, "inside the -x cap");
    assert_eq!(px(&img, 64, 32 + 22, 32 + 7), [0, 0, 0, 255], "the cap is round: the corner is empty");
    assert_eq!(px(&img, 64, 32, 32 + 10), [0, 0, 0, 255]);
    assert_eq!(px(&img, 64, 2, 32), [0, 0, 0, 255]);
    let area = red_area(&img);
    assert!((area - expected_area).abs() < expected_area * 0.05, "area {area} vs {expected_area}");

    // Turned by 90 degrees it stands up.
    list.clear();
    list.capsule([0.0, 0.0], 4.0, 2.0, std::f32::consts::FRAC_PI_2, RED);
    let img = render(&gpu, 64, 64, &list, &camera);
    assert!(px(&img, 64, 32, 32 - 22)[0] > 200);
    assert!(px(&img, 64, 32, 32 + 22)[0] > 200);
    assert_eq!(px(&img, 64, 32 + 22, 32), [0, 0, 0, 255]);
    let area = red_area(&img);
    assert!((area - expected_area).abs() < expected_area * 0.05, "turned area {area}");

    // A capsule with a zero length segment is a circle of the radius.
    list.clear();
    list.capsule([0.0, 0.0], 0.0, 3.0, 0.0, RED);
    let img = render(&gpu, 64, 64, &list, &camera);
    let area = red_area(&img);
    let circle = std::f32::consts::PI * 12.0 * 12.0;
    assert!((area - circle).abs() < circle * 0.05, "round capsule area {area}");
}

#[test]
fn camera_transform_matches_the_pixels() {
    let Some((_guard, gpu)) = gpu() else { return };
    let (w, h) = (96u32, 64u32);
    let mut camera = Camera::new([5.0, -3.0], 8.0);
    let point = [6.5, -1.0];
    let check = |camera: &Camera, half_px: f32| {
        let mut list = RenderList::new();
        list.quad(point, [1.0, 1.0], 0.0, RED);
        let img = render(&gpu, w, h, &list, camera);
        let s = camera.world_to_screen(point, (w, h));
        let (x, y) = (s[0].floor() as u32, s[1].floor() as u32);
        assert!(near(px(&img, w, x, y), [255, 0, 0, 255], 1), "camera {camera:?}: screen {s:?}");
        // Area follows the zoom: (2 * pixels per unit)^2 pixels, if the box is inside the image.
        let ppu = camera.pixels_per_unit(w, h);
        let expected = (2.0 * ppu) * (2.0 * ppu);
        let area = red_area(&img);
        assert!((area - expected).abs() < expected * 0.06 + half_px, "area {area} vs {expected} at ppu {ppu}");
    };
    check(&camera, 0.0);
    // Zoom in 2x around the box: the box is 4x the area.
    camera.zoom_at(2.0, camera.world_to_screen(point, (w, h)), (w, h));
    check(&camera, 0.0);
    camera.pan_pixels([-6.0, 4.0], (w, h));
    check(&camera, 0.0);
    // Zoomed out far: the box is a few pixels but still at the predicted place.
    camera.zoom_at(0.25, [w as f32 / 2.0, h as f32 / 2.0], (w, h));
    let mut list = RenderList::new();
    list.quad(point, [1.0, 1.0], 0.0, RED);
    let img = render(&gpu, w, h, &list, &camera);
    let s = camera.world_to_screen(point, (w, h));
    assert!(px(&img, w, s[0] as u32, s[1] as u32)[0] > 100);
}

#[test]
fn ten_thousand_instances_each_draw_their_own_color() {
    let Some((_guard, gpu)) = gpu() else { return };
    // 100 x 100 unit cells, 4 px each: the quads tile the 400 x 400 image.
    let (w, h) = (400u32, 400u32);
    let camera = Camera::new([50.0, 50.0], 50.0);
    let mut list = RenderList::new();
    for j in 0..100u32 {
        for i in 0..100u32 {
            list.quad([i as f32 + 0.5, j as f32 + 0.5], [0.5, 0.5], 0.0, [i as f32 / 99.0, j as f32 / 99.0, 0.25, 1.0]);
        }
    }
    assert_eq!(list.shapes.len(), 10_000);
    let img = render(&gpu, w, h, &list, &camera);
    let mut bad = 0;
    for j in (0..100u32).step_by(3) {
        for i in (0..100u32).step_by(3) {
            let s = camera.world_to_screen([i as f32 + 0.5, j as f32 + 0.5], (w, h));
            let got = px(&img, w, s[0] as u32, s[1] as u32);
            let want = [(i as f32 / 99.0 * 255.0).round() as u8, (j as f32 / 99.0 * 255.0).round() as u8, 64, 255];
            if !near(got, want, 2) {
                bad += 1;
            }
        }
    }
    assert_eq!(bad, 0, "cells with a wrong color");
}

#[test]
fn lines_have_a_fixed_pixel_width() {
    let Some((_guard, gpu)) = gpu() else { return };
    let camera = Camera::new([0.0, 0.0], 8.0);
    // A 4 px wide horizontal line through the middle: rows 30..=33 at x = 32.
    let mut list = RenderList::new();
    list.line([-4.0, 0.0], [4.0, 0.0], 4.0, RED);
    let img = render(&gpu, 64, 64, &list, &camera);
    for y in 30..=33 {
        assert!(px(&img, 64, 32, y)[0] > 240, "row {y}: {:?}", px(&img, 64, 32, y));
    }
    for y in [27, 28, 35, 36] {
        assert!(px(&img, 64, 32, y)[0] < 10, "row {y}: {:?}", px(&img, 64, 32, y));
    }
    // Ends: from x = 16 to 48, with square caps of half the width.
    assert!(px(&img, 64, 15, 31)[0] > 240);
    assert!(px(&img, 64, 10, 31)[0] < 10);
    assert!(px(&img, 64, 52, 31)[0] < 10);

    // The width does not change with zoom.
    let zoomed = Camera::new([0.0, 0.0], 2.0);
    let img = render(&gpu, 64, 64, &list, &zoomed);
    let column: Vec<u8> = (0..64).map(|y| px(&img, 64, 32, y)[0]).collect();
    let lit: f32 = column.iter().map(|&v| f32::from(v) / 255.0).sum();
    assert!((lit - 4.0).abs() < 0.5, "line width in pixels {lit}");

    // An AABB gizmo draws its four edges and stays hollow.
    list.clear();
    list.aabb([-4.0, -4.0], [4.0, 4.0], 2.0, RED);
    let img = render(&gpu, 64, 64, &list, &camera);
    assert!(px(&img, 64, 32, 16)[0] > 240, "top edge");
    assert!(px(&img, 64, 16, 32)[0] > 240, "left edge");
    assert!(px(&img, 64, 48, 32)[0] > 240, "right edge");
    assert!(px(&img, 64, 32, 48)[0] > 240, "bottom edge");
    assert_eq!(px(&img, 64, 32, 32), [0, 0, 0, 255], "inside stays empty");
}

#[test]
fn lines_draw_over_shapes() {
    let Some((_guard, gpu)) = gpu() else { return };
    let camera = Camera::new([0.0, 0.0], 8.0);
    let mut list = RenderList::new();
    // The line is pushed first but still ends up on top.
    list.line([-6.0, 0.0], [6.0, 0.0], 3.0, [0.0, 1.0, 0.0, 1.0]);
    list.quad([0.0, 0.0], [5.0, 5.0], 0.0, RED);
    let img = render(&gpu, 64, 64, &list, &camera);
    let c = px(&img, 64, 32, 32);
    assert!(c[1] > 200 && c[0] < 50, "{c:?}");
    assert!(near(px(&img, 64, 32, 20), [255, 0, 0, 255], 1));
}

#[test]
fn srgb_target_encodes_like_a_window_and_exposes_a_raw_view() {
    let Some((_guard, gpu)) = gpu() else { return };
    let mut target = OffscreenTarget::new(&gpu, 32, 32, TextureFormat::Rgba8UnormSrgb);
    let mut renderer = Renderer::new(gpu.clone(), target.format());
    renderer.clear = Some(BLACK);
    let mut list = RenderList::new();
    list.quad([0.0, 0.0], [10.0, 10.0], 0.0, [0.5, 0.5, 0.5, 1.0]);
    target.render(&mut renderer, &list, &Camera::new([0.0, 0.0], 4.0));
    let img = target.read_rgba8();
    // 0.5 linear is 188 in sRGB.
    assert!(near(px(&img, 32, 16, 16), [188, 188, 188, 255], 2), "{:?}", px(&img, 32, 16, 16));
    // The sample view exists and is a different view from the render view.
    let _ = target.sample_view();
    assert_eq!(target.generation(), 0);
    assert!(!target.resize(32, 32));
    assert!(target.resize(48, 16));
    assert_eq!((target.size(), target.generation()), ((48, 16), 1));
    assert_eq!(target.read_rgba8().len(), 48 * 16 * 4);
}

#[test]
fn a_frame_can_hold_shapes_and_gizmos_and_the_list_is_reusable() {
    let Some((_guard, gpu)) = gpu() else { return };
    let camera = Camera::new([0.0, 0.0], 8.0);
    let target = OffscreenTarget::new(&gpu, 64, 64, TextureFormat::Rgba8Unorm);
    let mut renderer = Renderer::new(gpu.clone(), target.format());
    renderer.clear = Some(BLACK);
    let mut list = RenderList::new();
    for frame in 0..3 {
        list.clear();
        list.circle([0.0, 0.0], 2.0, RED);
        list.circle_outline([0.0, 0.0], 6.0, 32, 1.0, [1.0, 1.0, 1.0, 1.0]);
        list.arrow([0.0, 0.0], [6.0, 6.0], 1.5, 1.0, [1.0, 1.0, 0.0, 1.0]);
        list.cross([-5.0, -5.0], 1.0, 1.0, [0.0, 1.0, 1.0, 1.0]);
        list.capsule_outline([0.0, -4.0], 2.0, 1.0, 0.3, 16, 1.0, [1.0, 0.0, 1.0, 1.0]);
        target.render(&mut renderer, &list, &camera);
        let img = target.read_rgba8();
        assert!(near(px(&img, 64, 27, 34), [255, 0, 0, 255], 2), "frame {frame}");
        // The outline circle at radius 6 = 24 px: pixel (56, 32).
        assert!(px(&img, 64, 55, 32)[1].max(px(&img, 64, 56, 32)[1]) > 100, "frame {frame}");
    }
}

#[test]
fn software_adapter_renders_the_same_circle() {
    // WARP (Windows) or llvmpipe (Linux): the CI path when there is no GPU.
    let Some((_guard, gpu)) = gpu_with(WgpuOptions { force_software: true, ..Default::default() }) else { return };
    let camera = Camera::new([0.0, 0.0], 8.0);
    let mut list = RenderList::new();
    list.circle([2.0, 0.0], 3.0, RED);
    list.capsule([-3.0, -4.0], 2.0, 1.0, 0.5, [0.0, 1.0, 0.0, 1.0]);
    let img = render(&gpu, 64, 64, &list, &camera);
    assert!(near(px(&img, 64, 40, 32), [255, 0, 0, 255], 2));
    let area = red_area(&img);
    assert!((area - 405.0).abs() < 405.0 * 0.08, "area {area}");
}

#[test]
fn frame_stats_track_empty_growing_warm_and_resized_frames() {
    let Some((_guard, gpu)) = gpu() else { return };
    let camera = Camera::new([0.0, 0.0], 8.0);
    let mut target = OffscreenTarget::new(&gpu, 64, 64, TextureFormat::Rgba8Unorm);
    let mut renderer = Renderer::new(gpu.clone(), target.format());
    renderer.clear = Some(BLACK);
    assert_eq!(
        renderer.last_frame_stats(),
        orr_render::FrameStats::default()
    );
    let mut list = RenderList::new();
    target.render(&mut renderer, &list, &camera);
    let empty = renderer.last_frame_stats();
    assert_eq!(
        empty.main,
        orr_render::PassStats {
            passes: 1,
            draw_calls: 0,
            instances: 0
        }
    );
    assert_eq!(empty.shadow, orr_render::PassStats::default());
    assert_eq!(
        (
            empty.shape_instances,
            empty.mesh_instances,
            empty.line_instances
        ),
        (0, 0, 0)
    );
    assert_eq!((empty.upload_calls, empty.upload_bytes), (1, 32)); // 2D globals
    assert_eq!(empty.buffer_reallocations, 0);
    assert_eq!(
        (empty.attachment_allocations, empty.attachment_reallocations),
        (0, 0)
    );
    assert_eq!(empty.msaa_samples, 1);
    assert!(
        empty.cpu_prepare_time.is_some()
            && empty.cpu_encode_time.is_some()
            && empty.cpu_submit_time.is_some()
    );
    assert_eq!(px(&target.read_rgba8(), 64, 32, 32), [0, 0, 0, 255]);

    list.circle([2.0, 0.0], 3.0, RED);
    // Cross the initial capacity of both instance buffers; the extras are offscreen.
    for _ in 0..1025 {
        list.circle([100.0, 100.0], 1.0, RED);
        list.line([100.0, 100.0], [101.0, 101.0], 1.0, RED);
    }
    target.render(&mut renderer, &list, &camera);
    let cold = renderer.last_frame_stats();
    assert_eq!(
        (
            cold.shape_instances,
            cold.mesh_instances,
            cold.line_instances
        ),
        (1026, 0, 1025)
    );
    assert_eq!(
        cold.main,
        orr_render::PassStats {
            passes: 1,
            draw_calls: 2,
            instances: 2051
        }
    );
    assert_eq!(cold.shadow, orr_render::PassStats::default());
    assert_eq!(cold.upload_calls, 3);
    assert_eq!(
        cold.upload_bytes,
        32 + (1026 * std::mem::size_of::<orr_render::ShapeInstance>()
            + 1025 * std::mem::size_of::<orr_render::LineInstance>()) as u64
    );
    assert_eq!(cold.buffer_reallocations, 2);
    let first = target.read_rgba8();
    assert!(near(px(&first, 64, 40, 32), [255, 0, 0, 255], 2));

    target.render(&mut renderer, &list, &camera);
    let warm = renderer.last_frame_stats();
    assert_eq!(warm.main, cold.main);
    assert_eq!(
        (warm.upload_calls, warm.upload_bytes),
        (cold.upload_calls, cold.upload_bytes)
    );
    assert_eq!(warm.buffer_reallocations, 0);
    assert_eq!(
        target.read_rgba8(),
        first,
        "instrumentation preserves warm-frame pixels"
    );

    assert!(target.resize(80, 40));
    list.clear();
    target.render(&mut renderer, &list, &camera);
    let resized = renderer.last_frame_stats();
    assert_eq!(resized.main, empty.main);
    assert_eq!((resized.shape_instances, resized.line_instances), (0, 0));
    assert_eq!((resized.upload_calls, resized.upload_bytes), (1, 32));
    assert_eq!(resized.buffer_reallocations, 0);
    assert_eq!(
        (
            resized.attachment_allocations,
            resized.attachment_reallocations
        ),
        (0, 0),
        "the caller's target resize is not a renderer allocation"
    );
    assert_eq!(px(&target.read_rgba8(), 80, 40, 20), [0, 0, 0, 255]);
}

/// Draws `list` with the images "sheet" (two cells: red with a green left column, and blue), "fade" and "tall" (red over blue) in a 64 x 64 picture.
fn render_pictures(gpu: &Wgpu, list: &RenderList, smooth: bool) -> Vec<u8> {
    let (r, g, b) = ([255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255]);
    let sheet: Vec<u8> = [g, r, b, b, g, r, b, b].concat();
    // A clear white pixel beside an opaque red one.
    let fade: Vec<u8> = [r, [255, 255, 255, 0]].concat();
    let mut renderer = Renderer::new(gpu.clone(), TextureFormat::Rgba8UnormSrgb);
    renderer.clear = Some(BLACK);
    renderer.set_image("sheet", &PictureImage::from_rgba8(4, 2, &sheet, smooth).unwrap());
    renderer.set_image("fade", &PictureImage::from_rgba8(2, 1, &fade, smooth).unwrap());
    renderer.set_image("tall", &PictureImage::from_rgba8(1, 2, &[r, b].concat(), smooth).unwrap());
    let target = OffscreenTarget::new(gpu, 64, 64, TextureFormat::Rgba8UnormSrgb);
    target.render_into(|_, view, size| renderer.draw(view, size, list, &Camera::new([0.0, 0.0], 1.0)));
    target.read_rgba8()
}

const WHITE: [f32; 4] = [1.0; 4];

#[test]
fn a_picture_shows_its_cell_upright_mirrored_and_turned() {
    let Some((_g, gpu)) = gpu() else { return };
    let sheet = Picture::new("sheet").cell(2, 1, 0);
    let draw = |picture: Picture, rot: f32| {
        let mut list = RenderList::new();
        list.picture(picture, [0.0, 0.0], [0.5, 0.5], rot, WHITE);
        render_pictures(&gpu, &list, false)
    };
    let (red, green, blue, black) = ([255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255], [0, 0, 0, 255]);
    let plain = draw(sheet, 0.0);
    assert_eq!((px(&plain, 64, 20, 32), px(&plain, 64, 44, 32), px(&plain, 64, 47, 32)), (green, red, red), "no blue from the next cell");
    assert_eq!((px(&plain, 64, 12, 32), px(&plain, 64, 52, 32)), (black, black));
    let mirrored = draw(sheet.flip_x(true), 0.0);
    assert_eq!((px(&mirrored, 64, 20, 32), px(&mirrored, 64, 44, 32)), (red, green));
    let turned = draw(sheet, std::f32::consts::FRAC_PI_2);
    assert_eq!((px(&turned, 64, 32, 44), px(&turned, 64, 32, 20)), (green, red), "a quarter turn to the left takes the left side down");
    assert_eq!(px(&draw(sheet.cell(2, 1, 1), 0.0), 64, 32, 32), blue);
    assert_eq!(px(&draw(Picture::new("nothing"), 0.0), 64, 32, 32), [255, 0, 255, 255], "a name without an image");
}

#[test]
fn a_picture_without_a_height_keeps_the_proportions_of_the_image() {
    let Some((_g, gpu)) = gpu() else { return };
    let mut list = RenderList::new();
    list.picture(Picture::new("sheet"), [0.0, 0.0], [0.5, 0.0], 0.0, WHITE);
    let out = render_pictures(&gpu, &list, false);
    // 32 x 16 pixels: rows 24 to 39.
    assert_ne!(px(&out, 64, 40, 25), [0, 0, 0, 255]);
    assert_eq!(px(&out, 64, 40, 22), [0, 0, 0, 255]);
}

#[test]
fn a_tiled_picture_repeats_from_the_top_left_corner_and_is_cut_off_at_the_end() {
    let Some((_g, gpu)) = gpu() else { return };
    let (red, green, blue, black) = ([255, 0, 0, 255], [0, 255, 0, 255], [0, 0, 255, 255], [0, 0, 0, 255]);
    let draw = |picture: Picture, half: [f32; 2], rot: f32, smooth: bool| {
        let mut list = RenderList::new();
        list.picture(picture, [0.0, 0.0], half, rot, WHITE);
        render_pictures(&gpu, &list, smooth)
    };
    let row = |out: &[u8], xs: &[u32]| xs.iter().map(|x| px(out, 64, *x, 32)).collect::<Vec<_>>();
    // One image is 32 pixels wide, so each of its four columns has 8.
    let whole = Picture::new("sheet").tile(1.0);
    assert_eq!(row(&draw(whole, [1.0, 1.0], 0.0, false), &[4, 12, 20, 28, 36, 44, 52, 60]), [green, red, blue, blue, green, red, blue, blue]);
    assert_eq!(row(&draw(whole.flip_x(true), [1.0, 1.0], 0.0, false), &[4, 20, 28, 36, 60]), [blue, red, green, blue, green]);
    // 16 pixels wide and 32 high, in a rectangle 48 pixels high: one and a half, from the top.
    let tall = draw(Picture::new("tall").tile(0.5), [1.0, 0.75], 0.0, false);
    assert_eq!([4, 12, 20, 28, 36, 44, 52, 60].map(|y| px(&tall, 64, 32, y)), [black, red, red, blue, blue, red, red, black]);
    let turned = draw(Picture::new("tall").tile(0.5), [1.0, 0.75], std::f32::consts::FRAC_PI_2, false);
    assert_eq!(row(&turned, &[4, 12, 28, 44, 60]), [black, red, blue, red, black], "the tiles turn with the picture");

    // One cell of a sheet: its neighbor never shows, also where the tiles meet.
    let cell = draw(Picture::new("sheet").cell(2, 1, 0).tile(0.3), [1.0, 1.0], 0.0, true);
    assert!((0..64).all(|x| (0..64).all(|y| px(&cell, 64, x, y)[2] <= 2 && px(&cell, 64, x, y)[3] == 255)));
    assert!((0..64).filter(|x| px(&cell, 64, *x, 32)[1] == 255).count() >= 6, "about seven tiles beside each other");
}

#[test]
fn smooth_tiles_go_over_into_each_other_without_a_seam() {
    let Some((_g, gpu)) = gpu() else { return };
    let mut list = RenderList::new();
    list.picture(Picture::new("sheet").tile(1.0), [0.0, 0.0], [1.0, 1.0], 0.0, WHITE);
    let out = render_pictures(&gpu, &list, true);
    // The blue end of one image meets the green start of the next one between the pixels 31 and 32.
    for x in [31, 32] {
        let [_, g, b, _] = px(&out, 64, x, 32);
        assert!(g > 150 && g < 220 && b > 150 && b < 220, "{x}: {g} {b}");
    }
}

#[test]
fn pictures_and_shapes_cover_each_other_in_the_order_of_the_list() {
    let Some((_g, gpu)) = gpu() else { return };
    let blue = Picture::new("sheet").cell(2, 1, 1);
    let mut list = RenderList::new();
    list.picture(blue, [-0.5, 0.0], [0.25, 0.25], 0.0, WHITE);
    list.quad([-0.5, 0.0], [0.1, 0.1], 0.0, WHITE);
    list.quad([0.5, 0.0], [0.25, 0.25], 0.0, WHITE);
    list.picture(blue, [0.5, 0.0], [0.1, 0.1], 0.0, [1.0, 1.0, 1.0, 0.5]);
    let out = render_pictures(&gpu, &list, false);
    assert_eq!((px(&out, 64, 16, 32), px(&out, 64, 10, 32)), ([255, 255, 255, 255], [0, 0, 255, 255]), "the shape is on top");
    assert!(near(px(&out, 64, 48, 32), [188, 188, 255, 255], 2), "half of the picture over white: {:?}", px(&out, 64, 48, 32));
    assert_eq!(px(&out, 64, 54, 32), [255, 255, 255, 255]);
}

#[test]
fn a_smooth_picture_does_not_mix_in_the_color_of_clear_pixels() {
    let Some((_g, gpu)) = gpu() else { return };
    let mut list = RenderList::new();
    list.picture(Picture::new("fade"), [0.0, 0.0], [1.0, 1.0], 0.0, WHITE);
    let out = render_pictures(&gpu, &list, true);
    let middle = px(&out, 64, 32, 32);
    assert!(middle[0] > 150 && middle[0] < 220, "half clear: {middle:?}");
    for x in 0..64 {
        let p = px(&out, 64, x, 32);
        assert!(p[1] <= 2 && p[2] <= 2, "white leaks in at {x}: {p:?}");
    }
}

#[test]
fn a_smooth_cell_drawn_small_keeps_the_next_cell_out() {
    let Some((_g, gpu)) = gpu() else { return };
    let mut list = RenderList::new();
    list.picture(Picture::new("sheet").cell(2, 1, 0), [0.0, 0.0], [0.5, 0.5], 0.0, WHITE);
    let out = render_pictures(&gpu, &list, true);
    assert!((16..48).all(|x| px(&out, 64, x, 32)[2] <= 2), "no blue");
}
