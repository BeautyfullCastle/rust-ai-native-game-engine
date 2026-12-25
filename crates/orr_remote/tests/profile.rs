//! `sim.profile`: off by default, needs `sim_control` to switch, survives a
//! new session, and does not change the simulation.

mod common;

use common::*;
use orr_remote::{ErpClient, PERMISSION_DENIED};
use serde_json::{json, Value as J};

fn steps(c: &mut ErpClient, n: u64) -> u64 {
    checksum(&c.call("sim.step", json!({"n": n})).unwrap())
}

fn names(p: &J) -> Vec<&str> {
    p["systems"].as_array().unwrap().iter().map(|s| s["name"].as_str().unwrap()).collect()
}

#[test]
fn profile_records_systems_without_changing_the_simulation() {
    let host = TestHost::standard();
    let mut c = host.client("tok-all");
    c.call("sim.start", J::Null).unwrap();
    let off = steps(&mut c, 130);
    let p = c.call("sim.profile", J::Null).unwrap();
    assert_eq!((&p["enabled"], u(&p, "ticks")), (&json!(false), 0), "off by default: {p}");
    c.call("sim.stop", J::Null).unwrap();

    // Switched on without a session: the next session is recorded.
    assert_eq!(c.call("sim.profile_set", json!({"enabled": true})).unwrap()["enabled"], true);
    c.call("sim.start", J::Null).unwrap();
    assert_eq!(steps(&mut c, 130), off, "the same checksum with the profiler on");
    let p = c.call("sim.profile", J::Null).unwrap();
    assert_eq!((u(&p, "window"), u(&p, "ticks"), u(&p, "first_tick"), u(&p, "last_tick")), (120, 120, 11, 130));
    assert!(names(&p).contains(&"PaddleSystem"), "{p}");
    for s in p["systems"].as_array().unwrap().iter().chain([&p["total"]]) {
        assert!(u(s, "mean_ns") <= u(s, "max_ns") && u(s, "p95_ns") <= u(s, "max_ns") && u(s, "last_ns") <= u(s, "max_ns"), "{s}");
    }
    let ticks = p["tick_ns"].as_array().unwrap();
    assert_eq!(ticks.len(), 120);
    assert_eq!(ticks[119], p["total"]["last_ns"]);
    assert!(u(&p["total"], "max_ns") > 0);

    // Setting it on again keeps the samples; off keeps them readable and records no more.
    assert_eq!(u(&c.call("sim.profile_set", json!({"enabled": true})).unwrap(), "ticks"), 120);
    c.call("sim.profile_set", json!({"enabled": false})).unwrap();
    steps(&mut c, 5);
    let p = c.call("sim.profile", J::Null).unwrap();
    assert_eq!((&p["enabled"], u(&p, "last_tick")), (&json!(false), 130));

    // On again in a running session starts with no samples, and so does a new session.
    c.call("sim.profile_set", json!({"enabled": true})).unwrap();
    steps(&mut c, 2);
    assert_eq!(u(&c.call("sim.profile", J::Null).unwrap(), "ticks"), 2);
    c.call("sim.stop", J::Null).unwrap();
    assert_eq!(u(&c.call("sim.profile", J::Null).unwrap(), "ticks"), 2, "readable after the session ended");
    c.call("sim.start", J::Null).unwrap();
    assert_eq!(u(&c.call("sim.profile", J::Null).unwrap(), "ticks"), 0);
}

#[test]
fn profile_checks_capability_and_parameters() {
    let host = TestHost::standard();
    let mut reader = host.client("tok-read");
    assert_eq!(reader.call("sim.profile", J::Null).unwrap()["systems"], json!([]));
    let e = reader.call("sim.profile_set", json!({"enabled": true})).unwrap_err();
    assert!(format!("{e:?}").contains(&PERMISSION_DENIED.to_string()), "{e:?}");
    let mut c = host.client("tok-all");
    for bad in [J::Null, json!({"enabled": 1}), json!([true])] {
        assert!(c.call("sim.profile_set", bad).is_err());
    }
    assert_eq!(c.call("sim.profile", J::Null).unwrap()["enabled"], false);
}
