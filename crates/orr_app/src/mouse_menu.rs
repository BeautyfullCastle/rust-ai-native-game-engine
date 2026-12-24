//! The mouse screen of [`crate::Screens`]: how fast the mouse turns the view, and whether up and down are flipped.
//! A game that also turns with the right stick of a pad gets the same two rows for the stick.
//!
//! The game keeps the sensitivity it was written with. The motion that its input function reads
//! (`InputContext::mouse_motion`, and so [`crate::MouseLook`]) is already the one the player chose. The choice
//! for the stick is in [`crate::MouseLook::turn_by_pad`] only: `InputContext::pad_aim` is also a direction, for
//! example of a shot, and stays what the stick says.
//!
//! The choice can be kept in a small text file, `mouse.txt`:
//!
//! ```text
//! orrery-mouse 1
//! speed 150
//! flip off
//! stick-speed 80
//! stick-flip on
//! ```
//!
//! The last two lines are only there when the player changed the stick: an older build reads a file without them.

use crate::clicks::roll;
use crate::input::InputContext;
use crate::player_file::{Place, PlayerFile};
use crate::save::SaveError;
use crate::screens::Action;

const HEADER: &str = "orrery-mouse 1";
const FILE: &str = "mouse.txt";

/// Percent of the speed of the game. Not down to 0: a mouse that does nothing looks broken.
const STEP: u16 = 10;
const MAX: u16 = 300;

/// The rows of one device: the speed, then the flip.
const PER_DEVICE: usize = 2;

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
    /// The rows of the right stick of a pad. `None`: there are none.
    pub stick: Option<StickWords>,
    pub on: String,
    pub off: String,
}

/// The rows of the right stick on the mouse screen (see [`MouseWords::with_stick`]).
#[derive(Clone, Debug)]
pub struct StickWords {
    pub speed: String,
    pub flip: String,
}

impl Default for MouseWords {
    fn default() -> Self {
        Self {
            heading: "MOUSE".to_string(),
            open_hint: "M: MOUSE".to_string(),
            menu_hint: "UP DOWN: CHOOSE   LEFT RIGHT: CHANGE   X: DEFAULTS   BACKSPACE: BACK".to_string(),
            speed: "SPEED".to_string(),
            flip: "FLIP UP DOWN".to_string(),
            stick: None,
            on: "ON".to_string(),
            off: "OFF".to_string(),
        }
    }
}

impl MouseWords {
    /// The words for a game that turns its view with the mouse and with [`crate::MouseLook::turn_by_pad`]: the
    /// screen has the speed and the flip of both.
    pub fn with_stick() -> Self {
        Self {
            heading: "MOUSE AND STICK".to_string(),
            open_hint: "M: MOUSE AND STICK".to_string(),
            speed: "MOUSE SPEED".to_string(),
            flip: "MOUSE: FLIP UP DOWN".to_string(),
            stick: Some(StickWords { speed: "STICK SPEED".to_string(), flip: "STICK: FLIP UP DOWN".to_string() }),
            ..Self::default()
        }
    }
}

/// What the player chose for one device.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
struct Turn {
    percent: u16,
    flip: bool,
}

impl Default for Turn {
    fn default() -> Self {
        Self { percent: 100, flip: false }
    }
}

impl Turn {
    /// `[right, vertical]` as fast and as flipped as the player wants it.
    fn apply(self, [right, vertical]: [f32; 2]) -> [f32; 2] {
        let speed = f32::from(self.percent) / 100.0;
        [right * speed, if self.flip { -vertical * speed } else { vertical * speed }]
    }
}

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Choice {
    mouse: Turn,
    stick: Turn,
}

impl Choice {
    /// The device that row `at` belongs to.
    fn of_row(&mut self, at: usize) -> &mut Turn {
        if at < PER_DEVICE { &mut self.mouse } else { &mut self.stick }
    }
}

/// `true` when row `at` is a speed and not a flip.
fn is_speed(at: usize) -> bool {
    at % PER_DEVICE == 0
}

/// A row of the screen: the name, the part of the bar that is full (`None`: a row without a bar), the value, and whether the cursor is on it.
pub(crate) type Row<'a> = (&'a str, Option<f32>, String, bool);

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

    fn len(&self) -> usize {
        if self.words.stick.is_some() { 2 * PER_DEVICE } else { PER_DEVICE }
    }

    pub(crate) fn open(&mut self) {
        self.cursor = 0;
    }

    /// One press inside the menu. `true` when it did something.
    pub(crate) fn act(&mut self, action: Action) -> bool {
        let rows = self.len();
        let on_speed = is_speed(self.cursor);
        let mut choice = self.choice;
        let turn = choice.of_row(self.cursor);
        match action {
            Action::Up => self.cursor = (self.cursor + rows - 1) % rows,
            Action::Down => self.cursor = (self.cursor + 1) % rows,
            Action::Left if on_speed => turn.percent = (turn.percent - STEP).max(STEP),
            Action::Right if on_speed => turn.percent = (turn.percent + STEP).min(MAX),
            Action::Left | Action::Right | Action::Confirm if !on_speed => turn.flip = !turn.flip,
            Action::Erase => choice = Choice::default(),
            _ => return false,
        }
        self.choose(choice);
        true
    }

    /// A click on row `at`: moves the cursor there, or flips the row that has it. `true` when it did something.
    pub(crate) fn point(&mut self, at: usize) -> bool {
        if at == self.cursor {
            return self.act(Action::Confirm);
        }
        let there = at < self.len();
        if there {
            self.cursor = at;
        }
        there
    }

    /// The mouse is on the bar of row `at`, `along` (0 to 1) of its length from the left: the nearest step.
    /// The file is written by [`MouseMenu::settle`], not for every step that a pulled bar passes.
    pub(crate) fn point_bar(&mut self, at: usize, along: f32) -> bool {
        if at >= self.len() || !is_speed(at) {
            return false;
        }
        self.cursor = at;
        let steps = (along * f32::from(MAX / STEP)).round() as u16;
        let percent = (steps * STEP).clamp(STEP, MAX);
        let turn = self.choice.of_row(at);
        self.unsaved |= percent != turn.percent;
        turn.percent = percent;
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
        let to = roll(self.cursor, rows, self.len());
        if let Some(to) = to {
            self.cursor = to;
        }
        to.is_some()
    }

    pub(crate) fn rows(&self) -> Vec<Row<'_>> {
        let words = &self.words;
        let mut devices = vec![(&words.speed, &words.flip, self.choice.mouse)];
        devices.extend(words.stick.iter().map(|stick| (&stick.speed, &stick.flip, self.choice.stick)));
        let mut rows = Vec::with_capacity(self.len());
        for (speed, flip, turn) in devices {
            let flipped = if turn.flip { &words.on } else { &words.off };
            rows.push((speed.as_str(), Some(f32::from(turn.percent) / f32::from(MAX)), format!("{}%", turn.percent), rows.len() == self.cursor));
            rows.push((flip.as_str(), None, flipped.clone(), rows.len() == self.cursor));
        }
        rows
    }

    /// What the input function of the game sees. `None` when the player changed nothing.
    pub(crate) fn translate(&self, input: &InputContext) -> Option<InputContext> {
        let Choice { mouse, stick } = self.choice;
        if self.choice == Choice::default() {
            return None;
        }
        Some(input.with_look(mouse.apply(input.mouse_motion()), stick.apply([1.0, 1.0])))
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
        if self.words.stick.is_none() {
            // The player could not change it back.
            self.choice.stick = Turn::default();
        }
        self.file = Some(file);
        Ok(())
    }
}

fn encode(Choice { mouse, stick }: Choice) -> String {
    let lines = |name: &str, turn: Turn| format!("{name}speed {}\n{name}flip {}\n", turn.percent, if turn.flip { "on" } else { "off" });
    let stick = if stick == Turn::default() { String::new() } else { lines("stick-", stick) };
    format!("{HEADER}\n{}{stick}", lines("", mouse))
}

/// The file is used as a whole or not at all.
fn decode(text: &str) -> Result<Choice, String> {
    let header = text.lines().next().unwrap_or_default();
    if header != HEADER {
        return Err(format!("the first line is {header:?}, this build reads only {HEADER:?}"));
    }
    let mut choice = Choice::default();
    for line in text.lines().skip(1) {
        let (name, value) = line.split_once(' ').unwrap_or((line, ""));
        let (turn, name) = match name.strip_prefix("stick-") {
            Some(name) => (&mut choice.stick, name),
            None => (&mut choice.mouse, name),
        };
        match name {
            "speed" => turn.percent = value.parse().unwrap_or(0),
            "flip" => turn.flip = value == "on",
            _ => return Err(format!("unknown line {line:?}")),
        }
    }
    let good = [choice.mouse, choice.stick].iter().all(|turn| (STEP..=MAX).contains(&turn.percent) && turn.percent % STEP == 0);
    // Whatever was left out, said twice or misspelled does not come back as the same text.
    if good && encode(choice) == text {
        Ok(choice)
    } else {
        Err(format!("expected speeds from {STEP} to {MAX} in steps of {STEP}, and flips on or off"))
    }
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
            assert_eq!(menu.choice.mouse.percent, end);
        }
        for (along, percent) in [(0.0, STEP), (0.334, 100), (1.0, MAX), (f32::NAN, STEP)] {
            menu.point_bar(0, along);
            assert_eq!(menu.choice.mouse.percent, percent, "{along}");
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
        assert_eq!(run().choice, Choice { mouse: Turn { percent: 90, flip: true }, stick: Turn::default() });
        for bad in ["", "orrery-mouse 2\nspeed 90\nflip on\n", "orrery-mouse 1\nspeed 90\nflip o", "orrery-mouse 1\nspeed 0\nflip on\n", "orrery-mouse 1\nspeed 95\nflip on\n"] {
            std::fs::write(&path, bad).unwrap();
            assert_eq!(run().choice, Choice::default(), "{bad:?}");
        }
        run().act(Action::Right);
        assert_eq!(run().choice.mouse.percent, 110, "the next change replaces the bad file");
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn the_stick_has_its_own_speed_and_flip_and_the_aim_stays() {
        use crate::gamepad::{PadAxis, PadEvent};
        let mut input = InputContext::default();
        for axis in [PadAxis::RightX, PadAxis::RightY] {
            input.apply_pad(PadEvent::Axis { pad: 0, axis, value: 0.6 });
        }
        input.add_motion([100.0, -50.0]);
        input.set_frame_seconds(0.1);
        let read = |menu: &MouseMenu| {
            let seen = menu.translate(&input);
            let seen = seen.as_ref().unwrap_or(&input);
            let mut look = MouseLook::new(0.0);
            look.turn_by_pad(seen, 0, 100.0);
            (look, seen.mouse_motion(), seen.pad_aim(0))
        };
        let mut menu = MouseMenu::new(MouseWords::with_stick());
        let (before, motion, aim) = read(&menu);
        assert!(before.yaw() > 1.0 && before.pitch() > 1.0);
        for action in [Action::Down, Action::Down, Action::Right, Action::Right, Action::Down, Action::Confirm] {
            assert!(menu.act(action));
        }
        let (after, same_motion, same_aim) = read(&menu);
        assert!((after.yaw() - before.yaw() * 1.2).abs() < 0.001, "{after:?} {before:?}");
        assert!((after.pitch() + before.pitch() * 1.2).abs() < 0.001, "{after:?} {before:?}");
        assert_eq!((same_motion, same_aim), (motion, aim), "the mouse and the direction of a shot do not change");
        // Around both ends, and the first rows are still the ones of the mouse.
        assert!(menu.act(Action::Down) && menu.rows()[0].3);
        assert!(menu.act(Action::Up) && menu.rows()[3].3);
        assert!(!menu.point_bar(3, 0.5) && !menu.point_bar(4, 0.5) && !menu.point(4));
        assert!(menu.point_bar(2, 1.0));
        assert_eq!(menu.choice, Choice { mouse: Turn::default(), stick: Turn { percent: MAX, flip: true } });
        assert!(menu.act(Action::Erase));
        assert_eq!(read(&menu).0, before);
        let mut without = MouseMenu::new(MouseWords::default());
        assert!(!without.point_bar(2, 0.5) && !without.point(2) && without.rows().len() == 2);
    }

    #[test]
    fn the_file_says_the_stick_only_when_it_was_changed() {
        let turns = || (1..=MAX / STEP).flat_map(|n| [false, true].map(|flip| Turn { percent: n * STEP, flip }));
        for turn in turns() {
            for choice in [Choice { mouse: turn, ..Choice::default() }, Choice { stick: turn, ..Choice::default() }, Choice { mouse: turn, stick: turn }] {
                assert_eq!(decode(&encode(choice)), Ok(choice));
            }
        }
        assert_eq!(encode(Choice::default()), "orrery-mouse 1\nspeed 100\nflip off\n", "an older build reads it");
        let start = "orrery-mouse 1\nspeed 90\nflip on\n";
        for bad in ["stick-speed 80\n", "stick-flip on\n", "stick-speed 100\nstick-flip off\n", "stick-speed 80\nstick-flip on", "stick-speed 85\nstick-flip on\n", "stick-speed 080\nstick-flip on\n", "stick-flip on\nstick-speed 80\n", "speed 90\n", "\n"] {
            assert!(decode(&format!("{start}{bad}")).is_err(), "{bad:?} was accepted");
        }

        let path = std::env::temp_dir().join(format!("orr_app_stick_{}", std::process::id()));
        std::fs::write(&path, format!("{start}stick-speed 80\nstick-flip on\n")).unwrap();
        let run = |words| {
            let mut menu = MouseMenu::new(words);
            menu.remember(Place::File(path.clone())).unwrap();
            menu.choice
        };
        let mouse = Turn { percent: 90, flip: true };
        assert_eq!(run(MouseWords::with_stick()), Choice { mouse, stick: Turn { percent: 80, flip: true } });
        assert_eq!(run(MouseWords::default()), Choice { mouse, stick: Turn::default() }, "a game without the rows does not use them");
        let _ = std::fs::remove_file(path);
    }
}
