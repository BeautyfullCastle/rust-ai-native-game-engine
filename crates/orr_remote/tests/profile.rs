//! `sim.profile`: off by default, one row per system, a bounded window.
#![allow(clippy::disallowed_types)]

mod common;

use common::*;
use orr_sample::physics_game::PhysGame;
use orr_sim::Game;
use serde_json::{json, Value as J};

fn names(report: &J) -> Vec<String> {
    report["systems"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["name"].as_str().unwrap().to_string())
        .collect()
}

fn schedule() -> Vec<String> {
    PhysGame::systems()
        .iter()
        .map(|s| s.name().to_string())
        .collect()
}

#[test]
fn profiling_is_off_until_enabled_and_lists_systems_in_schedule_order() {
    let host = TestHost::standard();
    let mut driver = host.client("tok-all");
    let mut reader = host.client("tok-read");
    driver.call("sim.start", json!({})).unwrap();
    driver.call("sim.step", json!({"n": 5})).unwrap();
    let off = reader.call("sim.profile", J::Null).unwrap();
    assert_eq!(
        (off["enabled"].as_bool(), u(&off, "ticks")),
        (Some(false), 0)
    );
    assert!(names(&off).is_empty());

    assert_eq!(
        reader.call("sim.profile", json!({"enable": true})).unwrap()["enabled"],
        true
    );
    driver.call("sim.step", json!({"n": 30})).unwrap();
    let on = reader.call("sim.profile", J::Null).unwrap();
    assert_eq!(u(&on, "ticks"), 30);
    assert_eq!(names(&on), schedule());
    assert_eq!(on["recent_tick_us"].as_array().unwrap().len(), 30);
    let shares: f64 = on["systems"]
        .as_array()
        .unwrap()
        .iter()
        .map(|s| s["share"].as_f64().unwrap())
        .sum();
    assert!(
        shares > 0.0 && shares <= 1.0,
        "the systems are parts of the tick: {shares}"
    );

    // A new session is measured too, and the window stays bounded.
    driver.call("sim.stop", json!({})).unwrap();
    driver.call("sim.start", json!({})).unwrap();
    driver.call("sim.step", json!({"n": 200})).unwrap();
    let full = reader.call("sim.profile", J::Null).unwrap();
    assert_eq!(u(&full, "ticks"), 120);
    assert_eq!(full["recent_tick_us"].as_array().unwrap().len(), 120);

    // Switched off, the samples stay and do not change.
    let kept = reader
        .call("sim.profile", json!({"enable": false}))
        .unwrap();
    driver.call("sim.step", json!({"n": 3})).unwrap();
    assert_eq!(reader.call("sim.profile", J::Null).unwrap(), kept);
    // Switching on again starts over.
    assert_eq!(
        u(
            &reader.call("sim.profile", json!({"enable": true})).unwrap(),
            "ticks"
        ),
        0
    );

    let bad = reader.call_err("sim.profile", json!({"enable": "yes"}));
    assert_eq!(bad.kind(), Some("invalid_params"));
}
