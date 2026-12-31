//! The mouse of the window: where the pointer is and which buttons are down.

use orr_render::{Camera, Camera3D};
use winit::event::MouseButton;

use crate::presses::Presses;

/// The camera of the picture that the player sees.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Eye {
    D2(Camera),
    D3(Camera3D),
}

impl Eye {
    /// Where a point of the world is in a picture of `size` pixels, from the top left. `None`: behind the camera.
    pub(crate) fn screen_of(&self, at: [f32; 3], size: (u32, u32)) -> Option<[f32; 2]> {
        match self {
            Eye::D2(camera) => Some(camera.world_to_screen([at[0], at[1]], size)),
            Eye::D3(camera) => camera.world_to_screen(at, size),
        }
    }
}

/// Fed by the window, read through [`crate::InputContext`].
#[derive(Clone, Debug, Default)]
pub(crate) struct Mouse {
    pressed: Presses<MouseButton>,
    /// In pixels of the window, from the top left. `None`: outside the window.
    pointer: Option<[f32; 2]>,
    /// The last picture: its camera and its size in pixels.
    seen: Option<(Eye, (u32, u32))>,
    /// How far the mouse moved since the last frame, while the window held the pointer. Right and down.
    motion: [f32; 2],
    /// Notches of the wheel since the last frame, away from the player.
    wheel: f32,
    /// All notches since the start. A reader that remembers it sees each turn once, however often it looks.
    wheel_total: f64,
}

impl Mouse {
    pub fn held(&self, button: MouseButton) -> bool {
        self.pressed.held(button)
    }

    pub fn buttons(&self) -> impl Iterator<Item = MouseButton> + '_ {
        self.pressed.iter()
    }

    pub fn presses(&self) -> &Presses<MouseButton> {
        &self.pressed
    }

    /// The same mouse with other buttons down.
    pub fn with_presses(&self, pressed: Presses<MouseButton>) -> Self {
        Self { pressed, ..self.clone() }
    }

    pub fn pointer(&self) -> Option<[f32; 2]> {
        self.pointer
    }

    pub fn world(&self) -> Option<[f32; 2]> {
        match (self.pointer?, self.seen?) {
            (at, (Eye::D2(camera), size)) => finite(camera.screen_to_world(at, size)),
            _ => None,
        }
    }

    pub fn on_plane(&self, height: f32) -> Option<[f32; 3]> {
        match (self.pointer?, self.seen?) {
            (at, (Eye::D3(camera), size)) => finite(camera.screen_to_plane_y(at, size, height)?),
            _ => None,
        }
    }

    pub fn set(&mut self, button: MouseButton, down: bool) {
        self.pressed.set(button, down);
    }

    /// See [`Presses::ticked`].
    pub fn ticked(&mut self) {
        self.pressed.ticked();
    }

    pub fn move_to(&mut self, pointer: Option<[f32; 2]>) {
        self.pointer = pointer.and_then(finite);
    }

    pub fn motion(&self) -> [f32; 2] {
        self.motion
    }

    pub fn add_motion(&mut self, by: [f64; 2]) {
        if let Some([x, y]) = finite(by.map(|v| v as f32)) {
            self.motion = [self.motion[0] + x, self.motion[1] + y];
        }
    }

    /// This mouse with another motion in this frame.
    pub fn with_motion(&self, motion: [f32; 2]) -> Self {
        Self { motion, ..self.clone() }
    }

    pub fn wheel(&self) -> f32 {
        self.wheel
    }

    pub fn wheel_total(&self) -> f64 {
        self.wheel_total
    }

    pub fn add_wheel(&mut self, notches: f32) {
        if notches.is_finite() {
            self.wheel += notches;
            self.wheel_total += f64::from(notches);
        }
    }

    pub fn hide_wheel(&mut self) {
        self.wheel = 0.0;
    }

    /// A frame read the motion and the wheel.
    pub fn end_motion(&mut self) {
        self.motion = [0.0; 2];
        self.wheel = 0.0;
    }

    pub fn see(&mut self, eye: Option<Eye>, size: (u32, u32)) {
        self.seen = eye.map(|eye| (eye, size));
    }

    pub fn hide(&mut self, buttons: &[MouseButton]) {
        self.pressed.hide(buttons);
    }

    /// Lets go of the buttons and forgets the motion and the wheel. The pointer stays where it is.
    pub fn release(&mut self) {
        self.pressed.clear();
        self.end_motion();
    }
}

/// Finds the second report of a notch on X11. A wheel that has only buttons there (the mouse of a remote
/// desktop, a test tool) presses and releases one for each notch, and winit reports a turn for both. The device
/// event of the release comes before the turn that it makes. Other wheels send no such device events.
#[derive(Debug, Default)]
pub(crate) struct WheelEcho(bool);

impl WheelEcho {
    /// The device reported its button `button`.
    pub fn button(&mut self, button: u32, down: bool) {
        // Elsewhere these numbers are the side buttons of a mouse.
        if cfg!(target_os = "linux") && (4..=7).contains(&button) {
            self.0 = !down;
        }
    }

    /// The window got a turn of the wheel. `true` when it repeats the last one.
    pub fn repeats(&mut self) -> bool {
        std::mem::take(&mut self.0)
    }
}

fn finite<const N: usize>(at: [f32; N]) -> Option<[f32; N]> {
    at.iter().all(|v| v.is_finite()).then_some(at)
}

#[cfg(test)]
mod tests {
    use super::*;

    const SIZE: (u32, u32) = (800, 600);

    #[test]
    fn a_lost_focus_lets_go_of_the_buttons_and_keeps_the_pointer() {
        let mut mouse = Mouse::default();
        mouse.move_to(Some([10.0, 20.0]));
        mouse.set(MouseButton::Left, true);
        mouse.release();
        assert!(!mouse.held(MouseButton::Left));
        assert_eq!(mouse.pointer(), Some([10.0, 20.0]));
        mouse.move_to(Some([f32::NAN, 0.0]));
        assert_eq!(mouse.pointer(), None, "a bad value is no value");
    }

    #[test]
    fn the_motion_adds_up_until_a_frame_read_it() {
        let mut mouse = Mouse::default();
        mouse.add_motion([3.0, -1.0]);
        mouse.add_motion([f64::NAN, 5.0]);
        mouse.add_motion([0.5, 2.0]);
        assert_eq!(mouse.motion(), [3.5, 1.0]);
        mouse.end_motion();
        assert_eq!(mouse.motion(), [0.0, 0.0]);
        mouse.add_motion([9.0, 9.0]);
        mouse.release();
        assert_eq!(mouse.motion(), [0.0, 0.0], "the focus is gone");
    }

    #[test]
    fn the_wheel_adds_up_until_a_frame_read_it() {
        let mut mouse = Mouse::default();
        for notches in [1.0, f32::NAN, 0.5] {
            mouse.add_wheel(notches);
        }
        assert_eq!((mouse.wheel(), mouse.wheel_total()), (1.5, 1.5));
        mouse.end_motion();
        assert_eq!((mouse.wheel(), mouse.wheel_total()), (0.0, 1.5));
        mouse.add_wheel(-2.0);
        mouse.release();
        assert_eq!((mouse.wheel(), mouse.wheel_total()), (0.0, -0.5), "the focus is gone");
    }

    #[test]
    #[cfg(target_os = "linux")]
    fn a_notch_of_a_wheel_with_only_buttons_counts_once() {
        let mut echo = WheelEcho::default();
        assert_eq!([(); 2].map(|()| echo.repeats()), [false; 2], "a wheel without buttons");
        for _ in 0..2 {
            echo.button(4, true);
            assert!(!echo.repeats());
            echo.button(4, false);
            assert!(echo.repeats());
        }
        // The release came to another window.
        echo.button(5, false);
        echo.button(5, true);
        assert!(!echo.repeats());
        echo.button(1, false);
        assert!(!echo.repeats(), "a click");
    }

    #[test]
    fn the_pointer_is_in_world_units_of_the_2d_picture() {
        let mut mouse = Mouse::default();
        mouse.move_to(Some([400.0, 0.0]));
        assert_eq!(mouse.world(), None, "nothing was drawn yet");
        mouse.see(Some(Eye::D2(Camera::new([2.0, 1.0], 3.0))), SIZE);
        assert_eq!(mouse.world(), Some([2.0, 4.0]), "the middle of the top edge");
        mouse.move_to(Some([700.0, 300.0]));
        assert_eq!(mouse.world(), Some([5.0, 1.0]));
        assert_eq!(mouse.on_plane(0.0), None, "a 2D picture has no ground plane");
        mouse.move_to(None);
        assert_eq!(mouse.world(), None, "outside the window");
    }

    #[test]
    fn the_pointer_meets_the_ground_of_the_3d_picture() {
        let mut mouse = Mouse::default();
        let camera = Camera3D::perspective([0.0, 10.0, 10.0], [0.0, 0.0, 0.0], 60.0);
        mouse.see(Some(Eye::D3(camera)), SIZE);
        let point = [2.0, 0.0, -1.0];
        mouse.move_to(camera.world_to_screen(point, SIZE));
        let at = mouse.on_plane(0.0).unwrap();
        assert!(at.iter().zip(point).all(|(a, b)| (a - b).abs() < 1e-3), "{at:?}");
        assert_eq!(mouse.world(), None, "a 3D picture has no flat world point");
        mouse.see(Some(Eye::D3(Camera3D::perspective([0.0, 1.0, 0.0], [0.0, 2.0, -5.0], 40.0))), SIZE);
        mouse.move_to(Some([400.0, 0.0]));
        assert_eq!(mouse.on_plane(0.0), None, "the sky");
    }
}
