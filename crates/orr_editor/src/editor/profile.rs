//! The editor's view of `sim.profile`: the switch, the newest answer and the poll.

use std::time::{Duration, Instant};

use serde_json::{json, Value as J};

use super::{Editor, Pend};

/// Least time between two polls of the host while the profiler tab is shown.
pub(crate) const POLL_EVERY: Duration = Duration::from_millis(250);
/// Ticks the host keeps, which is the most the tick graph shows.
pub(crate) const WINDOW: usize = 120;

/// Wall-clock times over the measured ticks, in microseconds.
#[derive(Clone, Copy, Debug, Default, PartialEq)]
pub struct Times {
    /// The newest tick.
    pub last_us: f64,
    /// Mean of the window.
    pub average_us: f64,
    /// Nearest-rank 95th percentile.
    pub p95_us: f64,
    /// Largest of the window.
    pub max_us: f64,
}

/// One simulation system.
#[derive(Clone, Debug, PartialEq)]
pub struct SystemRow {
    /// `System::name`.
    pub name: String,
    /// Its times.
    pub times: Times,
    /// Its part of the average tick, 0 to 1.
    pub share: f64,
}

/// The newest answer of `sim.profile`.
#[derive(Clone, Debug, Default, PartialEq)]
pub struct SimProfile {
    /// The host is measuring.
    pub enabled: bool,
    /// Measured ticks held by the host.
    pub ticks: u64,
    /// The whole step.
    pub tick: Times,
    /// Slowest average first.
    pub systems: Vec<SystemRow>,
    /// Tick times, oldest first.
    pub recent_tick_us: Vec<f64>,
}

impl SimProfile {
    fn from_json(value: &J) -> SimProfile {
        let number = |v: &J, key: &str| v.get(key).and_then(J::as_f64).unwrap_or(0.0);
        let times = |v: &J| Times {
            last_us: number(v, "last_us"),
            average_us: number(v, "avg_us"),
            p95_us: number(v, "p95_us"),
            max_us: number(v, "max_us"),
        };
        let mut systems: Vec<SystemRow> = value["systems"]
            .as_array()
            .into_iter()
            .flatten()
            .map(|row| SystemRow {
                name: row["name"].as_str().unwrap_or("").to_string(),
                times: times(row),
                share: number(row, "share"),
            })
            .collect();
        systems.sort_by(|a, b| b.times.average_us.total_cmp(&a.times.average_us));
        SimProfile {
            enabled: value["enabled"].as_bool().unwrap_or(false),
            ticks: value["ticks"].as_u64().unwrap_or(0),
            tick: times(&value["tick"]),
            systems,
            recent_tick_us: value["recent_tick_us"]
                .as_array()
                .into_iter()
                .flatten()
                .filter_map(J::as_f64)
                .collect(),
        }
    }
}

#[derive(Default)]
pub(super) struct ProfileState {
    latest: Option<SimProfile>,
    error: Option<String>,
    /// The switch position asked for and not yet answered.
    requested: Option<bool>,
    in_flight: u32,
    posted_at: Option<Instant>,
    shown_frame: Option<u64>,
}

impl Editor {
    /// The newest `sim.profile` answer, if the profiler tab has asked.
    pub fn sim_profile(&self) -> Option<&SimProfile> {
        self.profile.latest.as_ref()
    }

    /// Why the host did not answer `sim.profile`.
    pub fn sim_profile_error(&self) -> Option<&str> {
        self.profile.error.as_deref()
    }

    /// Where the profiling switch stands, counting an unanswered click.
    pub fn sim_profiling(&self) -> bool {
        self.profile
            .requested
            .unwrap_or_else(|| self.sim_profile().is_some_and(|p| p.enabled))
    }

    /// Asks the host to start or stop measuring, without waiting.
    pub fn set_sim_profiling(&mut self, enable: bool) {
        self.profile.requested = Some(enable);
        self.post_profile(json!({"enable": enable}));
    }

    /// Call each frame the profiler tab is drawn. Asks once when the tab
    /// appears, then a few times a second while profiling is on. Never waits.
    pub(crate) fn poll_sim_profile(&mut self, frame: u64) {
        let appeared = self
            .profile
            .shown_frame
            .is_none_or(|shown| shown + 1 < frame);
        self.profile.shown_frame = Some(frame);
        let due = self
            .profile
            .posted_at
            .is_none_or(|at| at.elapsed() >= POLL_EVERY);
        if self.profile.in_flight == 0 && (appeared || due && self.sim_profiling()) {
            self.post_profile(J::Null);
        }
    }

    fn post_profile(&mut self, params: J) {
        if self.down.is_some() {
            return;
        }
        self.profile.in_flight += 1;
        self.profile.posted_at = Some(Instant::now());
        self.post("sim.profile", params, Pend::Profile);
    }

    pub(super) fn profile_answer(&mut self, answer: Result<J, orr_remote::RpcError>) {
        self.profile.in_flight = self.profile.in_flight.saturating_sub(1);
        if self.profile.in_flight == 0 {
            self.profile.requested = None;
        }
        match answer {
            Ok(value) => {
                self.profile.latest = Some(SimProfile::from_json(&value));
                self.profile.error = None;
            }
            Err(error) => self.profile.error = Some(error.message),
        }
    }
}
