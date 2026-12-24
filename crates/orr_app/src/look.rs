//! Turning a view with the mouse or the right stick of a pad.

use crate::input::InputContext;

/// The direction that a player looks in, turned by the mouse and by a pad ([`MouseLook::turn_by_pad`]). The input function of the game keeps one,
/// feeds it every frame and puts the two whole numbers into the game's `Input`:
///
/// ```text
/// let mut look = MouseLook::new(0.1);
/// App::<MyGame>::new()
///     .capture_pointer(|| true)
///     .input(move |input, _slot| {
///         look.turn(input);
///         MyInput { yaw: look.yaw_units(), pitch: look.pitch_units(), .. }
///     })
/// ```
///
/// The input holds the direction and not the motion. A tick that repeats an input, or a frame without a
/// tick, then neither turns twice nor loses a turn.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct MouseLook {
    /// Degrees, `0.0..360.0`.
    yaw: f32,
    /// Degrees, up is positive.
    pitch: f32,
    sensitivity: f32,
}

impl MouseLook {
    /// The highest and lowest pitch in degrees: straight up or down has no "ahead".
    pub const MAX_PITCH: f32 = 89.0;

    /// Looks along yaw 0 and level. `sensitivity` is the turn in degrees for one step of the mouse
    /// (0.1 is a common start); a negative or bad value counts as 0.
    pub fn new(sensitivity: f32) -> Self {
        Self { yaw: 0.0, pitch: 0.0, sensitivity: sanitize(sensitivity).max(0.0) }
    }

    /// The same look with another start direction in degrees.
    pub fn facing(mut self, yaw: f32, pitch: f32) -> Self {
        self.set(sanitize(yaw), sanitize(pitch));
        self
    }

    /// Turns by the motion of the mouse in this frame ([`InputContext::mouse_motion`]). Call it once per
    /// frame: with several local players only for the slot that has the mouse.
    pub fn turn(&mut self, input: &InputContext) {
        let [right, down] = input.mouse_motion();
        self.set(self.yaw + right * self.sensitivity, self.pitch - down * self.sensitivity);
    }

    /// Turns by the right stick of pad `pad` ([`InputContext::pad_aim`]) for the time of this frame. The full
    /// stick turns `degrees_per_second` (180 is a common start); half of the way turns a quarter as fast, to
    /// aim finely. Call it once per frame, also next to [`MouseLook::turn`]: the player then uses either.
    /// The speed and the flip that a player chose for the stick ([`crate::MouseWords::with_stick`]) are in it.
    pub fn turn_by_pad(&mut self, input: &InputContext, pad: u8, degrees_per_second: f32) {
        let [right, up] = input.pad_aim(pad);
        let step = sanitize(degrees_per_second).max(0.0) * right.hypot(up) * input.frame_seconds();
        let [across, along] = input.pad_look();
        self.set(self.yaw + right * step * across, self.pitch + up * step * along);
    }

    /// Degrees from `0.0` up to `360.0`. It grows when the mouse moves right.
    pub fn yaw(&self) -> f32 {
        self.yaw
    }

    /// Degrees from `-MAX_PITCH` to `MAX_PITCH`. It grows when the mouse moves up (away from the player).
    pub fn pitch(&self) -> f32 {
        self.pitch
    }

    /// The yaw for the game's `Input`: 65536 steps are a whole turn.
    pub fn yaw_units(&self) -> u16 {
        // The last half step before a whole turn rounds to 65536, which is 0 again.
        (self.yaw * STEPS_PER_DEGREE).round() as u32 as u16
    }

    /// The pitch for the game's `Input`, in the steps of [`MouseLook::yaw_units`].
    pub fn pitch_units(&self) -> i16 {
        (self.pitch * STEPS_PER_DEGREE).round() as i16
    }

    fn set(&mut self, yaw: f32, pitch: f32) {
        let turned = yaw.rem_euclid(360.0);
        // A tiny negative yaw rounds up to 360.
        self.yaw = if turned < 360.0 { turned } else { 0.0 };
        self.pitch = pitch.clamp(-Self::MAX_PITCH, Self::MAX_PITCH);
    }
}

const STEPS_PER_DEGREE: f32 = 65536.0 / 360.0;

fn sanitize(value: f32) -> f32 {
    if value.is_finite() { value } else { 0.0 }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn moved(by: [f64; 2]) -> InputContext {
        let mut input = InputContext::default();
        input.add_motion(by);
        input
    }

    #[test]
    fn right_and_up_are_positive_and_a_whole_turn_starts_again() {
        let mut look = MouseLook::new(0.5);
        look.turn(&moved([180.0, -90.0]));
        assert_eq!((look.yaw(), look.pitch()), (90.0, 45.0));
        assert_eq!((look.yaw_units(), look.pitch_units()), (16384, 8192));
        look.turn(&moved([-360.0, 180.0]));
        assert_eq!((look.yaw(), look.pitch()), (270.0, -45.0));
        assert_eq!((look.yaw_units(), look.pitch_units()), (49152, -8192));
    }

    #[test]
    fn the_right_stick_turns_by_time_and_finely_near_the_middle() {
        use crate::gamepad::{PadAxis, PadEvent};
        let turned = |x: f32, y: f32, frames: u32, seconds: f32| {
            let mut input = InputContext::default();
            input.apply_pad(PadEvent::Axis { pad: 0, axis: PadAxis::RightX, value: x });
            input.apply_pad(PadEvent::Axis { pad: 0, axis: PadAxis::RightY, value: y });
            input.set_frame_seconds(seconds);
            let mut look = MouseLook::new(0.1);
            for _ in 0..frames {
                look.turn(&input);
                look.turn_by_pad(&input, 0, 180.0);
                look.turn_by_pad(&input, 1, 180.0);
            }
            [look.yaw(), look.pitch()].map(|degrees| (degrees * 100.0).round() / 100.0)
        };
        assert_eq!(turned(1.0, 0.0, 30, 1.0 / 60.0), [90.0, 0.0], "half a second to the right");
        assert_eq!(turned(1.0, 0.0, 60, 1.0 / 120.0), [90.0, 0.0], "the frame rate does not matter");
        assert_eq!(turned(0.0, 1.0, 15, 1.0 / 60.0), [0.0, 45.0], "up is up");
        assert_eq!(turned(0.6, 0.0, 30, 1.0 / 60.0), [22.5, 0.0], "half of the way: a quarter of the speed");
        assert_eq!(turned(0.1, 0.1, 30, 1.0 / 60.0), [0.0, 0.0], "a loose stick");
        assert_eq!(turned(1.0, 0.0, 1, 5.0), [18.0, 0.0], "a hitch does not spin the view");
        assert_eq!(turned(1.0, 0.0, 1, f32::NAN), [0.0, 0.0]);
    }

    #[test]
    fn the_pitch_stops_at_the_top_and_turns_back_at_once() {
        let mut look = MouseLook::new(1.0);
        look.turn(&moved([0.0, -5000.0]));
        assert_eq!(look.pitch(), MouseLook::MAX_PITCH);
        look.turn(&moved([0.0, 9.0]));
        assert_eq!(look.pitch(), 80.0, "nothing to unwind");
    }

    #[test]
    fn the_steps_never_leave_the_range_and_bad_numbers_do_nothing() {
        assert_eq!(MouseLook::new(1.0).facing(359.9999, 0.0).yaw_units(), 0, "the last half step is the first");
        let tiny = MouseLook::new(1.0).facing(-1e-9, 0.0);
        assert_eq!((tiny.yaw(), tiny.yaw_units()), (0.0, 0));
        let mut look = MouseLook::new(f32::NAN).facing(f32::INFINITY, 10.0);
        look.turn(&moved([100.0, 100.0]));
        assert_eq!((look.yaw(), look.pitch()), (0.0, 10.0));
        let mut look = MouseLook::new(1.0);
        look.turn(&moved([f64::NAN, f64::INFINITY]));
        assert_eq!((look.yaw(), look.pitch()), (0.0, 0.0));
    }
}
