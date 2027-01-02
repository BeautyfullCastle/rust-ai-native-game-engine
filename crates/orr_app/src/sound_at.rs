//! Sounds that come from a place in the world, and the ears that follow the camera.

use orr_audio::Listener;
use orr_render::{Camera, Camera3D, Projection};

/// A sound at a place in the world: it is heard from its side and gets quieter with the distance.
/// For [`crate::App::on_event_sound_at`] and [`crate::Audio::play_placed`].
///
/// The ears are where the camera is. Without [`SoundAt::reach`] the sound reaches as far as the camera sees: about
/// full what the picture shows, and silent a few pictures away.
#[derive(Clone, Debug, PartialEq)]
pub struct SoundAt {
    /// Where the sound comes from.
    pub at: [f32; 3],
    /// The name of the sound ([`crate::App::sound_file`]).
    pub name: String,
    /// Up to which distance from the ears it has its full volume, and from which on it is silent.
    pub reach: Option<[f32; 2]>,
}

impl SoundAt {
    /// The sound `name` at a place of a 3D game.
    pub fn new(at: [f32; 3], name: impl Into<String>) -> Self {
        Self { at, name: name.into(), reach: None }
    }

    /// The sound `name` at a place of a 2D game.
    pub fn flat(at: [f32; 2], name: impl Into<String>) -> Self {
        Self::new([at[0], at[1], 0.0], name)
    }

    /// Full volume up to `near` units from the ears, silent from `far` units on. In a 2D game the ears are over the
    /// middle of the picture, as high as half of its height.
    pub fn reach(mut self, near: f32, far: f32) -> Self {
        self.reach = Some([near, far]);
        self
    }
}

/// Where the player hears the world from.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Ears {
    pub(crate) listener: Listener,
    /// How far away the things are that the camera shows.
    scale: f32,
}

/// The camera of a first-person game looks at a point right before the eye, which says nothing about its world.
const SMALLEST_SCALE_3D: f32 = 5.0;

impl Default for Ears {
    /// Before the first picture.
    fn default() -> Self {
        Self { listener: Listener::default(), scale: SMALLEST_SCALE_3D }
    }
}

impl Ears {
    /// Over the picture and not in it: else a sound a little to the right of the middle would be in the right speaker only.
    pub(crate) fn of_2d(camera: &Camera) -> Self {
        let [x, y] = camera.center;
        Self { listener: Listener { position: [x, y, camera.half_extent], ..Listener::default() }, scale: camera.half_extent }
    }

    pub(crate) fn of_3d(camera: &Camera3D) -> Self {
        let way: [f32; 3] = std::array::from_fn(|axis| camera.target[axis] - camera.eye[axis]);
        let distance = way.iter().map(|v| v * v).sum::<f32>().sqrt();
        let [(fx, fy, fz), (ux, uy, uz)] = [way, camera.up].map(|[x, y, z]| (x, y, z));
        let right = [fy * uz - fz * uy, fz * ux - fx * uz, fx * uy - fy * ux];
        let shown = match camera.projection {
            Projection::Perspective { .. } => 0.0,
            Projection::Orthographic { half_height, .. } => half_height,
        };
        Self { listener: Listener { position: camera.eye, right, ..Listener::default() }, scale: distance.max(shown).max(SMALLEST_SCALE_3D) }
    }

    /// The reach of a sound that names none.
    pub(crate) fn reach(&self) -> [f32; 2] {
        [2.0 * self.scale, 6.0 * self.scale]
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use orr_audio::Emitter;

    /// How loud (0..=1) and on which side (-1 left, 1 right) `ears` hear a sound at `position`.
    fn heard(ears: Ears, position: [f32; 3]) -> (f32, f32) {
        let [near, far] = ears.reach();
        let (decibels, side) = Emitter { position, near, far, velocity: [0.0; 3] }.heard_by(&ears.listener);
        (if decibels <= -60.0 { 0.0 } else { 10f32.powf(decibels / 20.0) }, side)
    }

    #[test]
    fn a_2d_picture_is_heard_whole_and_from_its_sides_at_every_zoom() {
        for zoom in [0.5, 5.0, 300.0] {
            let ears = Ears::of_2d(&Camera::new([40.0, -7.0], zoom));
            let at = |x: f32, y: f32| heard(ears, [40.0 + x * zoom, -7.0 + y * zoom, 0.0]);
            assert_eq!(at(0.0, 0.0), (1.0, 0.0));
            let (loud, side) = at(1.7, 0.0); // the right edge of a wide window
            assert!(loud > 0.99 && (0.8..0.95).contains(&side), "{loud} {side}");
            assert!((at(-1.7, 0.0).1 + side).abs() < 1e-3);
            let little = at(0.1, 0.0).1;
            assert!((0.05..0.15).contains(&little), "a little to the right is not the right speaker only: {little}");
            let (loud, side) = at(0.0, 1.0);
            assert!(loud > 0.99 && side.abs() < 1e-3);
            assert!((0.3..0.7).contains(&at(4.0, 0.0).0), "out of the picture it is quieter");
            assert_eq!(at(6.0, 0.0).0, 0.0);
        }
    }

    #[test]
    fn a_3d_camera_hears_what_is_on_its_right_from_the_right_wherever_it_looks() {
        for target in [[1.0, 0.0, 2.0], [20.0, 3.0, 8.0], [6.0, 3.0, 30.0]] {
            for camera in [Camera3D::perspective([6.0, 3.0, 8.0], target, 50.0), Camera3D::orthographic([6.0, 3.0, 8.0], target, 30.0)] {
                let ears = Ears::of_3d(&camera);
                assert_eq!(heard(ears, target).0, 1.0);
                let size = (800, 600);
                for offset in [[2.0, 0.0, 0.0], [-2.0, 0.0, 0.0], [0.0, 0.0, 2.0], [0.0, 0.0, -2.0]] {
                    let place = std::array::from_fn(|axis| target[axis] + offset[axis]);
                    let shown = camera.world_to_screen(place, size).unwrap()[0] - 400.0;
                    let side = heard(ears, place).1;
                    assert!(shown.abs() < 1.0 || shown * side > 0.0, "{shown} pixels from the middle, heard from {side}");
                }
            }
        }
    }

    #[test]
    fn odd_cameras_do_not_break_the_ears() {
        let down = Camera3D::perspective([0.0, 9.0, 0.0], [0.0; 3], 50.0); // `up` is the way that it looks
        let ears = Ears::of_3d(&down);
        assert_eq!(heard(ears, [3.0, 0.0, 0.0]), (1.0, 0.0));
        let first_person = Ears::of_3d(&Camera3D::perspective([0.0; 3], [0.0, 0.0, -0.01], 50.0));
        assert_eq!(first_person.reach(), [10.0, 30.0]);
    }
}
