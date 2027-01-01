//! The picture that shakes for a moment: the answer of the camera to a hit, a blast, a hard landing.
//!
//! Like the other effects, a shake is only in the picture. Its way follows from its number and its age, so it is the
//! same at every frame rate and in every `--screenshot`.

use orr_render::{Camera, Camera3D};

use crate::effects::{unit, MAX_SECONDS};

/// How many times in a second the picture swings to the other side.
const SWINGS: f32 = 25.0;

/// The camera shakes and calms down. For [`crate::App::on_event_shake`] and [`crate::ViewContext::shake`].
///
/// ```
/// use orr_app::Shake;
///
/// let hit = Shake::new(0.2);
/// let blast = Shake::new(0.6).seconds(0.8);
/// # let _ = (hit, blast);
/// ```
///
/// Texts and panels of the window stand still. So does the place that the mouse points at in the world: a shake never
/// moves the aim of the player.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Shake {
    strength: f32,
    pub(crate) seconds: f32,
}

impl Shake {
    /// `strength` is how far the picture moves at most, in units of the world. In 3D that is at the distance of the
    /// point that the camera looks at (`target`): the camera turns and its eye stays where it is, so it never goes
    /// through a wall.
    pub fn new(strength: f32) -> Self {
        Self { strength, seconds: 0.3 }
    }

    /// How long it lasts, at most 10. 0.3 seconds without this call. It gets weaker all the time.
    pub fn seconds(mut self, seconds: f32) -> Self {
        self.seconds = seconds.min(MAX_SECONDS);
        self
    }

    pub(crate) fn shows(&self) -> bool {
        self.strength.is_finite() && self.strength > 0.0 && self.seconds.is_finite() && self.seconds > 0.0
    }

    /// How far the picture can be from its place at this age.
    fn reach(&self, age: f32) -> f32 {
        let left = (1.0 - age / self.seconds).max(0.0);
        self.strength * left * left
    }

    /// Where the picture is, to the right and up. It starts at its place and swings smoothly from side to side.
    fn offset(&self, seed: u32, age: f32) -> [f32; 2] {
        let turn = |number: u32| -> [f32; 2] {
            if number == 0 {
                return [0.0; 2];
            }
            // The other side of the last turn, give or take a twelfth of a circle.
            let angle = unit(seed, 0) + number as f32 * 0.5 + (unit(seed, number) - 0.5) / 6.0;
            let (sin, cos) = (angle * std::f32::consts::TAU).sin_cos();
            [cos, sin]
        };
        let way = age * SWINGS;
        let (from, to) = (turn(way as u32), turn(way as u32 + 1));
        let part = way.fract();
        let part = part * part * (3.0 - 2.0 * part);
        let reach = self.reach(age);
        std::array::from_fn(|axis| (from[axis] + (to[axis] - from[axis]) * part) * reach)
    }
}

/// The offset of several shakes at once (each with its seed and its age). Together they go no farther than the strongest
/// of them: ten hits in one tick are no earthquake.
pub(crate) fn sum<'a>(shakes: impl Iterator<Item = (&'a Shake, u32, f32)>) -> [f32; 2] {
    let (mut offset, mut reach) = ([0.0; 2], 0.0_f32);
    for (shake, seed, age) in shakes {
        let [x, y] = shake.offset(seed, age);
        offset = [offset[0] + x, offset[1] + y];
        reach = reach.max(shake.reach(age));
    }
    let length = offset[0].hypot(offset[1]);
    if length > reach {
        offset = offset.map(|way| way * reach / length);
    }
    offset
}

pub(crate) fn shaken(camera: Camera, [x, y]: [f32; 2]) -> Camera {
    Camera { center: [camera.center[0] + x, camera.center[1] + y], ..camera }
}

pub(crate) fn shaken3(camera: Camera3D, [x, y]: [f32; 2]) -> Camera3D {
    let (right, up) = (camera.right(), camera.camera_up());
    Camera3D { target: std::array::from_fn(|axis| camera.target[axis] + right[axis] * x + up[axis] * y), ..camera }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn length([x, y]: [f32; 2]) -> f32 {
        x.hypot(y)
    }

    #[test]
    fn a_shake_starts_and_ends_at_rest_goes_both_ways_and_gets_weaker() {
        for seed in 0..50 {
            let shake = Shake::new(2.0).seconds(1.0);
            let at = |step: u32| shake.offset(seed, step as f32 / 1000.0);
            assert_eq!(at(0), [0.0; 2]);
            assert_eq!(length(at(1000)), 0.0);
            let steps: Vec<[f32; 2]> = (0..=1000).map(at).collect();
            let far = |part: &[[f32; 2]]| part.iter().copied().map(length).fold(0.0, f32::max);
            assert!(far(&steps) <= 2.0 && far(&steps[..200]) > 1.5, "{}", far(&steps[..200]));
            assert!(far(&steps[500..]) <= 0.5 && far(&steps[500..]) > 0.25);
            let start = steps[40]; // the first turn
            assert!(steps.iter().any(|way| way[0] * start[0] + way[1] * start[1] < -1.0), "it swings back over its place");
            assert!(steps.windows(2).all(|two| length([two[1][0] - two[0][0], two[1][1] - two[0][1]]) < 0.16), "no jump");
        }
    }

    #[test]
    fn many_shakes_together_go_no_farther_than_the_strongest() {
        let (weak, strong) = (Shake::new(0.1), Shake::new(0.5));
        for step in 0..30 {
            let age = step as f32 / 100.0;
            let all = sum((0..40).map(|seed| (if seed == 7 { &strong } else { &weak }, seed, age)));
            assert!(length(all) <= strong.reach(age) + 1e-6);
        }
        assert_eq!(sum([(&strong, 3, 0.1)].into_iter()), strong.offset(3, 0.1), "one alone is as it is");
        assert_eq!(sum(std::iter::empty()), [0.0; 2]);
    }

    #[test]
    fn the_picture_moves_by_the_offset_in_2d_and_in_3d() {
        let size = (800, 600);
        let flat = Camera::new([3.0, 4.0], 5.0);
        let moved = shaken(flat, [0.5, -0.25]);
        assert_eq!((moved.center, moved.half_extent), ([3.5, 3.75], 5.0));

        for camera in [
            Camera3D::perspective([6.0, 3.0, 8.0], [1.0, 0.0, 2.0], 50.0),
            Camera3D { up: [0.0, 0.0, -1.0], ..Camera3D::perspective([1.0, 9.0, 2.0], [1.0, 0.0, 2.0], 50.0) }, // straight down
            Camera3D::orthographic([6.0, 3.0, 8.0], [1.0, 0.0, 2.0], 5.0),
        ] {
            let moved = shaken3(camera, [0.3, 0.1]);
            assert_eq!((moved.eye, moved.up, moved.projection), (camera.eye, camera.up, camera.projection));
            let [x, y] = camera.world_to_screen(moved.target, size).unwrap();
            assert!(x > 401.0 && y < 299.0, "the new middle of the picture is to the right of the old one and over it: {x} {y}");
            let way: f32 = (0..3).map(|axis| (moved.target[axis] - camera.target[axis]).powi(2)).sum();
            assert!((way - 0.1).abs() < 1e-4, "{way}");
        }
    }
}
