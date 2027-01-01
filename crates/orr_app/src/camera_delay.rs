//! A camera that comes after what it follows, a little late (`camera_delay` of the 2D and the 3D view).

/// Where the delayed camera is, between two pictures. `N` is the number of axes of the world.
#[derive(Debug)]
pub(crate) struct CameraDelay<const N: usize> {
    /// How far the next picture is after the last one. 0 while the game stands still.
    pub seconds: f32,
    /// Where the view wanted the camera in the last picture, and where it was. `None`: the next picture starts at its goal.
    last: Option<([f32; N], [f32; N])>,
}

impl<const N: usize> Default for CameraDelay<N> {
    fn default() -> Self {
        Self { seconds: 0.0, last: None }
    }
}

impl<const N: usize> CameraDelay<N> {
    /// A jump of the timeline: the next picture starts at its goal.
    pub fn reset(&mut self) {
        self.last = None;
    }

    /// Where the camera is now that the view wants it at `goal`. Behind a goal of constant speed it ends up where the
    /// goal was `delay` seconds ago.
    ///
    /// The goal is taken to move in a straight line from picture to picture, and the way of the camera behind it is
    /// solved exactly. So the way does not depend on the length of the frames, and uneven frames do not shake it.
    pub fn follow(&mut self, goal: [f32; N], delay: f32) -> [f32; N] {
        let mut shown = goal;
        if let Some((old_goal, old_shown)) = self.last.filter(|_| delay > 0.0) {
            // The part of the distance that is made up in this picture, and the part of the goal's own way that the
            // camera falls behind.
            let (made_up, behind) = if self.seconds > 0.0 {
                let made_up = -(-self.seconds / delay).exp_m1();
                (made_up, made_up * delay / self.seconds)
            } else {
                (0.0, 1.0)
            };
            for axis in 0..N {
                let late = (old_goal[axis] - old_shown[axis]) * (1.0 - made_up) + (goal[axis] - old_goal[axis]) * behind;
                shown[axis] = goal[axis] - late;
            }
            if shown.iter().any(|at| !at.is_finite()) {
                shown = goal; // a goal that was not a number for a moment must not stay in the camera
            }
        }
        self.last = Some((goal, shown));
        shown
    }

    /// The camera was moved after [`CameraDelay::follow`]: it goes on from `shown`.
    pub fn moved_to(&mut self, shown: [f32; N]) {
        if let Some((_, last)) = &mut self.last {
            *last = shown;
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    /// Where the camera is after `seconds` in frames of the given lengths (in turn), behind a goal at `goal(time)`.
    fn run(frames: &[f32], seconds: f32, goal: impl Fn(f32) -> f32) -> f32 {
        let mut delay = CameraDelay::<1>::default();
        let (mut time, mut shown) = (0.0, delay.follow([goal(0.0)], 0.2)[0]);
        for length in frames.iter().cycle() {
            delay.seconds = length.min(seconds - time);
            time += delay.seconds;
            shown = delay.follow([goal(time)], 0.2)[0];
            if time >= seconds {
                break;
            }
        }
        shown
    }

    #[test]
    fn behind_a_moving_goal_the_camera_is_where_the_goal_was_a_delay_ago() {
        let shown = run(&[1.0 / 60.0], 3.0, |time| time * 6.0);
        assert!((shown - (3.0 - 0.2) * 6.0).abs() < 1e-3, "{shown}");
    }

    #[test]
    fn the_way_of_the_camera_does_not_depend_on_the_length_of_the_frames() {
        for seconds in [0.1, 0.25, 0.7] {
            let fine = run(&[1.0 / 240.0], seconds, |time| 1.0 + time * 6.0);
            for frames in [&[1.0 / 30.0][..], &[1.0 / 144.0], &[0.004, 0.03, 0.011]] {
                let shown = run(frames, seconds, |time| 1.0 + time * 6.0);
                assert!((shown - fine).abs() < 1e-3, "{shown} and {fine} after {seconds} with {frames:?}");
            }
        }
    }

    #[test]
    fn the_camera_comes_to_a_goal_that_jumped_without_passing_it() {
        let mut delay = CameraDelay::<2> { seconds: 1.0 / 60.0, last: None };
        assert_eq!(delay.follow([1.0, 1.0], 0.1), [1.0, 1.0], "the first picture is at its goal");
        let mut before = 1.0;
        for _ in 0..120 {
            let [x, y] = delay.follow([9.0, 1.0], 0.1);
            assert!(x >= before && x <= 9.0 && y == 1.0, "{x} after {before}");
            before = x;
        }
        assert!((before - 9.0).abs() < 1e-3, "{before}");
    }

    #[test]
    fn a_pause_holds_the_camera_and_a_reset_brings_it_to_its_goal() {
        let mut delay = CameraDelay::<1> { seconds: 0.05, last: None };
        delay.follow([0.0], 0.2);
        let [late] = delay.follow([1.0], 0.2);
        assert!(late > 0.0 && late < 1.0, "{late}");
        delay.seconds = 0.0;
        for _ in 0..10 {
            assert!((delay.follow([1.0], 0.2)[0] - late).abs() < 1e-6);
        }
        delay.reset();
        assert_eq!(delay.follow([1.0], 0.2), [1.0]);
    }

    #[test]
    fn no_delay_and_broken_numbers_show_the_goal() {
        for broken in [0.0, -1.0, f32::NAN, f32::INFINITY] {
            let mut delay = CameraDelay::<1> { seconds: 0.05, last: None };
            delay.follow([0.0], broken);
            assert_eq!(delay.follow([1.0], broken), [1.0], "{broken}");
        }
        let mut delay = CameraDelay::<1> { seconds: 0.05, last: None };
        delay.follow([f32::NAN], 0.2);
        assert_eq!(delay.follow([1.0], 0.2), [1.0]);
        // Just below the smallest frames, and far longer than the delay.
        for (seconds, delayed) in [(1e-9, 0.2), (0.25, 1e-6)] {
            let mut delay = CameraDelay::<1> { seconds, last: None };
            delay.follow([0.0], delayed);
            let [shown] = delay.follow([1.0], delayed);
            assert!((0.0..=1.0).contains(&shown), "{shown}");
        }
    }
}
