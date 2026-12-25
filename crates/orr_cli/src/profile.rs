//! `orr profile`: how long each simulation system of the play session takes.

// The floats are wall-clock times formatted for a person, never simulation values.
#![allow(clippy::float_arithmetic)]

use std::time::{Duration, Instant};

use serde_json::{json, Value as J};

use crate::args::parse;
use crate::{CliErr, Ctx};

/// Ticks the host keeps per system.
const WINDOW: u64 = 120;

/// Runs the command.
pub fn run(ctx: &mut Ctx, args: &[String]) -> Result<(), CliErr> {
    let parsed = parse(args, &[("--ticks", true), ("--off", false)], false)?;
    if let Some(extra) = parsed.pos.first() {
        return Err(CliErr::Usage(format!("unexpected argument '{extra}'")));
    }
    if parsed.has("--off") {
        let report = ctx.call("sim.profile", json!({"enable": false}))?;
        ctx.emit("Profiling is off.", &report);
        return Ok(());
    }
    let wanted = parsed
        .num("--ticks")?
        .map_or(WINDOW, |n| n.clamp(1, WINDOW));
    let mut report = ctx.call("sim.profile", json!({"enable": true}))?;
    let mut state = ctx.call("sim.state", json!({}))?;
    let tick_rate = state["tick_rate"].as_u64().unwrap_or(60).max(1);
    // Twice the time the ticks take at 1x, so a slowed or overloaded host still ends the wait.
    let deadline = Instant::now() + Duration::from_secs(2 + 2 * wanted / tick_rate);
    while state["playing"] == true && held(&report) < wanted && Instant::now() < deadline {
        std::thread::sleep(Duration::from_millis(100));
        report = ctx.call("sim.profile", json!({}))?;
        state = ctx.call("sim.state", json!({}))?;
    }
    let text = text(&report, &state);
    for key in ["mode", "playing", "tick_rate"] {
        report[key] = state[key].clone();
    }
    ctx.emit(&text, &report);
    Ok(())
}

fn held(report: &J) -> u64 {
    report["ticks"].as_u64().unwrap_or(0)
}

fn micros(value: &J) -> f64 {
    value.as_f64().unwrap_or(0.0)
}

fn session_line(state: &J) -> &'static str {
    match (state["mode"] == "play", state["playing"] == true) {
        (false, _) => "no play session",
        (true, false) => "play session paused",
        (true, true) => "playing",
    }
}

fn text(report: &J, state: &J) -> String {
    if held(report) == 0 {
        let next = if state["mode"] == "play" {
            "Run `orr sim play` or `orr sim step 120`"
        } else {
            "Run `orr sim start`, then `orr sim play` or `orr sim step 120`"
        };
        return format!(
            "Profiling is on, but no tick is measured yet ({}).\n{next}, then `orr profile` again.",
            session_line(state)
        );
    }
    let tick = &report["tick"];
    let tick_rate = state["tick_rate"].as_u64().unwrap_or(60).max(1);
    let mut out = format!(
        "{} ticks measured ({}). Tick: avg {:.1} us, p95 {:.1} us, max {:.1} us. Budget {:.1} us at {tick_rate} ticks/s.\n",
        held(report),
        session_line(state),
        micros(&tick["avg_us"]),
        micros(&tick["p95_us"]),
        micros(&tick["max_us"]),
        1_000_000.0 / tick_rate as f64,
    );
    out.push_str(&table(&report["systems"]));
    out
}

/// The systems, slowest average first.
fn table(systems: &J) -> String {
    let mut systems: Vec<&J> = systems
        .as_array()
        .map(|a| a.iter().collect())
        .unwrap_or_default();
    systems.sort_by(|a, b| micros(&b["avg_us"]).total_cmp(&micros(&a["avg_us"])));
    let name = |system: &J| system["name"].as_str().unwrap_or("").to_string();
    let width = systems
        .iter()
        .map(|s| name(s).len())
        .max()
        .unwrap_or(0)
        .max(6);
    let mut out = format!(
        "{:width$}  {:>10}  {:>10}  {:>10}  {:>10}  {:>6}\n",
        "system", "avg us", "p95 us", "max us", "last us", "share"
    );
    for system in systems {
        out.push_str(&format!(
            "{:width$}  {:>10.1}  {:>10.1}  {:>10.1}  {:>10.1}  {:>5.1}%\n",
            name(system),
            micros(&system["avg_us"]),
            micros(&system["p95_us"]),
            micros(&system["max_us"]),
            micros(&system["last_us"]),
            micros(&system["share"]) * 100.0,
        ));
    }
    out
}
