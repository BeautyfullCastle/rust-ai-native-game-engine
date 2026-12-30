//! At most so many pictures in a second (see [`crate::ViewContext::set_fps_limit`]), so that a graphics card that
//! does not wait for the display does not work all the time. The simulation has its own clock and keeps its speed.

use std::time::{Duration, Instant};

/// Below this the picture is hard to play with.
const MIN: u32 = 30;
/// Above this a limit makes no difference.
const MAX: u32 = 1000;
/// What the graphics screen offers, before "no limit".
const STEPS: [u32; 7] = [30, 60, 90, 120, 144, 165, 240];

/// The most pictures in a second. The default is no limit.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub(crate) struct FrameLimit(Option<u32>);

impl FrameLimit {
    pub(crate) const NONE: Self = Self(None);

    /// The nearest limit that makes sense.
    pub(crate) fn new(fps: Option<u32>) -> Self {
        Self(fps.map(|fps| fps.clamp(MIN, MAX)))
    }

    pub(crate) fn fps(self) -> Option<u32> {
        self.0
    }

    /// The value of `--fps-limit`: `0` is no limit.
    pub(crate) fn from_option(text: &str) -> Result<Self, String> {
        match text.parse() {
            Ok(0) => Ok(Self::NONE),
            Ok(fps) if (MIN..=MAX).contains(&fps) => Ok(Self(Some(fps))),
            _ => Err(format!("--fps-limit needs a number from {MIN} to {MAX}, or 0 for no limit, got '{text}'")),
        }
    }

    /// The next lower limit of the graphics screen. The lowest stays.
    pub(crate) fn lower(self) -> Self {
        let fps = self.0.unwrap_or(u32::MAX);
        Self(Some(STEPS.into_iter().rev().find(|step| *step < fps).unwrap_or(MIN)))
    }

    /// The next higher one, and after the highest no limit.
    pub(crate) fn higher(self) -> Self {
        Self(self.0.and_then(|fps| STEPS.into_iter().find(|step| *step > fps)))
    }

    /// The next lower one, and after the lowest no limit.
    pub(crate) fn next(self) -> Self {
        if self.0 == Some(MIN) { Self::NONE } else { self.lower() }
    }
}

/// Says when the next picture is due.
#[derive(Debug, Default)]
pub(crate) struct FrameClock {
    due: Option<Instant>,
}

impl FrameClock {
    /// Is it time for a picture `now`? If it is, the clock goes on to the next one.
    pub(crate) fn tick(&mut self, now: Instant, limit: FrameLimit) -> bool {
        let Some(fps) = limit.0 else {
            self.due = None;
            return true;
        };
        let period = Duration::from_secs(1) / fps;
        // A lower limit before can have left a time that is too far away for this one.
        let due = self.due.map_or(now, |due| due.min(now + period));
        let is_due = now >= due;
        // From the time that was due, not from now: a system that wakes a little late every time does not lower the
        // rate. After a long wait the lost pictures are not made up for.
        self.due = Some(match is_due {
            true if due + period > now => due + period,
            true => now + period,
            false => due,
        });
        is_due
    }

    /// When to look again; `None`: at once.
    pub(crate) fn due(&self) -> Option<Instant> {
        self.due
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn limit(fps: u32) -> FrameLimit {
        FrameLimit::new(Some(fps))
    }

    #[test]
    fn the_steps_go_up_to_no_limit_and_a_limit_of_the_game_lies_between_them() {
        let mut at = FrameLimit::NONE;
        for step in STEPS.into_iter().rev() {
            assert_eq!(at.next(), limit(step));
            at = at.lower();
            assert_eq!(at.fps(), Some(step));
        }
        assert_eq!((at.lower(), at.next()), (at, FrameLimit::NONE));
        assert_eq!((limit(100).lower(), limit(100).higher()), (limit(90), limit(120)));
        assert_eq!((limit(240).higher(), FrameLimit::NONE.higher()), (FrameLimit::NONE, FrameLimit::NONE));
        assert_eq!((limit(1).fps(), limit(u32::MAX).fps()), (Some(MIN), Some(MAX)));
    }

    #[test]
    fn the_option_is_a_number_that_makes_sense() {
        assert_eq!(FrameLimit::from_option("0"), Ok(FrameLimit::NONE));
        assert_eq!(FrameLimit::from_option("75"), Ok(limit(75)));
        for bad in ["", "29", "1001", "-60", "off", "60.0"] {
            assert!(FrameLimit::from_option(bad).unwrap_err().contains("30 to 1000"), "{bad:?}");
        }
    }

    /// Pictures in `secs` seconds when the system looks at the clock again `late` after each time that was due.
    fn pictures(clock: &mut FrameClock, start: Instant, secs: u64, late: Duration, limit: FrameLimit) -> u32 {
        let (mut now, mut count) = (start, 0);
        while now < start + Duration::from_secs(secs) {
            count += u32::from(clock.tick(now, limit));
            assert!(!clock.tick(now, limit), "one picture for one time");
            now = clock.due().unwrap() + late;
        }
        count
    }

    #[test]
    fn the_rate_is_the_limit_even_if_the_system_wakes_late() {
        let start = Instant::now();
        for late in [0, 1, 5] {
            let count = pictures(&mut FrameClock::default(), start, 10, Duration::from_millis(late), limit(60));
            assert!((599..=601).contains(&count), "{count} with {late} ms");
        }
        let slow = pictures(&mut FrameClock::default(), start, 10, Duration::from_millis(20), limit(60));
        assert!(slow < 600, "a machine that is too slow does not hurry afterwards: {slow}");
    }

    #[test]
    fn no_limit_never_waits_and_a_change_counts_at_once() {
        let (mut clock, now) = (FrameClock::default(), Instant::now());
        for _ in 0..3 {
            assert!(clock.tick(now, FrameLimit::NONE) && clock.due().is_none());
        }
        assert!(clock.tick(now, limit(30)));
        let soon = now + Duration::from_millis(1);
        assert!(!clock.tick(soon, limit(240)));
        assert!(clock.due().unwrap() <= soon + Duration::from_millis(5), "not the time of the lower limit");
        assert!(clock.tick(soon, FrameLimit::NONE));
    }
}
