//! The mouse screen of [`crate::Screens`]: how fast the mouse turns the view, and whether up and down are flipped.
//!
//! The game keeps the sensitivity it was written with. The motion that its input function reads
//! (`InputContext::mouse_motion`, and so [`crate::MouseLook`]) is already the one the player chose.
//!
//! The choice can be kept in a small text file, `mouse.txt`:
//!
//! ```text
//! orrery-mouse 1
//! speed 150
//! flip off
//! ```

use crate::clicks::roll;
use crate::input::InputContext;
use crate::player_file::{Place, PlayerFile};
use crate::save::SaveError;
use crate::screens::Action;

const HEADER: &str = "orrery-mouse 1";
const FILE: &str = "mouse.txt";

/// Percent of the sensitivity of the game. Not down to 0: a mouse that does nothing looks broken.
const STEP: u16 = 10;
const MAX: u16 = 300;

const SPEED: usize = 0;
const ROWS: usize = 2;

/// The words of the mouse screen. The defaults are ASCII capitals, like [`crate::Labels`].
#[derive(Clone, Debug)]
pub struct MouseWords {
    pub heading: String,
    /// Shown on the title, pause and end screens: how to open the mouse screen.
    pub open_hint: String,
    /// The keys of the mouse screen.
    pub menu_hint: String,
    /// The row of the speed.
    pub speed: String,
    /// The row that flips up and down.
    pub flip: String,
    pub on: String,
    pub off: String,
}

impl Default for MouseWords {
    fn default() -> Self {
        Self {
            heading: "MOUSE".to_string(),
            open_hint: "M: MOUSE".to_string(),
            menu_hint: "UP DOWN: CHOOSE   LEFT RIGHT: CHANGE   X: DEFAULTS   BACKSPACE: BACK".to_string(),
            speed: "SPEED".to_string(),
            flip: "FLIP UP DOWN".to_string(),
            on: "ON".to_string(),
            off: "OFF".to_string(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Choice {
    percent: u16,
    flip: bool,
}

impl Default for Choice {
    fn default() -> Self {
        Self { percent: 100, flip: false }
    }
}

#[derive(Debug)]
pub(crate) struct MouseMenu {
    pub(crate) words: MouseWords,
    choice: Choice,
    cursor: usize,
    file: Option<PlayerFile>,
    /// The bar was moved since the file was written.
    unsaved: bool,
}

impl MouseMenu {
    pub(crate) fn new(words: MouseWords) -> Self {
        Self { words, choice: Choice::default(), cursor: 0, file: None, unsaved: false }
    }

    pub(crate) fn open(&mut self) {
        self.cursor = 0;
    }

    /// One press inside the menu. `true` when it did something.
    pub(crate) fn act(&mut self, action: Action) -> bool {
        let Choice { percent, flip } = self.choice;
        let on_speed = self.cursor == SPEED;
        match action {
            Action::Up | Action::Down => self.cursor = (self.cursor + 1) % ROWS,
            Action::Left if on_speed => self.choose(Choice { percent: (percent - STEP).max(STEP), flip }),
            Action::Right if on_speed => self.choose(Choice { percent: (percent + STEP).min(MAX), flip }),
            Action::Left | Action::Right | Action::Confirm if !on_speed => self.choose(Choice { percent, flip: !flip }),
            Action::Erase => self.choose(Choice::default()),
            _ => return false,
        }
        true
    }

    /// A click on row `at`: moves the cursor there, or flips the row that has it. `true` when it did something.
    pub(crate) fn point(&mut self, at: usize) -> bool {
        if at == self.cursor {
            return self.act(Action::Confirm);
        }
        let there = at < ROWS;
        if there {
            self.cursor = at;
        }
        there
    }

    /// The mouse is on the bar of the speed, `along` (0 to 1) of its length from the left: the nearest step.
    /// The file is written by [`MouseMenu::settle`], not for every step that a pulled bar passes.
    pub(crate) fn point_bar(&mut self, along: f32) -> bool {
        self.cursor = SPEED;
        let steps = (along * f32::from(MAX / STEP)).round() as u16;
        let percent = (steps * STEP).clamp(STEP, MAX);
        self.unsaved |= percent != self.choice.percent;
        self.choice.percent = percent;
        true
    }

    /// The bar was let go of.
    pub(crate) fn settle(&mut self) {
        if self.unsaved {
            self.save();
        }
    }

    /// The wheel moves the cursor `rows` down. `true` when it moved.
    pub(crate) fn roll(&mut self, rows: i32) -> bool {
        let to = roll(self.cursor, rows, ROWS);
        if let Some(to) = to {
            self.cursor = to;
        }
        to.is_some()
    }

    /// The name, the part of the bar that is full (`None`: a row without a bar), the value, and whether the cursor is on it.
    pub(crate) fn rows(&self) -> [(&str, Option<f32>, String, bool); ROWS] {
        let Choice { percent, flip } = self.choice;
        let flip = if flip { &self.words.on } else { &self.words.off };
        [
            (&self.words.speed, Some(f32::from(percent) / f32::from(MAX)), format!("{percent}%"), self.cursor == SPEED),
            (&self.words.flip, None, flip.clone(), self.cursor != SPEED),
        ]
    }

    /// What the input function of the game sees. `None` when the player changed nothing.
    pub(crate) fn translate(&self, input: &InputContext) -> Option<InputContext> {
        if self.choice == Choice::default() {
            return None;
        }
        let speed = f32::from(self.choice.percent) / 100.0;
        let [right, down] = input.mouse_motion();
        Some(input.with_motion([right * speed, if self.choice.flip { -down * speed } else { down * speed }]))
    }

    fn choose(&mut self, choice: Choice) {
        if choice == self.choice {
            return;
        }
        self.choice = choice;
        self.save();
    }

    fn save(&mut self) {
        self.unsaved = false;
        if let Some(file) = &self.file {
            if let Err(error) = file.write(&encode(self.choice)) {
                eprintln!("the mouse settings were not remembered in {}: {error}", file.path().display());
            }
        }
    }

    /// Uses the choice in the file and writes the changes into it.
    pub(crate) fn remember(&mut self, place: Place) -> Result<(), SaveError> {
        let Some(file) = PlayerFile::locate(place, FILE, "mouse settings")? else { return Ok(()) };
        match file.read().and_then(|text| text.map(|text| decode(&text)).transpose()) {
            Ok(Some(choice)) => self.choice = choice,
            Ok(None) => {}
            Err(why) => eprintln!("the remembered mouse settings in {} are not used: {why}", file.path().display()),
        }
        self.file = Some(file);
        Ok(())
    }
}

fn encode(Choice { percent, flip }: Choice) -> String {
    format!("{HEADER}\nspeed {percent}\nflip {}\n", if flip { "on" } else { "off" })
}

/// The file is used as a whole or not at all.
fn decode(text: &str) -> Result<Choice, String> {
    let header = text.lines().next().unwrap_or_default();
    if header != HEADER {
        return Err(format!("the first line is {header:?}, this build reads only {HEADER:?}"));
    }
    // The menu writes few different files, so a file is good when it is one of them.
    let mut choices = (1..=MAX / STEP).flat_map(|n| [false, true].map(|flip| Choice { percent: n * STEP, flip }));
    choices.find(|choice| encode(*choice) == text).ok_or_else(|| format!("expected a speed from {STEP} to {MAX} in steps of {STEP}, and flip on or off"))
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MouseLook;

    /// Yaw and pitch after the mouse moved 100 right and 50 up in a game with 0.1 degrees per step.
    fn turned(menu: &MouseMenu) -> [f32; 2] {
        let mut input = InputContext::default();
        input.add_motion([100.0, -50.0]);
        let mut look = MouseLook::new(0.1);
        look.turn(&menu.translate(&input).unwrap_or(input));
        [look.yaw(), look.pitch()].map(|degrees| (degrees * 100.0).round() / 100.0)
    }

    #[test]
    fn the_game_reads_the_motion_that_the_player_chose() {
        let mut menu = MouseMenu::new(MouseWords::default());
        assert_eq!(turned(&menu), [10.0, 5.0]);
        for _ in 0..5 {
            assert!(menu.act(Action::Right));
        }
        assert_eq!(turned(&menu), [15.0, 7.5]);
        assert!(!menu.act(Action::Confirm), "Enter changes no speed");
        menu.act(Action::Down);
        assert!(menu.act(Action::Confirm));
        assert_eq!(turned(&menu), [15.0, -7.5], "only up and down flip");
        assert!(menu.act(Action::Left));
        assert_eq!(turned(&menu), [15.0, 7.5]);
        assert!(menu.act(Action::Erase));
        assert_eq!(turned(&menu), [10.0, 5.0]);
    }

    #[test]
    fn the_speed_stops_at_both_ends_and_never_at_nothing() {
        let mut menu = MouseMenu::new(MouseWords::default());
        for (action, end) in [(Action::Left, STEP), (Action::Right, MAX)] {
            for _ in 0..40 {
                menu.act(action);
            }
            assert_eq!(menu.choice.percent, end);
        }
        for (along, percent) in [(0.0, STEP), (0.334, 100), (1.0, MAX), (f32::NAN, STEP)] {
            menu.point_bar(along);
            assert_eq!(menu.choice.percent, percent, "{along}");
        }
    }

    #[test]
    fn the_choice_is_there_in_the_next_run_and_a_bad_file_is_not_used() {
        let path = std::env::temp_dir().join(format!("orr_app_mouse_{}", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let run = || {
            let mut menu = MouseMenu::new(MouseWords::default());
            menu.remember(Place::File(path.clone())).unwrap();
            menu
        };
        let mut menu = run();
        assert!(!path.exists(), "nothing was changed yet");
        menu.act(Action::Left);
        menu.act(Action::Down);
        menu.act(Action::Right);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "orrery-mouse 1\nspeed 90\nflip on\n");
        assert_eq!(run().choice, Choice { percent: 90, flip: true });
        for bad in ["", "orrery-mouse 2\nspeed 90\nflip on\n", "orrery-mouse 1\nspeed 90\nflip o", "orrery-mouse 1\nspeed 0\nflip on\n", "orrery-mouse 1\nspeed 95\nflip on\n"] {
            std::fs::write(&path, bad).unwrap();
            assert_eq!(run().choice, Choice::default(), "{bad:?}");
        }
        run().act(Action::Right);
        assert_eq!(run().choice.percent, 110, "the next change replaces the bad file");
        let _ = std::fs::remove_file(path);
    }
}
