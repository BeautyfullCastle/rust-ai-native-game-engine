//! Game controllers, as plain events and state without a device library.
//!
//! The window turns what `gilrs` reports into [`PadEvent`] values (`poll` below, with the
//! `gamepad` feature) and feeds them to the [`crate::InputContext`]. Everything after that
//! (button state, dead zone, sticks, which pad plays which slot) works on these values only, so
//! it runs without a window or a device.

use crate::presses::Presses;

/// The most pads the window reads. A pad is named by its index: the order of connection.
pub const MAX_PADS: usize = 4;

/// An analog value below this (of 1.0) counts as zero: a loose stick that rests off center.
pub const DEADZONE: f32 = 0.2;

/// How far a stick must go before it counts as a step (-1 or 1) of a digital [`crate::Stick`].
pub const PRESS: f32 = 0.5;

/// A pad button, by its place on the pad and not by a vendor symbol (`South` is A on an Xbox
/// pad and Cross on a PlayStation pad).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PadButton {
    South,
    East,
    West,
    North,
    Start,
    Select,
    LeftBumper,
    RightBumper,
    DPadUp,
    DPadDown,
    DPadLeft,
    DPadRight,
    /// The left trigger, pulled most of the way. [`PadAxis::LeftTrigger`] says how far.
    LeftTrigger,
    /// The right trigger, pulled most of the way. [`PadAxis::RightTrigger`] says how far.
    RightTrigger,
    /// The left stick, pressed in.
    LeftStick,
    /// The right stick, pressed in.
    RightStick,
}

impl PadButton {
    pub(crate) const ALL: [PadButton; 16] = [
        PadButton::South,
        PadButton::East,
        PadButton::West,
        PadButton::North,
        PadButton::Start,
        PadButton::Select,
        PadButton::LeftBumper,
        PadButton::RightBumper,
        PadButton::DPadUp,
        PadButton::DPadDown,
        PadButton::DPadLeft,
        PadButton::DPadRight,
        PadButton::LeftTrigger,
        PadButton::RightTrigger,
        PadButton::LeftStick,
        PadButton::RightStick,
    ];
}

/// An analog axis. `LeftY` and `RightY` are positive when the stick goes up. A trigger goes from 0.0 (let go)
/// to 1.0; its button is a separate event.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum PadAxis {
    LeftX,
    LeftY,
    RightX,
    RightY,
    LeftTrigger,
    RightTrigger,
}

/// One thing that happened to a pad. `pad` is the index of the pad (below [`MAX_PADS`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub enum PadEvent {
    Connected { pad: u8 },
    /// The pad went away: its buttons and axes are released.
    Disconnected { pad: u8 },
    Button { pad: u8, button: PadButton, down: bool },
    Axis { pad: u8, axis: PadAxis, value: f32 },
}

/// What one pad holds right now.
#[derive(Clone, Debug, Default)]
pub(crate) struct PadState {
    connected: bool,
    /// A button was pressed or a stick or trigger left its dead zone since the pad was connected.
    used: bool,
    buttons: Presses<PadButton>,
    /// The raw value of each [`PadAxis`], in the order of the enum.
    axes: [f32; 6],
}

impl PadState {
    /// Lets go of every button and axis, like a window that lost the focus. The pad stays connected.
    pub(crate) fn release(&mut self) {
        *self = Self { connected: self.connected, used: self.used, ..Self::default() };
    }

    pub(crate) fn hide(&mut self, buttons: &[PadButton]) {
        self.buttons.hide(buttons);
    }

    /// Every button that is down replaced by what `to` makes of it (`None`: up).
    pub(crate) fn map_buttons(&mut self, to: impl Fn(PadButton) -> Option<PadButton>) {
        self.buttons = self.buttons.map(to);
    }

    /// See [`Presses::ticked`].
    pub(crate) fn ticked(&mut self) {
        self.buttons.ticked();
    }

    pub(crate) fn connected(&self) -> bool {
        self.connected
    }

    pub(crate) fn used(&self) -> bool {
        self.used
    }

    pub(crate) fn button(&self, button: PadButton) -> bool {
        self.buttons.held(button)
    }

    /// The axis with the dead zone applied: 0.0 inside it, the raw value outside.
    pub(crate) fn axis(&self, axis: PadAxis) -> f32 {
        let value = self.axes[axis as usize];
        if value.abs() < DEADZONE {
            0.0
        } else {
            value
        }
    }

    /// The right stick (right and up are positive) with a round dead zone: it starts at 0.0 on the edge of the
    /// zone, keeps its direction, and is never longer than 1.0.
    pub(crate) fn aim(&self) -> [f32; 2] {
        let [x, y] = [PadAxis::RightX, PadAxis::RightY].map(|axis| self.axes[axis as usize]);
        let length = x.hypot(y);
        if length <= DEADZONE {
            return [0.0; 2];
        }
        let scale = ((length - DEADZONE) / (1.0 - DEADZONE)).min(1.0) / length;
        [x * scale, y * scale]
    }

    /// The left stick or the D-pad as digital steps: right and up are positive.
    pub(crate) fn steps(&self) -> [i32; 2] {
        [
            self.step(PadAxis::LeftX, PadButton::DPadLeft, PadButton::DPadRight),
            self.step(PadAxis::LeftY, PadButton::DPadDown, PadButton::DPadUp),
        ]
    }

    /// One digital step of an axis, or of the two D-pad buttons of its side (they win).
    fn step(&self, axis: PadAxis, negative: PadButton, positive: PadButton) -> i32 {
        let pad = i32::from(self.button(positive)) - i32::from(self.button(negative));
        if pad != 0 {
            return pad;
        }
        let value = self.axis(axis);
        if value >= PRESS {
            1
        } else if value <= -PRESS {
            -1
        } else {
            0
        }
    }

    pub(crate) fn apply(&mut self, event: PadEvent) {
        match event {
            PadEvent::Connected { .. } => self.connected = true,
            PadEvent::Disconnected { .. } => *self = Self::default(),
            // A pad that was never announced is connected as soon as it speaks.
            PadEvent::Button { button, down, .. } => {
                self.connected = true;
                self.used |= down;
                self.buttons.set(button, down);
            }
            PadEvent::Axis { axis, value, .. } => {
                self.connected = true;
                let least = if matches!(axis, PadAxis::LeftTrigger | PadAxis::RightTrigger) { 0.0 } else { -1.0 };
                self.axes[axis as usize] = if value.is_finite() { value.clamp(least, 1.0) } else { 0.0 };
                self.used |= self.axis(axis) != 0.0;
            }
        }
    }
}

impl PadEvent {
    /// The pad this event is about.
    pub fn pad(&self) -> u8 {
        match *self {
            PadEvent::Connected { pad } | PadEvent::Disconnected { pad } | PadEvent::Button { pad, .. } | PadEvent::Axis { pad, .. } => pad,
        }
    }
}

#[cfg(feature = "gamepad")]
pub(crate) use device::Pads;

/// The `gilrs` side: reads the devices and names them by the order of connection.
#[cfg(feature = "gamepad")]
mod device {
    use gilrs::{Axis, Button, EventType, GamepadId, Gilrs};

    use super::{PadAxis, PadButton, PadEvent, MAX_PADS};

    /// The pads of the system. Without a working backend it reports nothing.
    pub(crate) struct Pads {
        gilrs: Option<Gilrs>,
        /// The device of each pad index, in the order they showed up.
        order: Vec<GamepadId>,
    }

    impl Pads {
        pub(crate) fn open() -> Self {
            let gilrs = match Gilrs::new() {
                Ok(gilrs) => Some(gilrs),
                Err(e) => {
                    eprintln!("gamepad: no controller input ({e}); the keyboard still works");
                    None
                }
            };
            let mut pads = Self { gilrs, order: Vec::new() };
            // The pads that are plugged in already.
            let known: Vec<GamepadId> = pads.gilrs.iter().flat_map(|g| g.gamepads().map(|(id, _)| id)).collect();
            for id in known {
                pads.index_of(id);
            }
            pads
        }

        fn index_of(&mut self, id: GamepadId) -> Option<u8> {
            let at = match self.order.iter().position(|known| *known == id) {
                Some(at) => at,
                None if self.order.len() < MAX_PADS => {
                    self.order.push(id);
                    self.order.len() - 1
                }
                None => return None,
            };
            Some(at as u8)
        }

        /// Every event since the last call, as [`PadEvent`] values.
        pub(crate) fn poll(&mut self, out: &mut Vec<PadEvent>) {
            let mut raw = Vec::new();
            if let Some(gilrs) = &mut self.gilrs {
                while let Some(event) = gilrs.next_event() {
                    raw.push((event.id, event.event));
                }
            }
            for (id, event) in raw {
                let Some(pad) = self.index_of(id) else { continue };
                if let Some(event) = translate(pad, &event) {
                    out.push(event);
                }
            }
        }
    }

    fn button(button: Button) -> Option<PadButton> {
        Some(match button {
            Button::South => PadButton::South,
            Button::East => PadButton::East,
            Button::West => PadButton::West,
            Button::North => PadButton::North,
            Button::Start => PadButton::Start,
            Button::Select => PadButton::Select,
            Button::LeftTrigger => PadButton::LeftBumper,
            Button::RightTrigger => PadButton::RightBumper,
            Button::DPadUp => PadButton::DPadUp,
            Button::DPadDown => PadButton::DPadDown,
            Button::DPadLeft => PadButton::DPadLeft,
            Button::DPadRight => PadButton::DPadRight,
            // `gilrs` calls the bumpers `Trigger` and the triggers `Trigger2`.
            Button::LeftTrigger2 => PadButton::LeftTrigger,
            Button::RightTrigger2 => PadButton::RightTrigger,
            Button::LeftThumb => PadButton::LeftStick,
            Button::RightThumb => PadButton::RightStick,
            _ => return None,
        })
    }

    fn axis(axis: Axis) -> Option<PadAxis> {
        match axis {
            Axis::LeftStickX => Some(PadAxis::LeftX),
            Axis::LeftStickY => Some(PadAxis::LeftY),
            Axis::RightStickX => Some(PadAxis::RightX),
            Axis::RightStickY => Some(PadAxis::RightY),
            _ => None,
        }
    }

    /// The triggers are buttons with a value for `gilrs`, not axes.
    fn trigger(button: Button) -> Option<PadAxis> {
        match button {
            Button::LeftTrigger2 => Some(PadAxis::LeftTrigger),
            Button::RightTrigger2 => Some(PadAxis::RightTrigger),
            _ => None,
        }
    }

    fn translate(pad: u8, event: &EventType) -> Option<PadEvent> {
        match *event {
            EventType::Connected => Some(PadEvent::Connected { pad }),
            EventType::Disconnected => Some(PadEvent::Disconnected { pad }),
            EventType::ButtonPressed(b, _) => button(b).map(|button| PadEvent::Button { pad, button, down: true }),
            EventType::ButtonReleased(b, _) => button(b).map(|button| PadEvent::Button { pad, button, down: false }),
            EventType::ButtonChanged(b, value, _) => trigger(b).map(|axis| PadEvent::Axis { pad, axis, value }),
            EventType::AxisChanged(a, value, _) => axis(a).map(|axis| PadEvent::Axis { pad, axis, value }),
            _ => None,
        }
    }

    #[cfg(test)]
    mod tests {
        use super::*;

        #[test]
        fn gilrs_buttons_and_axes_map_by_place_on_the_pad() {
            assert_eq!(button(Button::South), Some(PadButton::South));
            assert_eq!(button(Button::LeftTrigger), Some(PadButton::LeftBumper));
            assert_eq!(button(Button::DPadUp), Some(PadButton::DPadUp));
            assert_eq!(button(Button::Mode), None);
            assert_eq!(axis(Axis::LeftStickY), Some(PadAxis::LeftY));
            assert_eq!((axis(Axis::RightStickX), axis(Axis::RightStickY)), (Some(PadAxis::RightX), Some(PadAxis::RightY)));
            assert_eq!(axis(Axis::LeftZ), None);
            assert_eq!((button(Button::RightTrigger2), trigger(Button::RightTrigger2)), (Some(PadButton::RightTrigger), Some(PadAxis::RightTrigger)));
            assert_eq!(trigger(Button::RightTrigger), None, "a bumper has no travel");
            assert_eq!(button(Button::RightThumb), Some(PadButton::RightStick));
            assert_eq!(translate(2, &EventType::Disconnected), Some(PadEvent::Disconnected { pad: 2 }));
            assert_eq!(translate(1, &EventType::Connected), Some(PadEvent::Connected { pad: 1 }));
        }
    }
}
