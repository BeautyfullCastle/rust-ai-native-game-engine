//! `sim.profile`: wall-clock time of each simulation system of the play session.
//!
//! The host is the observer's clock. It keeps the last [`WINDOW`] steps per
//! system in fixed rings, so a measured tick allocates nothing. Off until a
//! client asks. Every step of the play session counts: live ticks, `sim.step`,
//! replay playback and the ticks a seek runs again. Verification runs use their
//! own simulations and are not counted.

use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::Instant;

use orr_sim::{Game, StepObserver};
use serde_json::{json, Value as J};

use crate::dispatch::{ErpTarget, P};
use crate::error::RpcError;

/// Steps kept per system.
pub(crate) const WINDOW: usize = 120;

#[derive(Clone)]
struct Ring {
    nanos: [u64; WINDOW],
    len: usize,
    next: usize,
}

impl Default for Ring {
    fn default() -> Self {
        Self {
            nanos: [0; WINDOW],
            len: 0,
            next: 0,
        }
    }
}

struct Stats {
    last: u64,
    average: u64,
    p95: u64,
    max: u64,
}

impl Ring {
    fn push(&mut self, nanos: u64) {
        self.nanos[self.next] = nanos;
        self.next = (self.next + 1) % WINDOW;
        self.len = (self.len + 1).min(WINDOW);
    }

    /// Oldest first.
    fn values(&self) -> impl Iterator<Item = u64> + '_ {
        let start = (self.next + WINDOW - self.len) % WINDOW;
        (0..self.len).map(move |i| self.nanos[(start + i) % WINDOW])
    }

    fn stats(&self) -> Stats {
        if self.len == 0 {
            return Stats {
                last: 0,
                average: 0,
                p95: 0,
                max: 0,
            };
        }
        let mut sorted = self.nanos;
        let held = &mut sorted[..self.len];
        held.sort_unstable();
        let sum: u64 = held.iter().sum();
        Stats {
            last: self.nanos[(self.next + WINDOW - 1) % WINDOW],
            average: sum / self.len as u64,
            // Nearest rank, as in the editor's diagnostics.
            p95: held[(self.len * 95).div_ceil(100) - 1],
            max: held[self.len - 1],
        }
    }
}

struct SystemTimes {
    name: &'static str,
    started: Instant,
    ring: Ring,
}

#[derive(Default)]
struct Samples {
    tick_started: Option<Instant>,
    ticks: Ring,
    /// Schedule order.
    systems: Vec<SystemTimes>,
}

#[derive(Default)]
struct Recorder(Mutex<Samples>);

impl Recorder {
    fn samples(&self) -> MutexGuard<'_, Samples> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

fn nanos_since(start: Instant) -> u64 {
    u64::try_from(start.elapsed().as_nanos()).unwrap_or(u64::MAX)
}

impl StepObserver for Recorder {
    fn tick_started(&self) {
        self.samples().tick_started = Some(Instant::now());
    }

    fn system_started(&self, index: usize, name: &'static str) {
        let mut samples = self.samples();
        let now = Instant::now();
        match samples.systems.get_mut(index) {
            Some(system) => system.started = now,
            // Systems are reported in order, so a new index is the next one.
            None => samples.systems.push(SystemTimes {
                name,
                started: now,
                ring: Ring::default(),
            }),
        }
    }

    fn system_finished(&self, index: usize) {
        if let Some(system) = self.samples().systems.get_mut(index) {
            let nanos = nanos_since(system.started);
            system.ring.push(nanos);
        }
    }

    fn tick_finished(&self) {
        let mut samples = self.samples();
        if let Some(start) = samples.tick_started.take() {
            samples.ticks.push(nanos_since(start));
        }
    }
}

/// `thousandths / 1000` as an exact JSON number (this crate does no float arithmetic).
fn decimal(thousandths: u64) -> J {
    let text = format!("{}.{:03}", thousandths / 1000, thousandths % 1000);
    text.parse().map_or(J::Null, J::Number)
}

fn stats_json(stats: &Stats) -> J {
    json!({"last_us": decimal(stats.last), "avg_us": decimal(stats.average), "p95_us": decimal(stats.p95), "max_us": decimal(stats.max)})
}

/// The host's profiling switch and samples.
#[derive(Default)]
pub(crate) struct Profiler {
    /// `Some` while profiling is on.
    recorder: Option<Arc<Recorder>>,
    /// Samples of the last time it was on, readable after it is switched off.
    kept: Arc<Recorder>,
}

impl Profiler {
    /// Gives the running play session the observer. A new session has none.
    pub(crate) fn attach<G: Game>(&self, target: &mut ErpTarget<'_, G>) {
        if let (Some(recorder), Some(play)) = (&self.recorder, target.play.as_mut()) {
            play.session_mut().set_step_observer(Some(recorder.clone()));
        }
    }

    /// The `sim.profile` method.
    pub(crate) fn call<G: Game>(
        &mut self,
        target: &mut ErpTarget<'_, G>,
        params: &J,
    ) -> Result<J, RpcError> {
        let empty = serde_json::Map::new();
        let object = match params {
            J::Null => &empty,
            J::Object(object) => object,
            _ => return Err(RpcError::params("params must be an object")),
        };
        match P(object).opt_bool("enable")? {
            Some(true) if self.recorder.is_none() => {
                self.kept = Arc::default();
                self.recorder = Some(self.kept.clone());
                self.attach(target);
            }
            Some(false) => {
                self.recorder = None;
                if let Some(play) = target.play.as_mut() {
                    play.session_mut().set_step_observer(None);
                }
            }
            _ => {}
        }
        Ok(self.report())
    }

    fn report(&self) -> J {
        let samples = self.kept.samples();
        let tick = samples.ticks.stats();
        let systems: Vec<J> = samples
            .systems
            .iter()
            .map(|system| {
                let stats = system.ring.stats();
                let mut row = stats_json(&stats);
                row["name"] = json!(system.name);
                row["share"] = decimal(stats.average.saturating_mul(1000) / tick.average.max(1));
                row
            })
            .collect();
        json!({
            "enabled": self.recorder.is_some(),
            "ticks": samples.ticks.len,
            "tick": stats_json(&tick),
            "systems": systems,
            "recent_tick_us": samples.ticks.values().map(decimal).collect::<Vec<_>>(),
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_full_ring_keeps_the_newest_window_oldest_first() {
        let mut ring = Ring::default();
        for nanos in 1..=WINDOW as u64 + 3 {
            ring.push(nanos);
        }
        let held: Vec<u64> = ring.values().collect();
        assert_eq!((held.len(), held[0], held[WINDOW - 1]), (WINDOW, 4, 123));
        let stats = ring.stats();
        assert_eq!(
            (stats.last, stats.max, stats.p95, stats.average),
            (123, 123, 117, 63)
        );
    }
}
