//! What the player is holding right now, for the game's input function.

use orr_bridge::PlayerSlot;
use winit::event::MouseButton;
use winit::keyboard::KeyCode;

use crate::gamepad::{PadAxis, PadButton, PadEvent, PadState, MAX_PADS};
use crate::key_menu::Bind;
use crate::mouse::{Eye, Mouse};
use crate::presses::Presses;

/// The keys of one player on a shared keyboard.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct KeyLayout {
    pub up: KeyCode,
    pub down: KeyCode,
    pub left: KeyCode,
    pub right: KeyCode,
    pub action: KeyCode,
}

impl KeyLayout {
    /// W A S D and Space: the left hand.
    pub const WASD: KeyLayout =
        KeyLayout { up: KeyCode::KeyW, down: KeyCode::KeyS, left: KeyCode::KeyA, right: KeyCode::KeyD, action: KeyCode::Space };

    /// The arrow keys and Enter: the right hand.
    pub const ARROWS: KeyLayout =
        KeyLayout { up: KeyCode::ArrowUp, down: KeyCode::ArrowDown, left: KeyCode::ArrowLeft, right: KeyCode::ArrowRight, action: KeyCode::Enter };

    /// The default keys of a local slot: slot 0 gets [`KeyLayout::WASD`], slot 1
    /// [`KeyLayout::ARROWS`], later slots none (one keyboard has room for two).
    pub fn for_slot(slot: PlayerSlot) -> Option<KeyLayout> {
        match slot.0 {
            0 => Some(Self::WASD),
            1 => Some(Self::ARROWS),
            _ => None,
        }
    }
}

/// A [`KeyLayout`] read as a stick and a button.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub struct Stick {
    /// -1 (left), 0 or 1 (right).
    pub x: i32,
    /// -1 (down), 0 or 1 (up).
    pub y: i32,
    /// The action key is down.
    pub action: bool,
}

/// Where a local player's input comes from.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Device {
    /// The keys of a layout on the shared keyboard.
    Keyboard(KeyLayout),
    /// The pad with this index (the order of connection, below `MAX_PADS` = 4).
    Pad(u8),
}

/// Keyboard, mouse and controller state of the window. The game reads it once per frame in its
/// input function and turns it into the game's own `Input` value.
#[derive(Clone, Debug, Default)]
pub struct InputContext {
    held: Presses<KeyCode>,
    pads: [PadState; MAX_PADS],
    mouse: Mouse,
    /// See [`InputContext::frame_seconds`].
    frame_seconds: f32,
    /// How much faster than the game says the right stick turns a view, right and up. `None`: as the game says.
    pad_look: Option<[f32; 2]>,
    /// Slots that were given a device by hand (see [`InputContext::assign`]).
    assigned: Vec<(PlayerSlot, Device)>,
}

impl InputContext {
    /// `true` while `key` is down. A key, mouse button or pad button that is pressed for less than a tick stays
    /// down until a tick could see it.
    pub fn held(&self, key: KeyCode) -> bool {
        self.held.held(key)
    }

    /// `true` while at least one of `keys` is down.
    pub fn any_held(&self, keys: &[KeyCode]) -> bool {
        keys.iter().any(|&k| self.held(k))
    }

    /// -1, 0 or 1: `positive` keys count up, `negative` keys count down, both together cancel.
    pub fn axis(&self, negative: &[KeyCode], positive: &[KeyCode]) -> i32 {
        i32::from(self.any_held(positive)) - i32::from(self.any_held(negative))
    }

    /// The keys of `layout` as a stick and a button.
    pub fn stick(&self, layout: &KeyLayout) -> Stick {
        Stick {
            x: self.axis(&[layout.left], &[layout.right]),
            y: self.axis(&[layout.down], &[layout.up]),
            action: self.held(layout.action),
        }
    }

    /// The default keys of `slot` ([`KeyLayout::for_slot`]) as a stick and a button.
    /// A slot without keys (the third local player on) always reads as idle. This reads the
    /// keyboard only; [`InputContext::stick_of`] follows the device of the slot, pads included.
    pub fn stick_for_slot(&self, slot: PlayerSlot) -> Stick {
        KeyLayout::for_slot(slot).map_or_else(Stick::default, |layout| self.stick(&layout))
    }

    /// `true` while a controller is connected as pad `pad`.
    pub fn pad_connected(&self, pad: u8) -> bool {
        self.pads.get(usize::from(pad)).is_some_and(PadState::connected)
    }

    /// `true` while `button` of pad `pad` is down.
    pub fn pad_button(&self, pad: u8, button: PadButton) -> bool {
        self.pads.get(usize::from(pad)).is_some_and(|p| p.button(button))
    }

    /// `true` while `button` is down on any pad.
    pub fn any_pad_button(&self, button: PadButton) -> bool {
        self.pads.iter().any(|p| p.button(button))
    }

    /// An axis of pad `pad` from -1.0 to 1.0, 0.0 inside the dead zone (up and right are positive). A trigger
    /// goes from 0.0 to 1.0. For both axes of the right stick at once use [`InputContext::pad_aim`].
    pub fn pad_axis(&self, pad: u8, axis: PadAxis) -> f32 {
        self.pads.get(usize::from(pad)).map_or(0.0, |p| p.axis(axis))
    }

    /// Pad `pad` as a stick (the left stick or the D-pad, one step per axis) and a button
    /// (`South`: A on an Xbox pad). A pad that is not there reads as idle.
    pub fn pad_stick(&self, pad: u8) -> Stick {
        self.pads.get(usize::from(pad)).map_or_else(Stick::default, |p| {
            let [x, y] = p.steps();
            Stick { x, y, action: p.button(PadButton::South) }
        })
    }

    /// The right stick of pad `pad`: right and up are positive, the length is at most 1.0. The dead zone is
    /// round, so a small push keeps its direction. `[0.0, 0.0]` without the pad.
    ///
    /// Round it to whole steps for the game's `Input`, for example the direction of a shot. To turn a view use
    /// [`crate::MouseLook::turn_by_pad`].
    pub fn pad_aim(&self, pad: u8) -> [f32; 2] {
        self.pads.get(usize::from(pad)).map_or([0.0; 2], PadState::aim)
    }

    /// Seconds since the last frame, at most 0.1: after a hitch nothing that turns with it jumps. A stick that
    /// is held says a speed, and this makes a distance of it. Zero before the first frame.
    pub fn frame_seconds(&self) -> f32 {
        self.frame_seconds
    }

    /// Sets [`InputContext::frame_seconds`]. The window does this every frame; a program that feeds
    /// [`InputContext::apply_pad`] itself can too.
    pub fn set_frame_seconds(&mut self, seconds: f32) {
        self.frame_seconds = if seconds.is_finite() { seconds.clamp(0.0, 0.1) } else { 0.0 };
    }

    /// `true` while `button` of the mouse is down. A short click counts like a short key press ([`InputContext::held`]).
    pub fn mouse_held(&self, button: MouseButton) -> bool {
        self.mouse.held(button)
    }

    /// The mouse pointer in pixels from the top left of the window, as [`crate::ViewContext::screen_size`]
    /// counts them. `None` while it is outside the window.
    pub fn pointer(&self) -> Option<[f32; 2]> {
        self.mouse.pointer()
    }

    /// The point of the 2D world under the mouse pointer, in the picture that the player sees. `None` while
    /// the pointer is outside the window, before the first picture and in a 3D run.
    ///
    /// The simulation has no floats: round the point to whole steps for the game's `Input`, for example
    /// hundredths of a unit as `i16` (`(x * 100.0) as i16`; the cast stops at the ends of the range).
    /// The input is what a replay and the other players get, so the rounding does not have to be the same
    /// on every machine.
    pub fn pointer_world(&self) -> Option<[f32; 2]> {
        self.mouse.world()
    }

    /// Where the mouse pointer meets the horizontal plane `y = height` of a 3D run, for example the ground.
    /// `None` also when the pointer is on the sky. Round it like [`InputContext::pointer_world`].
    pub fn pointer_on_plane(&self, height: f32) -> Option<[f32; 3]> {
        self.mouse.on_plane(height)
    }

    /// How far the mouse moved since the last frame, in steps of the device: right and down are positive.
    /// Zero unless the window holds the pointer ([`crate::App::capture_pointer`]). The pointer itself
    /// ([`InputContext::pointer`] and what follows from it) is `None` in that time.
    ///
    /// Do not put the motion into the game's `Input`: a tick can repeat an input and a frame can have no
    /// tick. Add it up to a direction with [`crate::MouseLook`] and send that.
    pub fn mouse_motion(&self) -> [f32; 2] {
        self.mouse.motion()
    }

    /// How far the wheel of the mouse turned since the last frame, in notches: away from the player is
    /// positive. A fine wheel or a touchpad gives parts of a notch.
    ///
    /// Do not put it into the game's `Input`, for the reason of [`InputContext::mouse_motion`]. Turn a
    /// [`crate::WheelDial`] with it and send the number that the dial shows.
    pub fn mouse_wheel(&self) -> f32 {
        self.mouse.wheel()
    }

    /// Gives `slot` a device by hand, instead of the one [`InputContext::device_of`] picks.
    pub fn assign(&mut self, slot: PlayerSlot, device: Device) {
        self.assigned.retain(|(s, _)| *s != slot);
        self.assigned.push((slot, device));
    }

    /// The device that plays `slot`: the one given by [`InputContext::assign`], else slot 0 the
    /// keyboard (WASD), slot 1 the first pad (the arrow keys while no pad is connected), slot 2
    /// the second pad, and so on. `None`: nothing plays this slot.
    pub fn device_of(&self, slot: PlayerSlot) -> Option<Device> {
        if let Some((_, device)) = self.assigned.iter().find(|(s, _)| *s == slot) {
            return Some(*device);
        }
        match slot.0 {
            0 => Some(Device::Keyboard(KeyLayout::WASD)),
            n => {
                let pad = n - 1;
                if self.pad_connected(pad) {
                    Some(Device::Pad(pad))
                } else {
                    (n == 1).then_some(Device::Keyboard(KeyLayout::ARROWS))
                }
            }
        }
    }

    /// The stick and button of the device of `slot`; idle when it has none.
    pub fn stick_of(&self, slot: PlayerSlot) -> Stick {
        match self.device_of(slot) {
            Some(Device::Keyboard(layout)) => self.stick(&layout),
            Some(Device::Pad(pad)) => self.pad_stick(pad),
            None => Stick::default(),
        }
    }

    /// Every key that is down.
    pub(crate) fn held_keys(&self) -> impl Iterator<Item = KeyCode> + '_ {
        self.held.iter()
    }

    /// This state with everything that is down replaced by what `to` makes of it (`None`: up). A key can become
    /// a mouse button and the other way round. A pad button stays on its pad, and the sticks and the pointer stay.
    pub(crate) fn map(&self, to: impl Fn(Bind) -> Option<Bind>) -> Self {
        let key = |bind| match to(bind) {
            Some(Bind::Key(key)) => Some(key),
            _ => None,
        };
        let click = |bind| match to(bind) {
            Some(Bind::Mouse(button)) => Some(button),
            _ => None,
        };
        let mouse = self.mouse.presses();
        let mut mapped = Self {
            held: self.held.map(|k| key(Bind::Key(k))).and(mouse.map(|b| key(Bind::Mouse(b)))),
            mouse: self.mouse.with_presses(mouse.map(|b| click(Bind::Mouse(b))).and(self.held.map(|k| click(Bind::Key(k))))),
            ..self.clone()
        };
        for pad in &mut mapped.pads {
            pad.map_buttons(|button| match to(Bind::Button(button)) {
                Some(Bind::Button(button)) => Some(button),
                _ => None,
            });
        }
        mapped
    }

    /// This state without the keys, pad buttons and mouse buttons given. A game screen uses it to hide the
    /// press that just closed a menu from the game input function.
    pub(crate) fn without(&self, keys: &[KeyCode], buttons: &[PadButton], mouse: &[MouseButton]) -> Self {
        let mut copy = self.clone();
        copy.mouse.hide(mouse);
        copy.held.hide(keys);
        for pad in &mut copy.pads {
            pad.hide(buttons);
        }
        copy
    }

    /// Feeds one controller event (see [`PadEvent`]). The window does this for the pads it
    /// reads; an embedding program with its own device code can too, and calls [`InputContext::ticked`].
    pub fn apply_pad(&mut self, event: PadEvent) {
        if let Some(pad) = self.pads.get_mut(usize::from(event.pad())) {
            pad.apply(event);
        }
    }

    /// Does `event` take away a pad that the player used? Ask before [`InputContext::apply_pad`].
    #[cfg_attr(not(feature = "gamepad"), allow(dead_code))]
    pub(crate) fn loses_used_pad(&self, event: PadEvent) -> bool {
        matches!(event, PadEvent::Disconnected { pad } if self.pads.get(usize::from(pad)).is_some_and(PadState::used))
    }

    pub(crate) fn set(&mut self, key: KeyCode, down: bool) {
        self.held.set(key, down);
    }

    /// The mouse buttons that are down.
    pub(crate) fn mouse_buttons(&self) -> impl Iterator<Item = MouseButton> + '_ {
        self.mouse.buttons()
    }

    pub(crate) fn set_mouse(&mut self, button: MouseButton, down: bool) {
        self.mouse.set(button, down);
    }

    pub(crate) fn move_pointer(&mut self, to: Option<[f32; 2]>) {
        self.mouse.move_to(to);
    }

    pub(crate) fn add_motion(&mut self, by: [f64; 2]) {
        self.mouse.add_motion(by);
    }

    pub(crate) fn add_wheel(&mut self, notches: f32) {
        self.mouse.add_wheel(notches);
    }

    /// All notches of the wheel since the start.
    pub(crate) fn wheel_total(&self) -> f64 {
        self.mouse.wheel_total()
    }

    /// This state with a wheel that did not turn.
    pub(crate) fn without_wheel(&self) -> Self {
        let mut copy = self.clone();
        copy.mouse.hide_wheel();
        copy
    }

    /// This state with another motion of the mouse, and with the right stick of every pad turning a view
    /// `pad_look` times as fast (see [`crate::MouseLook::turn_by_pad`]).
    pub(crate) fn with_look(&self, motion: [f32; 2], pad_look: [f32; 2]) -> Self {
        Self { mouse: self.mouse.with_motion(motion), pad_look: Some(pad_look), ..self.clone() }
    }

    pub(crate) fn pad_look(&self) -> [f32; 2] {
        self.pad_look.unwrap_or([1.0; 2])
    }

    /// The game read this frame.
    pub(crate) fn end_motion(&mut self) {
        self.mouse.end_motion();
    }

    /// The picture that the pointer is on from now on.
    pub(crate) fn see(&mut self, eye: Option<Eye>, size: (u32, u32)) {
        self.mouse.see(eye, size);
    }

    /// The simulation ran at least one tick with this state: presses that were let go before it end now. The window
    /// does this; a program that feeds [`InputContext::apply_pad`] itself calls it after the ticks of a frame.
    pub fn ticked(&mut self) {
        self.held.ticked();
        self.pads.iter_mut().for_each(PadState::ticked);
        self.mouse.ticked();
    }

    pub(crate) fn release_all(&mut self) {
        self.held.clear();
        self.mouse.release();
        for pad in &mut self.pads {
            pad.release();
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn keys_go_down_and_up() {
        let mut ctx = InputContext::default();
        ctx.set(KeyCode::KeyA, true);
        ctx.set(KeyCode::KeyA, true);
        assert!(ctx.held(KeyCode::KeyA));
        ctx.ticked();
        ctx.set(KeyCode::KeyA, false);
        assert!(!ctx.held(KeyCode::KeyA));
        ctx.set(KeyCode::KeyA, false);
        assert!(!ctx.any_held(&[KeyCode::KeyA, KeyCode::ArrowLeft]));
    }

    #[test]
    fn an_axis_reads_either_key_of_a_side_and_cancels_when_both_sides_are_down() {
        let mut ctx = InputContext::default();
        let (left, right) = ([KeyCode::KeyA, KeyCode::ArrowLeft], [KeyCode::KeyD, KeyCode::ArrowRight]);
        assert_eq!(ctx.axis(&left, &right), 0);
        ctx.set(KeyCode::ArrowRight, true);
        assert_eq!(ctx.axis(&left, &right), 1);
        ctx.set(KeyCode::KeyA, true);
        assert_eq!(ctx.axis(&left, &right), 0);
        ctx.ticked();
        ctx.set(KeyCode::ArrowRight, false);
        assert_eq!(ctx.axis(&left, &right), -1);
    }

    #[test]
    fn two_players_read_separate_keys_of_one_keyboard() {
        let mut ctx = InputContext::default();
        ctx.set(KeyCode::KeyD, true);
        ctx.set(KeyCode::Space, true);
        ctx.set(KeyCode::ArrowDown, true);
        assert_eq!(ctx.stick_for_slot(PlayerSlot(0)), Stick { x: 1, y: 0, action: true });
        assert_eq!(ctx.stick_for_slot(PlayerSlot(1)), Stick { x: 0, y: -1, action: false });
        // A slot with no default keys is idle, whatever is held.
        assert_eq!(ctx.stick_for_slot(PlayerSlot(2)), Stick::default());
        assert_eq!(ctx.stick(&KeyLayout::ARROWS), ctx.stick_for_slot(PlayerSlot(1)));
    }

    #[test]
    fn releasing_all_keys_clears_the_state() {
        let mut ctx = InputContext::default();
        ctx.set(KeyCode::Space, true);
        ctx.set(KeyCode::KeyW, true);
        // A tap that no tick saw is dropped too: the player is in another window now.
        ctx.set(KeyCode::KeyW, false);
        ctx.release_all();
        assert!(!ctx.any_held(&[KeyCode::Space, KeyCode::KeyW]));
    }

    fn axis(pad: u8, axis: PadAxis, value: f32) -> PadEvent {
        PadEvent::Axis { pad, axis, value }
    }

    fn button(pad: u8, button: PadButton, down: bool) -> PadEvent {
        PadEvent::Button { pad, button, down }
    }

    #[test]
    fn a_pad_reads_as_a_stick_with_a_dead_zone_and_a_button() {
        let mut keys = InputContext::default();
        assert!(!keys.pad_connected(0) && keys.pad_stick(0) == Stick::default(), "no pad: idle");
        keys.apply_pad(PadEvent::Connected { pad: 0 });
        assert!(keys.pad_connected(0));
        keys.apply_pad(axis(0, PadAxis::LeftX, 0.15));
        assert_eq!((keys.pad_axis(0, PadAxis::LeftX), keys.pad_stick(0).x), (0.0, 0), "inside the dead zone");
        keys.apply_pad(axis(0, PadAxis::LeftX, 0.4));
        assert_eq!((keys.pad_axis(0, PadAxis::LeftX), keys.pad_stick(0).x), (0.4, 0), "moved, but not a step yet");
        keys.apply_pad(axis(0, PadAxis::LeftX, 0.9));
        keys.apply_pad(axis(0, PadAxis::LeftY, -1.0));
        keys.apply_pad(button(0, PadButton::South, true));
        assert_eq!(keys.pad_stick(0), Stick { x: 1, y: -1, action: true });
        keys.apply_pad(axis(0, PadAxis::LeftX, f32::NAN));
        assert_eq!(keys.pad_stick(0).x, 0, "a bad value is no value");
    }

    #[test]
    fn the_dpad_wins_over_the_stick_and_opposite_buttons_cancel() {
        let mut keys = InputContext::default();
        keys.apply_pad(axis(0, PadAxis::LeftX, -1.0));
        keys.apply_pad(button(0, PadButton::DPadRight, true));
        assert_eq!(keys.pad_stick(0).x, 1);
        keys.apply_pad(button(0, PadButton::DPadLeft, true));
        assert_eq!(keys.pad_stick(0).x, -1, "both D-pad sides cancel, the stick decides");
        keys.apply_pad(button(0, PadButton::DPadUp, true));
        assert_eq!(keys.pad_stick(0).y, 1);
    }

    #[test]
    fn the_right_stick_has_a_round_dead_zone_and_a_trigger_only_pulls() {
        let mut keys = InputContext::default();
        let aim = |keys: &mut InputContext, x, y| {
            keys.apply_pad(axis(0, PadAxis::RightX, x));
            keys.apply_pad(axis(0, PadAxis::RightY, y));
            keys.pad_aim(0).map(|v| (v * 1000.0).round() / 1000.0)
        };
        assert_eq!(aim(&mut keys, 0.12, -0.16), [0.0, 0.0], "on the edge of the zone");
        assert_eq!(aim(&mut keys, 0.6, 0.0), [0.5, 0.0], "from zero at the edge");
        assert_eq!(aim(&mut keys, 0.15, 0.36), [0.091, 0.219], "a small side stays: no cross along the axes");
        assert_eq!(aim(&mut keys, 1.0, -1.0), [0.707, -0.707], "a corner is not faster");
        assert_eq!(keys.pad_stick(0), Stick::default(), "the right stick does not walk");
        assert_eq!(keys.pad_aim(1), [0.0, 0.0]);
        assert_eq!(keys.pad_aim(9), [0.0, 0.0]);

        keys.apply_pad(axis(0, PadAxis::RightTrigger, 0.6));
        assert_eq!((keys.pad_axis(0, PadAxis::RightTrigger), keys.pad_axis(0, PadAxis::LeftTrigger)), (0.6, 0.0));
        assert!(!keys.pad_button(0, PadButton::RightTrigger), "the button is an event of its own");
        keys.apply_pad(axis(0, PadAxis::RightTrigger, -1.0));
        assert_eq!(keys.pad_axis(0, PadAxis::RightTrigger), 0.0);
        keys.release_all();
        assert_eq!(keys.pad_aim(0), [0.0, 0.0]);
    }

    #[test]
    fn only_a_pad_that_was_used_is_missed_when_it_goes_away() {
        let gone = PadEvent::Disconnected { pad: 1 };
        let mut keys = InputContext::default();
        keys.apply_pad(PadEvent::Connected { pad: 1 });
        keys.apply_pad(PadEvent::Axis { pad: 1, axis: PadAxis::LeftX, value: 0.1 });
        keys.apply_pad(PadEvent::Button { pad: 0, button: PadButton::South, down: true });
        assert!(!keys.loses_used_pad(gone), "a loose stick is no use, and pad 0 is another pad");
        assert!(!keys.loses_used_pad(PadEvent::Disconnected { pad: 200 }));

        for used in [
            PadEvent::Axis { pad: 1, axis: PadAxis::LeftX, value: -0.9 },
            PadEvent::Button { pad: 1, button: PadButton::South, down: true },
        ] {
            keys.apply_pad(used);
            keys.release_all();
            assert!(!keys.loses_used_pad(used) && keys.loses_used_pad(gone), "{used:?}, also after a lost focus");
            keys.apply_pad(gone);
            assert!(!keys.loses_used_pad(gone), "it is gone already");
        }
    }

    #[test]
    fn a_disconnected_pad_lets_go_of_everything_and_a_lost_focus_keeps_it_connected() {
        let mut keys = InputContext::default();
        keys.apply_pad(PadEvent::Connected { pad: 1 });
        keys.apply_pad(button(1, PadButton::Start, true));
        keys.apply_pad(axis(1, PadAxis::LeftY, 1.0));
        assert!(keys.any_pad_button(PadButton::Start) && keys.pad_button(1, PadButton::Start));
        keys.release_all();
        assert!(keys.pad_connected(1) && !keys.any_pad_button(PadButton::Start) && keys.pad_axis(1, PadAxis::LeftY) == 0.0);
        keys.apply_pad(button(1, PadButton::Start, true));
        keys.apply_pad(PadEvent::Disconnected { pad: 1 });
        assert!(!keys.pad_connected(1) && !keys.pad_button(1, PadButton::Start));
        keys.apply_pad(button(9, PadButton::Start, true));
        assert!(!keys.any_pad_button(PadButton::Start), "a pad beyond the limit is ignored");
    }

    #[test]
    fn a_pad_button_shorter_than_a_tick_lasts_until_one_tick_saw_it() {
        let mut keys = InputContext::default();
        for down in [true, false] {
            keys.apply_pad(button(0, PadButton::DPadUp, down));
        }
        assert_eq!(keys.pad_stick(0).y, 1);
        keys.ticked();
        assert_eq!(keys.pad_stick(0).y, 0);
        keys.apply_pad(button(0, PadButton::South, true));
        keys.apply_pad(PadEvent::Disconnected { pad: 0 });
        assert!(!keys.any_pad_button(PadButton::South), "a pad that went away holds nothing");
    }

    #[test]
    fn slot_zero_plays_the_keyboard_and_slot_one_the_first_pad() {
        let mut keys = InputContext::default();
        keys.set(KeyCode::KeyD, true);
        keys.set(KeyCode::ArrowUp, true);
        assert_eq!(keys.device_of(PlayerSlot(0)), Some(Device::Keyboard(KeyLayout::WASD)));
        assert_eq!(keys.device_of(PlayerSlot(1)), Some(Device::Keyboard(KeyLayout::ARROWS)), "no pad yet: the arrow keys");
        assert_eq!(keys.device_of(PlayerSlot(2)), None);
        assert_eq!((keys.stick_of(PlayerSlot(0)).x, keys.stick_of(PlayerSlot(1)).y), (1, 1));

        keys.apply_pad(PadEvent::Connected { pad: 0 });
        keys.apply_pad(axis(0, PadAxis::LeftX, -1.0));
        keys.apply_pad(PadEvent::Connected { pad: 1 });
        keys.apply_pad(button(1, PadButton::South, true));
        assert_eq!(keys.device_of(PlayerSlot(1)), Some(Device::Pad(0)));
        assert_eq!(keys.device_of(PlayerSlot(2)), Some(Device::Pad(1)));
        assert_eq!(keys.stick_of(PlayerSlot(1)), Stick { x: -1, y: 0, action: false }, "the first pad plays slot 1");
        assert_eq!(keys.stick_of(PlayerSlot(2)), Stick { x: 0, y: 0, action: true });
        assert_eq!(keys.stick_of(PlayerSlot(0)).x, 1, "slot 0 stays on the keyboard");
        assert_eq!(keys.stick_for_slot(PlayerSlot(1)).y, 1, "stick_for_slot still reads the keyboard only");
    }

    #[test]
    fn a_slot_can_be_given_another_device() {
        let mut keys = InputContext::default();
        keys.apply_pad(PadEvent::Connected { pad: 0 });
        keys.apply_pad(axis(0, PadAxis::LeftY, 1.0));
        keys.assign(PlayerSlot(0), Device::Pad(0));
        assert_eq!(keys.stick_of(PlayerSlot(0)).y, 1);
        keys.assign(PlayerSlot(0), Device::Keyboard(KeyLayout::ARROWS));
        keys.set(KeyCode::ArrowLeft, true);
        assert_eq!(keys.stick_of(PlayerSlot(0)), Stick { x: -1, y: 0, action: false }, "a later assignment replaces the earlier one");
    }
}
