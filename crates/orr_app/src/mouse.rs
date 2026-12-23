//! The mouse of the window: where the pointer is and which buttons are down.

use orr_render::{Camera, Camera3D};
use winit::event::MouseButton;

/// The camera of the picture that the player sees.
#[derive(Clone, Copy, Debug)]
pub(crate) enum Eye {
    D2(Camera),
    D3(Camera3D),
}

#[derive(Clone, Copy, Debug)]
struct Pressed {
    button: MouseButton,
    /// No tick could see this press yet.
    fresh: bool,
    /// It was let go while `fresh`: it stays down until a tick could see it.
    released: bool,
}

/// Fed by the window, read through [`crate::InputContext`].
#[derive(Clone, Debug, Default)]
pub(crate) struct Mouse {
    pressed: Vec<Pressed>,
    /// In pixels of the window, from the top left. `None`: outside the window.
    pointer: Option<[f32; 2]>,
    /// The last picture: its camera and its size in pixels.
    seen: Option<(Eye, (u32, u32))>,
    /// How far the mouse moved since the last frame, while the window held the pointer. Right and down.
    motion: [f32; 2],
}

impl Mouse {
    pub fn held(&self, button: MouseButton) -> bool {
        self.pressed.iter().any(|p| p.button == button)
    }

    pub fn buttons(&self) -> impl Iterator<Item = MouseButton> + '_ {
        self.pressed.iter().map(|p| p.button)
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
        let at = self.pressed.iter().position(|p| p.button == button);
        match (down, at) {
            (true, None) => self.pressed.push(Pressed { button, fresh: true, released: false }),
            (true, Some(i)) => self.pressed[i].released = false,
            (false, Some(i)) if self.pressed[i].fresh => self.pressed[i].released = true,
            (false, Some(i)) => drop(self.pressed.swap_remove(i)),
            (false, None) => {}
        }
    }

    /// A tick ran with the presses so far: the ones that were already let go end now.
    pub fn ticked(&mut self) {
        self.pressed.retain(|p| !p.released);
        self.pressed.iter_mut().for_each(|p| p.fresh = false);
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

    /// A frame read the motion.
    pub fn end_motion(&mut self) {
        self.motion = [0.0; 2];
    }

    pub fn see(&mut self, eye: Option<Eye>, size: (u32, u32)) {
        self.seen = eye.map(|eye| (eye, size));
    }

    pub fn hide(&mut self, buttons: &[MouseButton]) {
        self.pressed.retain(|p| !buttons.contains(&p.button));
    }

    /// Lets go of the buttons and forgets the motion. The pointer stays where it is.
    pub fn release(&mut self) {
        self.pressed.clear();
        self.end_motion();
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
    fn a_click_shorter_than_a_tick_lasts_until_one_tick_saw_it() {
        let mut mouse = Mouse::default();
        mouse.set(MouseButton::Left, true);
        mouse.set(MouseButton::Left, false);
        assert!(mouse.held(MouseButton::Left), "no tick ran yet");
        mouse.ticked();
        assert!(!mouse.held(MouseButton::Left));

        // A press that a tick saw ends at once.
        mouse.set(MouseButton::Right, true);
        mouse.ticked();
        assert!(mouse.held(MouseButton::Right), "still down");
        mouse.set(MouseButton::Right, false);
        assert!(!mouse.held(MouseButton::Right));
    }

    #[test]
    fn a_second_press_before_the_tick_keeps_the_button_down() {
        let mut mouse = Mouse::default();
        for down in [true, false, true] {
            mouse.set(MouseButton::Left, down);
        }
        mouse.ticked();
        assert!(mouse.held(MouseButton::Left));
        assert_eq!(mouse.buttons().count(), 1);
    }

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
