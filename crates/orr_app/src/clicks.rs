//! The mouse on the screens of [`crate::Screens`]: what a click does at each place of the last picture.
//!
//! The screens have no layout of their own: `Screens::draw` places the words and leaves a [`Spot`] for each
//! one that a click can use. The next press looks it up there, so a click always means what the player saw.

use std::cell::Cell;
use std::ops::Range;

use winit::event::MouseButton;

use crate::input::InputContext;
use crate::overlay::Overlay;
use crate::screens::{Action, Screen};
use crate::typeset::{Align, ScreenRect};

/// The color of what the pointer is on.
pub(crate) const HOVER: [f32; 4] = [1.0, 1.0, 1.0, 1.0];

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) enum Hit {
    /// The same as the key of the action.
    Do(Action),
    /// The row of a list, counted from the first one (also when that is scrolled away).
    Row(usize),
    /// The bar of a row of the sound or the mouse screen, from nothing at the left edge to full at the right one.
    Bar(usize),
}

#[derive(Clone, Copy, Debug)]
struct Spot {
    rect: ScreenRect,
    hit: Hit,
}

#[derive(Debug, Default)]
pub(crate) struct Clicks {
    pointer: Option<[f32; 2]>,
    /// The left and the right button at the last look.
    down: [bool; 2],
    /// All notches of the wheel at the last look, and the part of a notch that no row was moved for.
    wheel: f64,
    rest: f64,
    /// The screen that the spots belong to.
    screen: Option<Screen>,
    spots: Vec<Spot>,
    drag: Option<Drag>,
}

/// A bar that the left button took hold of and did not let go of yet.
#[derive(Clone, Copy, Debug)]
struct Drag {
    screen: Screen,
    row: usize,
    /// Where the pointer was when the bar was last set.
    x: f32,
}

impl Clicks {
    /// Follows the mouse. Returns whether the left and the right button went down since the last look.
    /// Must see every frame, also while the game is played: a button held there is no click on the screen
    /// that comes up.
    pub(crate) fn look(&mut self, input: &InputContext) -> [bool; 2] {
        self.pointer = input.pointer();
        let down = [MouseButton::Left, MouseButton::Right].map(|button| input.mouse_held(button));
        let before = std::mem::replace(&mut self.down, down);
        [down[0] && !before[0], down[1] && !before[1]]
    }

    /// How many rows down the wheel turned a list since the last call. Must see every frame, like
    /// [`Clicks::look`]; what turned while no list was shown (`on` is `false`) counts for nothing. The same
    /// frame can come once per local player: only the first call sees its turn.
    pub(crate) fn wheel(&mut self, input: &InputContext, on: bool) -> i32 {
        let total = input.wheel_total();
        let by = total - std::mem::replace(&mut self.wheel, total);
        self.rest = if on { self.rest - by } else { 0.0 };
        let rows = self.rest.trunc();
        self.rest -= rows;
        rows as i32
    }

    /// A new picture of `screen`.
    pub(crate) fn begin(&mut self, screen: Screen) {
        self.screen = Some(screen);
        self.spots.clear();
    }

    /// Later spots cover earlier ones. `true` when the pointer is on this one.
    pub(crate) fn add(&mut self, rect: ScreenRect, hit: Hit) -> bool {
        self.spots.push(Spot { rect, hit });
        self.pointer.is_some_and(|at| contains(rect, at))
    }

    /// What is under the pointer in the picture of `screen`, and how far to the right in it (0 to 1). Only
    /// once per picture: after a click the words may mean something else.
    pub(crate) fn take(&mut self, screen: Screen) -> Option<(Hit, f32)> {
        let at = self.pointer.filter(|_| self.screen == Some(screen))?;
        let spot = self.spots.iter().rev().find(|spot| contains(spot.rect, at)).copied()?;
        self.spots.clear();
        if let Hit::Bar(row) = spot.hit {
            self.drag = Some(Drag { screen, row, x: at[0] });
        }
        Some((spot.hit, along(spot.rect, at[0])))
    }

    /// The row whose bar the held left button pulls, and how far along it (0 to 1) the pointer is now. The
    /// pointer may be above, below or past the ends of the bar. `None` while it does not move, so that a key
    /// can still change the value, and before the picture that follows the last change.
    pub(crate) fn pull(&mut self) -> Option<(usize, f32)> {
        let drag = self.drag.as_mut()?;
        let x = self.pointer?[0];
        if x == drag.x || self.screen != Some(drag.screen) {
            return None;
        }
        let bar = self.spots.iter().find(|spot| spot.hit == Hit::Bar(drag.row))?.rect;
        drag.x = x;
        Some((drag.row, along(bar, x)))
    }

    /// `true` once, when a bar was let go of: the left button is up, or `screen` is not the one it is on.
    pub(crate) fn let_go(&mut self, screen: Screen) -> bool {
        self.drag.take_if(|drag| !self.down[0] || drag.screen != screen).is_some()
    }
}

fn along(rect: ScreenRect, x: f32) -> f32 {
    ((x - rect.x) / rect.w).clamp(0.0, 1.0)
}

fn contains(rect: ScreenRect, [x, y]: [f32; 2]) -> bool {
    (rect.x..rect.x + rect.w).contains(&x) && (rect.y..rect.y + rect.h).contains(&y)
}

/// Draws a hint in the middle of `area` and returns its height. Its parts, which two or more spaces divide,
/// are buttons: the last ones do `actions`, in this order. A hint with fewer parts, or with a line break, is
/// only text. A hint that is wider than the area breaks between its parts.
pub(crate) fn draw_hint(overlay: &mut Overlay, clicks: &mut Clicks, area: ScreenRect, size: f32, color: [f32; 4], text: &str, actions: &[Action]) -> f32 {
    let parts = parts(text);
    if actions.is_empty() || parts.len() < actions.len() || text.contains('\n') {
        return overlay.text_box(area, size, color, text, Align::Center)[1];
    }
    let plain = parts.len() - actions.len();
    let mut y = area.y;
    let mut next = 0;
    while next < parts.len() {
        let first = next;
        next += 1;
        let start = parts[first].start;
        while next < parts.len() && (area.w <= 0.0 || overlay.measure(&text[start..parts[next].end], size)[0] <= area.w) {
            next += 1;
        }
        let line = ScreenRect { y, ..area };
        let [wide, high] = overlay.text_box(line, size, color, &text[start..parts[next - 1].end], Align::Center);
        let left = area.x + Align::Center.offset(area.w, wide);
        for at in first.max(plain)..next {
            let hit = Hit::Do(actions[at - plain]);
            let part = &text[parts[at].clone()];
            if next - first == 1 {
                // Alone on its line, or on several when it is wider than the area.
                if clicks.add(ScreenRect::new(left, y, wide, high), hit) {
                    overlay.text_box(line, size, HOVER, part, Align::Center);
                }
                continue;
            }
            let x = left + overlay.measure(&text[start..parts[at].start], size)[0];
            if clicks.add(ScreenRect::new(x, y, overlay.measure(part, size)[0], high), hit) {
                overlay.text_box(ScreenRect::new(x, y, 0.0, 0.0), size, HOVER, part, Align::Left);
            }
        }
        y += high;
    }
    y - area.y
}

/// The parts of `text` between runs of two or more spaces.
fn parts(text: &str) -> Vec<Range<usize>> {
    let mut found = Vec::new();
    let mut from = 0;
    for piece in text.split("  ") {
        let trimmed = piece.trim_start();
        let start = from + piece.len() - trimmed.len();
        let part = trimmed.trim_end();
        if !part.is_empty() {
            found.push(start..start + part.len());
        }
        from += piece.len() + 2;
    }
    found
}

/// Where the wheel moves the cursor of a list of `len` rows. It stops at the ends, unlike the keys. `None`: it
/// stays.
pub(crate) fn roll(cursor: usize, rows: i32, len: usize) -> Option<usize> {
    let to = cursor.saturating_add_signed(rows as isize).min(len.checked_sub(1)?);
    (to != cursor).then_some(to)
}

/// The first of the `max` rows that are shown of a list of `len`. The list scrolls only as far as the cursor
/// needs, so that a row stays under the pointer when a click moves the cursor to it.
pub(crate) fn scroll(first: &Cell<usize>, cursor: usize, len: usize, max: usize) -> usize {
    let at = first.get().min(cursor).max((cursor + 1).saturating_sub(max)).min(len.saturating_sub(max));
    first.set(at);
    at
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_hint_is_divided_at_two_or_more_spaces() {
        let text = " P: 계속   R: 다시 시작  B: X ";
        assert_eq!(parts(text).into_iter().map(|part| &text[part]).collect::<Vec<_>>(), ["P: 계속", "R: 다시 시작", "B: X"]);
        assert!(parts("   ").is_empty() && parts("").is_empty());
    }

    #[test]
    fn a_hint_wider_than_the_window_breaks_between_its_buttons() {
        let text = "ONE: TWO   THREE: FOUR   FIVE: SIX";
        let mut overlay = Overlay::default();
        let mut clicks = Clicks::default();
        let width = overlay.measure("ONE: TWO   THREE: FOUR", 14.0)[0] + 1.0;
        let used = draw_hint(&mut overlay, &mut clicks, ScreenRect::new(10.0, 20.0, width, 0.0), 14.0, HOVER, text, &[Action::Erase, Action::Back]);
        assert_eq!(overlay.texts().iter().map(|t| t.text.as_str()).collect::<Vec<_>>(), ["ONE: TWO   THREE: FOUR", "FIVE: SIX"]);
        assert_eq!(clicks.spots.iter().map(|spot| spot.hit).collect::<Vec<_>>(), [Hit::Do(Action::Erase), Hit::Do(Action::Back)]);
        let [erase, back] = [clicks.spots[0].rect, clicks.spots[1].rect];
        assert_eq!(erase.x + erase.w, overlay.texts()[0].pos[0] + width - 1.0, "the end of the first line");
        assert_eq!((back.x, back.y), (overlay.texts()[1].pos[0], erase.y + erase.h));
        assert_eq!(used, erase.h + back.h);
    }

    #[test]
    fn a_hint_without_enough_parts_is_only_text() {
        for text in ["PRESS P OR R", "P: RESUME\nR: RESTART   X: Y"] {
            let (mut overlay, mut clicks) = (Overlay::default(), Clicks::default());
            draw_hint(&mut overlay, &mut clicks, ScreenRect::new(0.0, 0.0, 900.0, 0.0), 14.0, HOVER, text, &[Action::Confirm, Action::Restart]);
            assert!(clicks.spots.is_empty() && !overlay.texts().is_empty(), "{text:?}");
        }
    }

    #[test]
    fn the_wheel_moves_the_cursor_to_the_ends_and_no_further() {
        assert_eq!([-1, 1, 9, -9].map(|rows| roll(1, rows, 4)), [Some(0), Some(2), Some(3), Some(0)]);
        assert_eq!((roll(0, -1, 4), roll(3, 1, 4), roll(0, 1, 0)), (None, None, None));
    }

    #[test]
    fn a_list_scrolls_no_more_than_the_cursor_needs() {
        let first = Cell::new(0);
        let shown = [0, 2, 3, 9, 7, 6, 0].map(|cursor| scroll(&first, cursor, 10, 3));
        assert_eq!(shown, [0, 0, 1, 7, 7, 6, 0]);
        assert_eq!(scroll(&Cell::new(9), 1, 2, 3), 0, "the list got shorter");
    }
}
