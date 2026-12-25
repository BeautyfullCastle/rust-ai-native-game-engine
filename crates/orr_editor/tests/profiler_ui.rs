//! The Profiler tab of the bottom panel.
//!
//! A screenshot is written only when `ORR_PROFILER_SHOT` names a PNG path.
#![allow(clippy::disallowed_types)]

mod common;

use std::time::{Duration, Instant};

use common::*;
use egui_kittest::kittest::Queryable;
use egui_kittest::Harness;
use orr_editor::EditorApp;

fn wait_for(h: &mut Harness<'_, EditorApp>, what: &str, pred: impl Fn(&EditorApp) -> bool) {
    let end = Instant::now() + Duration::from_secs(10);
    while !pred(h.state()) {
        assert!(Instant::now() < end, "timed out waiting for {what}");
        h.step();
        std::thread::sleep(Duration::from_millis(5));
    }
    h.run_steps(2);
}

#[test]
fn the_tab_switches_profiling_on_and_lists_the_systems() {
    let shot = std::env::var_os("ORR_PROFILER_SHOT");
    let editor = demo_editor();
    let builder = Harness::builder()
        .with_size([1400.0, 900.0])
        .with_step_dt(1.0 / 60.0);
    let builder = if shot.is_some() {
        builder.wgpu()
    } else {
        builder
    };
    let mut h = builder.build_eframe(move |_cc| EditorApp::new(editor, None));
    h.run_steps(2);

    h.get_by_label("Profiler").click();
    wait_for(&mut h, "the first answer", |app| {
        app.editor.sim_profile().is_some()
    });
    assert!(h.query_by_label_contains("Profiling is off").is_some());
    assert!(h.query_by_label("Editor latencies").is_some());

    h.get_by_label("Profile systems").click();
    wait_for(&mut h, "profiling on", |app| {
        app.editor.sim_profile().is_some_and(|p| p.enabled)
    });
    assert!(h.query_by_label_contains("No play session").is_some());

    h.state_mut().editor.step(1);
    h.state_mut().editor.play();
    wait_for(&mut h, "measured ticks", |app| {
        app.editor.sim_profile().is_some_and(|p| p.ticks >= 120)
    });
    for label in [
        "System",
        "Share of tick",
        "PhysicsSystem",
        "PaddleSystem",
        "Whole tick",
        "Recent ticks",
    ] {
        assert!(h.query_by_label(label).is_some(), "{label}");
    }
    assert!(h.query_by_label_contains("ticks/s").is_some());
    if let Some(path) = shot {
        // Pull the dock splitter up so the whole tab is in the picture.
        h.drag_at(egui::pos2(700.0, 753.0));
        h.run_steps(2);
        h.drop_at(egui::pos2(700.0, 570.0));
        h.run_steps(4);
        h.render()
            .expect("render the editor window")
            .save(path)
            .expect("write the screenshot");
    }

    h.get_by_label("Profile systems").click();
    wait_for(&mut h, "profiling off", |app| {
        app.editor.sim_profile().is_some_and(|p| !p.enabled)
    });
    assert!(h.query_by_label_contains("Profiling is off").is_some());
}
