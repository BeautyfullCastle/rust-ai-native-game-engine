//! Numbers for the decision-12 change (run with `--nocapture`):
//!
//! - **drag to viewport**: from a pointer move of a body drag to the first
//!   frame whose viewport shows the body at the new place. Before the change
//!   the edit was applied to the editor's own document inside the same UI
//!   frame (0 frames of delay); now it goes to the host thread and comes back
//!   as a snapshot.
//! - **play-mode frame time with 1000 bodies**: the cost of one UI frame
//!   (layout, panels, render list; no GPU) while the host plays.
//!
//! The assertions are loose on purpose (machines differ); the printed
//! numbers are what is compared.
#![allow(clippy::disallowed_types)]
#![allow(clippy::float_arithmetic)]

mod common;

use std::time::{Duration, Instant};

use common::*;
use egui::{Event, Modifiers, PointerButton, Pos2};
use egui_kittest::Harness;
use orr_editor::editor::Editor;
use orr_editor::diagnostics::{EditorDiagnostics, LatencyStats, LATENCY_WINDOW};
use orr_editor::EditorApp;
use serde_json::json;

fn thousand_bodies() -> Editor {
    let mut ed = demo_editor();
    for i in 0..1000 {
        let x = -14.0 + (i % 40) as f32 * 0.7;
        let y = 2.0 + (i / 40) as f32 * 0.7;
        assert!(ed.spawn_body([x, y]));
    }
    ed.sync();
    ed
}

fn settle(h: &mut Harness<'_, EditorApp>) {
    for _ in 0..2 {
        h.state_mut().editor.sync();
        h.run_steps(2);
    }
}

fn print_diagnostics(phase: &str, d: EditorDiagnostics, body_count: usize) {
    let stats = |s: LatencyStats| {
        json!({
            "samples": s.samples,
            "total_samples": s.total_samples,
            "last_ms": s.last.as_secs_f64() * 1000.0,
            "max_ms": s.max.as_secs_f64() * 1000.0,
            "p95_ms": s.p95.as_secs_f64() * 1000.0,
        })
    };
    eprintln!(
        "ORR_BASELINE {}",
        json!({
            "schema_version": 1,
            "suite": "editor",
            "case": "diagnostics",
            "phase": phase,
            "scene_id": if phase == "drag" { "demo_editor" } else { "demo_editor_1000_bodies" },
            "body_count": body_count,
            "window_px": [1500, 900],
            "backend": "egui_kittest",
            "erp_connected": false,
            "gpu": false,
            "metrics": {
                "ui_frame": stats(d.ui_frame),
                "pump": stats(d.pump),
                "sync_erp_wait": stats(d.sync_erp_wait),
                "async_request": stats(d.async_request),
                "snapshot_extract": stats(d.snapshot_extract),
            },
            "pending_requests": d.pending_requests,
            "pending_high_water": d.pending_high_water,
        })
    );
    let timing = |name: &str, s: LatencyStats| {
        eprintln!(
            "MEASURE {phase} {name} CPU wall: last {:.3} / max {:.3} / p95 {:.3} ms (recent {} / {LATENCY_WINDOW}, total {})",
            s.last.as_secs_f64() * 1000.0, s.max.as_secs_f64() * 1000.0, s.p95.as_secs_f64() * 1000.0, s.samples, s.total_samples,
        );
    };
    timing("UI callback", d.ui_frame);
    timing("pump", d.pump);
    timing("blocking ERP wait", d.sync_erp_wait);
    timing("async post->ingest", d.async_request);
    timing("snapshot extraction", d.snapshot_extract);
    eprintln!("MEASURE {phase} pending ERP: {} current / {} high-water", d.pending_requests, d.pending_high_water);
}

fn median(v: &mut [f64]) -> f64 {
    v.sort_by(|a, b| a.partial_cmp(b).unwrap());
    v[v.len() / 2]
}

#[test]
fn drag_to_viewport_latency() {
    let mut h = Harness::builder().with_size([1500.0, 900.0]).with_step_dt(1.0 / 60.0).build_eframe(|_cc| EditorApp::new(demo_editor(), None));
    settle(&mut h);
    let rect = h.state().ui.viewport_rect.expect("viewport");
    let vp = h.state().ui.viewport_px;
    let t = target_named(&h.state().editor, "body_05");
    let p = xy(&field(&mut h.state_mut().editor, &t, BODY, "pos"));
    let s = h.state().editor.camera.world_to_screen(p, vp);
    let at = Pos2::new(rect.min.x + s[0], rect.min.y + s[1]);
    h.event(Event::PointerMoved(at));
    h.step();
    h.event(Event::PointerButton { pos: at, button: PointerButton::Primary, pressed: true, modifiers: Modifiers::NONE });
    h.step();
    let start_world = h.state().editor.camera.screen_to_world([at.x - rect.min.x, at.y - rect.min.y], vp);
    let (mut frames, mut millis) = (Vec::new(), Vec::new());
    for i in 1..=40 {
        // Starts past egui's 6 px click distance: a shorter first move only becomes a drag after 0.8 s.
        let moved_px = 6.0 + i as f32 * 3.0;
        let pointer = at + egui::vec2(moved_px, 0.0);
        let world = h.state().editor.camera.screen_to_world([pointer.x - rect.min.x, pointer.y - rect.min.y], vp);
        let want_x = p[0] + (world[0] - start_world[0]);
        h.event(Event::PointerMoved(pointer));
        let t0 = Instant::now();
        let mut n = 0;
        loop {
            h.step();
            n += 1;
            // Within a pixel or two of where the pointer put it (the pointer steps are whole pixels).
            let px_world = (world[0] - start_world[0]).abs() / moved_px;
            let shown = h.state().editor.bodies().iter().any(|b| (b.pos[1] - p[1]).abs() < 0.5 && (b.pos[0] - want_x).abs() < 2.5 * px_world);
            if shown || n >= 200 {
                break;
            }
        }
        let elapsed_ms = t0.elapsed().as_secs_f64() * 1000.0;
        frames.push(f64::from(n));
        millis.push(elapsed_ms);
        eprintln!(
            "ORR_BASELINE {}",
            json!({
                "schema_version": 1,
                "suite": "editor",
                "case": "drag_move",
                "scene_id": "demo_editor",
                "body_count": h.state().editor.bodies().len(),
                "window_px": [1500, 900],
                "backend": "egui_kittest",
                "erp_connected": false,
                "gpu": false,
                "move_index": i,
                "group": if i == 1 { "first" } else { "steady" },
                "frames": n,
                "wall_ms": elapsed_ms,
                "timed_out": n >= 200,
            })
        );
        if n >= 200 {
            let near: Vec<_> = h.state().editor.bodies().iter().filter(|b| (b.pos[1] - p[1]).abs() < 1.0).map(|b| b.pos).collect();
            panic!("the moved body never showed (move {i}): want x {want_x}, p {p:?}, bodies near: {near:?}, history {:?}, status {:?}", h.state().editor.history(), h.state().editor.status());
        }
    }
    h.event(Event::PointerButton { pos: at, button: PointerButton::Primary, pressed: false, modifiers: Modifiers::NONE });
    settle(&mut h);
    let worst = frames.iter().copied().fold(0.0, f64::max);
    let ms_worst = millis.iter().copied().fold(0.0, f64::max);
    eprintln!("per move (frames, ms): {:?}", frames.iter().zip(&millis).map(|(f, m)| format!("{f:.0}/{m:.1}")).collect::<Vec<_>>());
    eprintln!(
        "MEASURE drag->viewport: median {:.0} frame(s) / {:.2} ms, worst {:.0} frame(s) / {:.2} ms over 40 moves",
        median(&mut frames.clone()),
        median(&mut millis.clone()),
        worst,
        ms_worst
    );
    print_diagnostics("drag", h.state().editor.diagnostics(), h.state().editor.bodies().len());
    // The 40 ms limit is a release-build number: a debug build is several times slower.
    if !cfg!(debug_assertions) {
        assert!(ms_worst < 40.0, "a dragged body shows within a couple of display frames");
    }
}

#[test]
fn play_frame_time_with_a_thousand_bodies() {
    let ed = thousand_bodies();
    let mut h = Harness::builder().with_size([1500.0, 900.0]).with_step_dt(1.0 / 60.0).build_eframe(move |_cc| EditorApp::new(ed, None));
    settle(&mut h);
    let time_steps = |h: &mut Harness<'_, EditorApp>, n: u32, phase: &str| -> (f64, f64) {
        let (mut total, mut worst) = (0.0f64, 0.0f64);
        for frame_index in 0..n {
            let t = Instant::now();
            h.step();
            let ms = t.elapsed().as_secs_f64() * 1000.0;
            eprintln!(
                "ORR_BASELINE {}",
                json!({
                    "schema_version": 1,
                    "suite": "editor",
                    "case": "ui_frame",
                    "scene_id": "demo_editor_1000_bodies",
                    "body_count": h.state().editor.bodies().len(),
                    "window_px": [1500, 900],
                    "backend": "egui_kittest",
                    "erp_connected": false,
                    "gpu": false,
                    "phase": phase,
                    "frame_index": frame_index,
                    "wall_ms": ms,
                })
            );
            total += ms;
            worst = worst.max(ms);
        }
        (total / f64::from(n), worst)
    };
    let (edit_mean, _) = time_steps(&mut h, 60, "edit");
    eprintln!("MEASURE edit-mode UI frame (1000+ bodies): {edit_mean:.3} ms");
    print_diagnostics("edit", h.state().editor.diagnostics(), h.state().editor.bodies().len());

    h.state_mut().editor.play();
    h.run_steps(5);
    let t0 = h.state().editor.sim().head_tick;
    let wall = Instant::now();
    let (mean, worst) = time_steps(&mut h, 240, "play_1x");
    let secs = wall.elapsed().as_secs_f64();
    let t1 = h.state_mut().editor.host_call("sim.state", json!({})).unwrap()["head_tick"].as_u64().unwrap();
    eprintln!("MEASURE play-mode UI frame (1000+ bodies, local host thread, 1x): mean {mean:.3} ms, worst {worst:.3} ms, host ran {} ticks in {secs:.2} s", t1 - t0);

    print_diagnostics("play 1x", h.state().editor.diagnostics(), h.state().editor.bodies().len());

    // The host at 4x: the UI frame does not get slower, the host thread does the simulating.
    h.state_mut().editor.set_speed(4.0);
    h.state_mut().editor.control(orr_bridge::ControlOp::Play);
    let (mean4, worst4) = time_steps(&mut h, 240, "play_4x");
    eprintln!("MEASURE play-mode UI frame (4x): mean {mean4:.3} ms, worst {worst4:.3} ms");

    print_diagnostics("play 4x", h.state().editor.diagnostics(), h.state().editor.bodies().len());

    // How fast the host simulates (a blocking step of 600 ticks, which also publishes one frame).
    h.state_mut().editor.pause();
    let t = Instant::now();
    h.state_mut().editor.step(600);
    let per_tick = t.elapsed().as_secs_f64() * 1000.0 / 600.0;
    eprintln!("MEASURE host simulation: {per_tick:.3} ms per tick (600-tick step, 1000+ bodies)");
    print_diagnostics("600-tick step", h.state().editor.diagnostics(), h.state().editor.bodies().len());
    assert!(mean < 50.0 && mean4 < 50.0, "the UI stays responsive");
    let _ = Duration::ZERO;
}
