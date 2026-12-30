//! Holding the mouse pointer in the window, for games where moving the mouse turns the view.

use winit::dpi::PhysicalPosition;
use winit::window::{CursorGrabMode, Window};

use crate::input::InputContext;

/// Does the game want the pointer now? Asked once per frame (see [`crate::App::capture_pointer`]).
pub(crate) type Wanted = Box<dyn Fn() -> bool>;

/// How the system holds the pointer.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Hold {
    /// It stays where it is.
    Locked,
    /// It moves, but not out of the window.
    Confined,
}

/// What the window can do with the pointer.
pub(crate) trait Pointer {
    /// Keeps the pointer in the window and hides it.
    fn hold(&self) -> Result<Hold, String>;
    /// Shows the pointer again and lets it leave.
    fn let_go(&self);
    /// Puts the pointer in the middle of the window and returns where that is, if the system allows it.
    fn center(&self) -> Option<[f32; 2]>;
}

impl Pointer for Window {
    fn hold(&self) -> Result<Hold, String> {
        // Not every system has both: X11 only confines, macOS only locks.
        let hold = match self.set_cursor_grab(CursorGrabMode::Locked) {
            Ok(()) => Hold::Locked,
            Err(_) => self.set_cursor_grab(CursorGrabMode::Confined).map(|()| Hold::Confined).map_err(|e| e.to_string())?,
        };
        self.set_cursor_visible(false);
        Ok(hold)
    }

    fn let_go(&self) {
        let _ = self.set_cursor_grab(CursorGrabMode::None);
        self.set_cursor_visible(true);
    }

    fn center(&self) -> Option<[f32; 2]> {
        let size = self.inner_size();
        let (x, y) = (size.width / 2, size.height / 2);
        self.set_cursor_position(PhysicalPosition::new(x, y)).ok()?;
        Some([x as f32, y as f32])
    }
}

/// Follows what the game wants and whether the window has the focus.
#[derive(Default)]
pub(crate) struct Capture {
    /// `None`: this run never holds the pointer.
    wanted: Option<Wanted>,
    focused: bool,
    held: Option<Hold>,
    /// The last motion, while an event that is its double can still follow (see [`Capture::moved`]).
    last: Option<[f64; 2]>,
    /// The system refused, and the player was told.
    refused: bool,
}

impl Capture {
    pub fn new(wanted: Option<Wanted>) -> Self {
        Self { wanted, ..Self::default() }
    }

    /// `true` while the window holds the pointer: only then does moving the mouse count as motion.
    pub fn held(&self) -> bool {
        self.held.is_some()
    }

    /// The device reported a motion. Returns it when it counts for the game.
    ///
    /// An X11 server reports every motion twice to a program that confines the pointer. The window gets its
    /// own event after each real motion ([`Capture::pointer_moved`]), so an equal motion before that event is
    /// the double. A system that locks the pointer has neither the doubles nor the events in between.
    pub fn moved(&mut self, by: [f64; 2]) -> Option<[f64; 2]> {
        let hold = self.held?;
        if hold == Hold::Confined && self.last.take() == Some(by) {
            return None;
        }
        self.last = Some(by);
        Some(by)
    }

    /// The window got an event of the pointer: the next motion is a new one.
    pub fn pointer_moved(&mut self) {
        self.last = None;
    }

    /// Once per frame, after the game read its input.
    pub fn update(&mut self, pointer: &impl Pointer, keys: &mut InputContext) {
        let wanted = self.focused && self.wanted.as_ref().is_some_and(|wanted| wanted());
        if wanted && self.held.is_none() {
            match pointer.hold() {
                Ok(hold) => {
                    self.held = Some(hold);
                    self.last = None;
                    keys.move_pointer(None);
                }
                // It can be refused for a moment (another program holds the pointer): the next frame asks again.
                Err(error) => {
                    if !std::mem::replace(&mut self.refused, true) {
                        eprintln!("the mouse pointer cannot be held in the window: {error}");
                    }
                }
            }
        } else if !wanted {
            // A screen of the game opened: its words can be clicked from a place the player can find.
            self.release(pointer, keys);
        }
    }

    /// The game is over and a screen without it opens: the player needs the pointer there.
    pub fn release(&mut self, pointer: &impl Pointer, keys: &mut InputContext) {
        if self.held.take().is_some() {
            pointer.let_go();
            keys.move_pointer(pointer.center());
        }
    }

    /// The window got or lost the focus. Another window has the pointer at once, where the player left it.
    pub fn focus(&mut self, focused: bool, pointer: &impl Pointer) {
        self.focused = focused;
        if !focused && self.held.take().is_some() {
            pointer.let_go();
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::{Cell, RefCell};
    use std::rc::Rc;

    use super::*;

    struct Desk {
        refuses: Cell<bool>,
        hold: Cell<Hold>,
        did: RefCell<Vec<&'static str>>,
    }

    impl Default for Desk {
        fn default() -> Self {
            Self { refuses: Cell::new(false), hold: Cell::new(Hold::Locked), did: RefCell::default() }
        }
    }

    impl Desk {
        fn did(&self) -> Vec<&'static str> {
            self.did.take()
        }
    }

    impl Pointer for Desk {
        fn hold(&self) -> Result<Hold, String> {
            self.did.borrow_mut().push("hold");
            if self.refuses.get() { Err("busy".to_string()) } else { Ok(self.hold.get()) }
        }
        fn let_go(&self) {
            self.did.borrow_mut().push("let go");
        }
        fn center(&self) -> Option<[f32; 2]> {
            self.did.borrow_mut().push("center");
            Some([400.0, 300.0])
        }
    }

    fn capture(wanted: bool) -> (Capture, Rc<Cell<bool>>, Desk, InputContext) {
        let wanted = Rc::new(Cell::new(wanted));
        let asks = wanted.clone();
        let mut keys = InputContext::default();
        keys.move_pointer(Some([5.0, 6.0]));
        (Capture::new(Some(Box::new(move || asks.get()))), wanted, Desk::default(), keys)
    }

    #[test]
    fn the_pointer_is_held_while_the_game_wants_it_and_comes_back_in_the_middle() {
        let (mut capture, wanted, desk, mut keys) = capture(true);
        capture.update(&desk, &mut keys);
        assert!(!capture.held() && desk.did().is_empty(), "not before the window has the focus");
        capture.focus(true, &desk);
        capture.update(&desk, &mut keys);
        capture.update(&desk, &mut keys);
        assert_eq!((capture.held(), desk.did(), keys.pointer()), (true, vec!["hold"], None));
        wanted.set(false);
        capture.update(&desk, &mut keys);
        capture.update(&desk, &mut keys);
        assert_eq!((capture.held(), desk.did(), keys.pointer()), (false, vec!["let go", "center"], Some([400.0, 300.0])));
    }

    #[test]
    fn another_window_gets_the_pointer_where_it_is_and_the_focus_takes_it_back() {
        let (mut capture, _, desk, mut keys) = capture(true);
        capture.focus(true, &desk);
        capture.update(&desk, &mut keys);
        capture.focus(false, &desk);
        capture.update(&desk, &mut keys);
        assert_eq!((capture.held(), desk.did()), (false, vec!["hold", "let go"]));
        capture.focus(true, &desk);
        capture.update(&desk, &mut keys);
        assert_eq!((capture.held(), desk.did()), (true, vec!["hold"]));
    }

    #[test]
    fn a_refusal_is_asked_again_and_leaves_the_pointer_usable() {
        let (mut capture, _, desk, mut keys) = capture(true);
        desk.refuses.set(true);
        capture.focus(true, &desk);
        capture.update(&desk, &mut keys);
        assert_eq!((capture.held(), keys.pointer()), (false, Some([5.0, 6.0])));
        desk.refuses.set(false);
        capture.update(&desk, &mut keys);
        assert!(capture.held());
    }

    #[test]
    fn a_confined_pointer_counts_a_doubled_motion_once_and_equal_motions_each() {
        let (mut capture, _, desk, mut keys) = capture(true);
        assert_eq!(capture.moved([1.0, 0.0]), None, "a free pointer turns nothing");
        desk.hold.set(Hold::Confined);
        capture.focus(true, &desk);
        capture.update(&desk, &mut keys);
        let (a, b) = ([1.0, 0.0], [0.0, 2.0]);
        // The server doubles: every motion comes twice, then the event of the window.
        for by in [a, a, b] {
            assert_eq!((capture.moved(by), capture.moved(by)), (Some(by), None));
            capture.pointer_moved();
        }
        // It does not double: the event of the window parts two equal motions.
        for _ in 0..2 {
            assert_eq!(capture.moved(a), Some(a));
            capture.pointer_moved();
        }
    }

    #[test]
    fn a_locked_pointer_counts_every_motion() {
        let (mut capture, _, desk, mut keys) = capture(true);
        capture.focus(true, &desk);
        capture.update(&desk, &mut keys);
        assert_eq!([0; 3].map(|_| capture.moved([1.0, 0.0])), [Some([1.0, 0.0]); 3]);
    }

    #[test]
    fn a_game_that_never_asked_keeps_its_pointer() {
        let (desk, mut keys) = (Desk::default(), InputContext::default());
        let mut capture = Capture::new(None);
        capture.focus(true, &desk);
        capture.update(&desk, &mut keys);
        assert!(!capture.held() && desk.did().is_empty());
    }
}
