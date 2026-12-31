//! How a run advances: in real time, or to a chosen tick and then held
//! (for `--ticks` and screenshots).

use crate::cli::Args;

/// Most ticks run in one frame while catching up to `--ticks`, so the window stays responsive.
const MAX_STEPS_PER_FRAME: u64 = 240;
/// Longest frame time the view is told about, in seconds (a stall must not make entities jump).
const MAX_VIEW_DT: f32 = 0.1;

/// What the bridge does this frame.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Advance {
    /// Ticks follow the clock.
    Realtime,
    /// Run this many ticks now, whatever the clock says.
    Steps(u32),
    /// The target tick is reached: no more ticks.
    Frozen,
    /// The game asked for a stop (see [`crate::App::pause_when`]): no ticks, and the picture stands still.
    Paused,
}

/// Could the simulation see what is pressed in this frame? `before` and `after` are its ticks around the frame.
/// A run that is held at its target tick or paused, or that has no game yet, sees nothing: `true`, so that a
/// short press ends there too and the menus get the next one.
pub(crate) fn presses_seen(advance: Advance, before: u64, after: Option<u64>) -> bool {
    matches!(advance, Advance::Frozen | Advance::Paused) || after.is_none_or(|tick| tick > before)
}

/// What to do after a frame is drawn.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Outcome {
    Continue,
    /// Save the picture and quit.
    Capture,
}

pub(crate) struct Pacer {
    target: Option<u64>,
    shot_frames: Option<u32>,
    settled_frames: u32,
    /// A relay client: the server's clock sets the ticks, so a target tick can only be waited for.
    follow_clock: bool,
}

impl Pacer {
    pub fn new(args: &Args) -> Self {
        Self { target: args.ticks, shot_frames: args.screenshot.as_ref().map(|_| args.frames), settled_frames: 0, follow_clock: false }
    }

    /// For a run on a relay server: ticks always follow the clock. `--ticks` and
    /// `--screenshot` then wait until the sim reaches the tick, instead of running it there.
    pub fn following_clock(mut self) -> Self {
        self.follow_clock = true;
        self
    }

    /// Does the run stand at its target tick, or has it none?
    pub fn arrived(&self, head_tick: u64) -> bool {
        self.target.is_none_or(|target| head_tick >= target)
    }

    pub fn has_target(&self) -> bool {
        self.target.is_some()
    }

    /// The run goes on from here with the clock.
    pub fn drop_target(&mut self) {
        self.target = None;
    }

    /// `paused`: the game wants no ticks now. Only a run that follows the clock of this machine can stop: a server
    /// goes on, and a run to a target tick must reach it.
    pub fn advance(&self, head_tick: u64, paused: bool) -> Advance {
        match self.target {
            None if paused && !self.follow_clock => Advance::Paused,
            None => Advance::Realtime,
            Some(_) if self.follow_clock => Advance::Realtime,
            Some(target) if head_tick < target => Advance::Steps((target - head_tick).min(MAX_STEPS_PER_FRAME) as u32),
            Some(_) => Advance::Frozen,
        }
    }

    /// The time the view moves forward this frame: [`Pacer::frame_dt`], or none while paused.
    pub fn view_dt(&self, advance: Advance, real_secs: f32, tick_rate: u32) -> f32 {
        match advance {
            Advance::Paused => 0.0,
            _ => self.frame_dt(real_secs, tick_rate),
        }
    }

    /// How long this frame is for what the player reads, which goes on in a pause. With a target tick it is
    /// exactly one tick per frame, so a picture does not depend on the speed of the machine.
    pub fn frame_dt(&self, real_secs: f32, tick_rate: u32) -> f32 {
        match self.target {
            Some(_) if !self.follow_clock => 1.0 / tick_rate.max(1) as f32,
            _ => real_secs.clamp(0.0, MAX_VIEW_DT),
        }
    }

    /// Call after each drawn frame with the tick the sim is at.
    pub fn frame_done(&mut self, head_tick: u64) -> Outcome {
        let settled = self.arrived(head_tick);
        if settled {
            self.settled_frames += 1;
        }
        match self.shot_frames {
            Some(n) if settled && self.settled_frames >= n => Outcome::Capture,
            _ => Outcome::Continue,
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn pacer(line: &str) -> Pacer {
        Pacer::new(&Args::parse(line.split_whitespace().map(String::from)).unwrap())
    }

    #[test]
    fn without_a_target_ticks_follow_the_clock() {
        let mut p = pacer("");
        assert_eq!(p.advance(0, false), Advance::Realtime);
        assert_eq!(p.advance(10_000, false), Advance::Realtime);
        for _ in 0..100 {
            assert_eq!(p.frame_done(5), Outcome::Continue);
        }
    }

    #[test]
    fn a_target_is_reached_in_capped_steps_then_held() {
        let p = pacer("--ticks 500");
        assert_eq!(p.advance(0, false), Advance::Steps(240));
        assert_eq!(p.advance(240, false), Advance::Steps(240));
        assert_eq!(p.advance(480, false), Advance::Steps(20));
        assert_eq!(p.advance(500, false), Advance::Frozen);
    }

    #[test]
    fn on_a_server_a_target_tick_is_waited_for_not_run() {
        let mut p = pacer("--ticks 100 --screenshot a.png --frames 1").following_clock();
        assert_eq!(p.advance(0, false), Advance::Realtime);
        assert_eq!(p.advance(100, false), Advance::Realtime);
        assert_eq!(p.view_dt(Advance::Realtime, 0.02, 60), 0.02);
        assert_eq!(p.frame_done(99), Outcome::Continue);
        assert_eq!(p.frame_done(100), Outcome::Capture);
    }

    #[test]
    fn a_pause_stops_the_clock_of_this_machine_only() {
        let p = pacer("");
        assert_eq!(p.advance(7, true), Advance::Paused);
        assert_eq!(p.view_dt(Advance::Paused, 0.016, 60), 0.0, "the picture stands still");
        assert_eq!(p.frame_dt(0.016, 60), 0.016, "but a notice still runs out");
        assert_eq!(pacer("").following_clock().advance(7, true), Advance::Realtime, "a server goes on");
        assert_eq!(pacer("--ticks 10").advance(7, true), Advance::Steps(3), "a target tick is still reached");
    }

    #[test]
    fn a_press_waits_for_a_tick_unless_none_will_come() {
        assert!(!presses_seen(Advance::Realtime, 7, Some(7)), "a frame between two ticks");
        assert!(presses_seen(Advance::Realtime, 7, Some(8)));
        assert!(presses_seen(Advance::Frozen, 7, Some(7)), "held at the target tick");
        assert!(presses_seen(Advance::Paused, 7, Some(7)), "paused: the key that paused must be free to resume");
        assert!(presses_seen(Advance::Realtime, 0, None), "the network game did not start");
    }

    #[test]
    fn a_picture_waits_for_the_requested_number_of_settled_frames() {
        let mut p = pacer("--screenshot a.png --frames 3");
        assert_eq!(p.frame_done(1), Outcome::Continue);
        assert_eq!(p.frame_done(2), Outcome::Continue);
        assert_eq!(p.frame_done(3), Outcome::Capture);
    }

    #[test]
    fn frames_before_the_target_tick_do_not_count() {
        let mut p = pacer("--screenshot a.png --frames 2 --ticks 100");
        assert_eq!(p.frame_done(60), Outcome::Continue);
        assert_eq!(p.frame_done(99), Outcome::Continue);
        assert_eq!(p.frame_done(100), Outcome::Continue);
        assert_eq!(p.frame_done(100), Outcome::Capture);
    }

    #[test]
    fn zero_frames_capture_at_once() {
        let mut p = pacer("--screenshot a.png --frames 0");
        assert_eq!(p.frame_done(0), Outcome::Capture);
    }

    #[test]
    fn view_time_is_the_frame_time_capped_or_one_tick_with_a_target() {
        assert_eq!(pacer("").view_dt(Advance::Realtime, 0.016, 60), 0.016);
        assert_eq!(pacer("").view_dt(Advance::Realtime, 2.0, 60), MAX_VIEW_DT);
        assert_eq!(pacer("--ticks 10").view_dt(Advance::Realtime, 0.5, 50), 0.02);
    }
}
