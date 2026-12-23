//! Choosing a number with the wheel of the mouse.

use std::ops::RangeInclusive;

use crate::input::InputContext;

/// A whole number that the player turns up and down with the wheel: a weapon slot, a zoom step. The input
/// function of the game keeps one, feeds it every frame and puts the number into the game's `Input`:
///
/// ```text
/// let mut weapon = WheelDial::new(0..=4).wrapping();
/// App::<MyGame>::new()
///     .input(move |input, _slot| {
///         weapon.turn(input);
///         MyInput { weapon: weapon.value() as u8, .. }
///     })
/// ```
///
/// The input holds the number and not the turn of the wheel. A tick that repeats an input, or a frame without
/// a tick, then neither counts a notch twice nor loses one.
///
/// While a screen of [`crate::Screens`] is shown, the game gets `Input::default()`. Where 0 is a choice, send
/// the number plus one, and let the simulation keep the last choice when it gets 0.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct WheelDial {
    low: i32,
    high: i32,
    value: i32,
    wraps: bool,
    /// The part of a notch that a fine wheel or a touchpad has turned so far.
    rest: f32,
}

impl WheelDial {
    /// Starts at the low end of `range` and stops at both ends. An empty range has only its start.
    pub fn new(range: RangeInclusive<i32>) -> Self {
        let (low, high) = (*range.start(), *range.end().max(range.start()));
        Self { low, high, value: low, wraps: false, rest: 0.0 }
    }

    /// The same dial, starting at `value`.
    pub fn at(mut self, value: i32) -> Self {
        self.set(value);
        self
    }

    /// The same dial, going on at the other end after the last number.
    pub fn wrapping(mut self) -> Self {
        self.wraps = true;
        self
    }

    /// Turns by the wheel in this frame ([`InputContext::mouse_wheel`]): one up for each notch away from the
    /// player. Call it once per frame: with several local players only for the slot that has the mouse.
    pub fn turn(&mut self, input: &InputContext) {
        self.rest += input.mouse_wheel();
        let steps = self.rest.trunc();
        self.rest -= steps;
        let to = i64::from(self.value) + i64::from(steps as i32);
        let (low, high) = (i64::from(self.low), i64::from(self.high));
        self.value = if self.wraps { low + (to - low).rem_euclid(high - low + 1) } else { to.clamp(low, high) } as i32;
    }

    pub fn value(&self) -> i32 {
        self.value
    }

    /// Goes to `value`, or to the nearest end: for a number key that chooses directly.
    pub fn set(&mut self, value: i32) {
        self.value = value.clamp(self.low, self.high);
        self.rest = 0.0;
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn turned(mut dial: WheelDial, by: &[f32]) -> i32 {
        for notches in by {
            let mut input = InputContext::default();
            input.add_wheel(*notches);
            dial.turn(&input);
        }
        dial.value()
    }

    #[test]
    fn a_dial_stops_at_its_ends_and_turns_back_at_once() {
        let dial = WheelDial::new(-1..=2);
        assert_eq!(turned(dial, &[]), -1);
        assert_eq!(turned(dial, &[1.0, 1.0]), 1);
        assert_eq!(turned(dial, &[50.0, -1.0]), 1, "nothing to unwind");
        assert_eq!(turned(dial.at(9), &[]), 2);
        assert_eq!(turned(dial, &[f32::MAX]), 2);
    }

    #[test]
    fn a_wrapping_dial_goes_round_both_ways() {
        let dial = WheelDial::new(1..=3).wrapping();
        assert_eq!(turned(dial, &[-1.0]), 3);
        assert_eq!(turned(dial, &[7.0]), 2);
        assert_eq!(turned(WheelDial::new(i32::MIN..=i32::MAX).wrapping(), &[-1.0]), i32::MAX);
        #[allow(clippy::reversed_empty_ranges)]
        let empty = WheelDial::new(5..=1).wrapping();
        assert_eq!(turned(empty, &[3.0]), 5);
    }

    #[test]
    fn parts_of_a_notch_add_up() {
        let dial = WheelDial::new(0..=9);
        assert_eq!(turned(dial, &[0.25; 3]), 0);
        assert_eq!(turned(dial, &[0.25; 9]), 2);
        assert_eq!(turned(dial.at(5), &[-0.5, -0.5, -0.5]), 4);
    }
}
