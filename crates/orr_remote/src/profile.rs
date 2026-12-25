//! `sim.profile`: how long each system of the play session takes.
//!
//! The simulation has no clock. It reports each finished system to a
//! [`StepObserver`]; the one here reads the host's clock and keeps the last
//! [`WINDOW`] ticks. Off by default: then no observer is installed.

use std::collections::VecDeque;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use orr_edit::PlayController;
use orr_sim::{Game, StepObserver};
use serde_json::{json, Value as J};

/// How many ticks are kept.
pub(crate) const WINDOW: usize = 120;

/// The times of one tick, in nanoseconds.
#[derive(Default)]
struct Row {
    tick: u64,
    /// One per system, in the order they run.
    systems: Vec<u64>,
}

#[derive(Default)]
struct Samples {
    names: Vec<&'static str>,
    rows: VecDeque<Row>,
}

type Shared = Arc<Mutex<Samples>>;

/// Samples are plain numbers and only whole rows are stored, so a panic
/// elsewhere cannot leave them half-written.
fn lock(shared: &Shared) -> MutexGuard<'_, Samples> {
    shared.lock().unwrap_or_else(PoisonError::into_inner)
}

/// Times the systems of one play session.
struct Recorder {
    shared: Shared,
    names: Vec<&'static str>,
    row: Row,
    /// When the running system started.
    mark: Instant,
}

impl StepObserver for Recorder {
    fn tick_started(&mut self, tick: u64) {
        self.names.clear();
        self.row.tick = tick;
        self.row.systems.clear();
        self.mark = Instant::now();
    }

    fn system_finished(&mut self, _index: u16, name: &'static str) {
        let now = Instant::now();
        self.names.push(name);
        self.row.systems.push(u64::try_from(now.duration_since(self.mark).as_nanos()).unwrap_or(u64::MAX));
        self.mark = now;
    }

    fn tick_finished(&mut self, _tick: u64) {
        let mut samples = lock(&self.shared);
        if samples.names != self.names {
            samples.names.clone_from(&self.names);
            samples.rows.clear();
        }
        // The row that falls out of the window becomes the next one to fill.
        let next = if samples.rows.len() >= WINDOW { samples.rows.pop_front() } else { None };
        samples.rows.push_back(std::mem::replace(&mut self.row, next.unwrap_or_default()));
    }
}

/// The profiler of a host. The setting outlives a play session; the samples
/// are those of the current session, or of the last one after it ended.
#[derive(Default)]
pub(crate) struct Profiler {
    enabled: bool,
    shared: Shared,
}

impl Profiler {
    /// Turns recording on or off. Turning it on starts with no samples;
    /// turning it off keeps them readable. No change if it already is so.
    pub(crate) fn set_enabled<G: Game>(&mut self, on: bool, play: Option<&mut PlayController<G>>) {
        if on == self.enabled {
            return;
        }
        self.enabled = on;
        if on {
            self.attach(play);
        } else if let Some(pc) = play {
            pc.session_mut().set_step_observer(None);
        }
    }

    /// Starts recording `play` (a new session) if the profiler is on.
    pub(crate) fn attach<G: Game>(&mut self, play: Option<&mut PlayController<G>>) {
        if !self.enabled {
            return;
        }
        // A new buffer: the recorder of an earlier session cannot write into it.
        self.shared = Shared::default();
        if let Some(pc) = play {
            pc.session_mut().set_step_observer(Some(Box::new(Recorder {
                shared: self.shared.clone(),
                names: Vec::new(),
                row: Row::default(),
                mark: Instant::now(),
            })));
        }
    }

    /// The `sim.profile` result.
    pub(crate) fn report(&self) -> J {
        let samples = lock(&self.shared);
        let totals: Vec<u64> = samples.rows.iter().map(|r| r.systems.iter().fold(0, |a: u64, &b| a.saturating_add(b))).collect();
        let systems: Vec<J> = samples
            .names
            .iter()
            .enumerate()
            .map(|(i, name)| {
                let times: Vec<u64> = samples.rows.iter().map(|r| r.systems[i]).collect();
                let mut o = stats(&times);
                o["index"] = json!(i);
                o["name"] = json!(name);
                o
            })
            .collect();
        json!({
            "enabled": self.enabled,
            "window": WINDOW,
            "ticks": samples.rows.len(),
            "first_tick": samples.rows.front().map(|r| r.tick),
            "last_tick": samples.rows.back().map(|r| r.tick),
            "total": stats(&totals),
            "systems": systems,
            "tick_ns": totals,
        })
    }
}

/// Last, mean, 95th percentile (nearest rank) and maximum; zeros if empty.
fn stats(times: &[u64]) -> J {
    let mut sorted = times.to_vec();
    sorted.sort_unstable();
    let n = sorted.len();
    let sum: u128 = sorted.iter().map(|&t| u128::from(t)).sum();
    let mean = u64::try_from(sum / n.max(1) as u128).unwrap_or(u64::MAX);
    let p95 = if n == 0 { 0 } else { sorted[(n * 95).div_ceil(100) - 1] };
    json!({
        "last_ns": times.last().copied().unwrap_or(0),
        "mean_ns": mean,
        "p95_ns": p95,
        "max_ns": sorted.last().copied().unwrap_or(0),
    })
}

#[cfg(test)]
mod tests {
    use super::*;

    fn recorder(p: &Profiler) -> Recorder {
        Recorder { shared: p.shared.clone(), names: Vec::new(), row: Row::default(), mark: Instant::now() }
    }

    #[test]
    fn stats_use_the_nearest_rank() {
        let times: Vec<u64> = (1..=100).rev().collect();
        assert_eq!(stats(&times), json!({"last_ns": 1, "mean_ns": 50, "p95_ns": 95, "max_ns": 100}));
        assert_eq!(stats(&[7]), json!({"last_ns": 7, "mean_ns": 7, "p95_ns": 7, "max_ns": 7}));
        assert_eq!(stats(&[]), json!({"last_ns": 0, "mean_ns": 0, "p95_ns": 0, "max_ns": 0}));
        assert_eq!(stats(&[u64::MAX, u64::MAX])["mean_ns"], json!(u64::MAX));
    }

    #[test]
    fn only_the_newest_whole_ticks_are_kept() {
        let p = Profiler::default();
        let mut r = recorder(&p);
        for tick in 1..=WINDOW as u64 + 5 {
            r.tick_started(tick);
            r.system_finished(0, "a");
            r.system_finished(1, "b");
            r.tick_finished(tick);
        }
        // A tick that stopped half-way (a system panicked) is not a sample.
        r.tick_started(999);
        r.system_finished(0, "a");
        let j = p.report();
        assert_eq!((&j["ticks"], &j["first_tick"], &j["last_tick"]), (&json!(WINDOW), &json!(6), &json!(WINDOW + 5)));
        assert_eq!(j["tick_ns"].as_array().unwrap().len(), WINDOW);
        let names: Vec<&str> = j["systems"].as_array().unwrap().iter().map(|s| s["name"].as_str().unwrap()).collect();
        assert_eq!(names, ["a", "b"]);
    }
}
