//! The key screen of [`crate::Screens`]: the keys a player gives to the actions of the game.
//!
//! The game keeps reading the keys it was written with. A press of the key that the player chose reaches
//! its input function as the key of the row ([`KeyRow`]), so a [`crate::KeyLayout`], an
//! `InputContext::axis` and an `InputContext::held` all follow without a change.
//!
//! The choice can be kept in a small text file, `keys.txt`, with one line per changed key: the key of the
//! game, then the key of the player.
//!
//! ```text
//! orrery-keys 1
//! KeyW KeyI
//! ```

use winit::keyboard::KeyCode;

use crate::input::InputContext;
use crate::player_file::{Place, PlayerFile};
use crate::save::SaveError;
use crate::screens::Action;

const HEADER: &str = "orrery-keys 1";
const FILE: &str = "keys.txt";

/// The keys a player can choose, with the names of a US keyboard. The function keys belong to the app
/// (saves), Escape closes the window, and Backspace leaves the question for a key.
const KEYS: [(KeyCode, &str); 75] = [
    (KeyCode::KeyA, "A"),
    (KeyCode::KeyB, "B"),
    (KeyCode::KeyC, "C"),
    (KeyCode::KeyD, "D"),
    (KeyCode::KeyE, "E"),
    (KeyCode::KeyF, "F"),
    (KeyCode::KeyG, "G"),
    (KeyCode::KeyH, "H"),
    (KeyCode::KeyI, "I"),
    (KeyCode::KeyJ, "J"),
    (KeyCode::KeyK, "K"),
    (KeyCode::KeyL, "L"),
    (KeyCode::KeyM, "M"),
    (KeyCode::KeyN, "N"),
    (KeyCode::KeyO, "O"),
    (KeyCode::KeyP, "P"),
    (KeyCode::KeyQ, "Q"),
    (KeyCode::KeyR, "R"),
    (KeyCode::KeyS, "S"),
    (KeyCode::KeyT, "T"),
    (KeyCode::KeyU, "U"),
    (KeyCode::KeyV, "V"),
    (KeyCode::KeyW, "W"),
    (KeyCode::KeyX, "X"),
    (KeyCode::KeyY, "Y"),
    (KeyCode::KeyZ, "Z"),
    (KeyCode::Digit0, "0"),
    (KeyCode::Digit1, "1"),
    (KeyCode::Digit2, "2"),
    (KeyCode::Digit3, "3"),
    (KeyCode::Digit4, "4"),
    (KeyCode::Digit5, "5"),
    (KeyCode::Digit6, "6"),
    (KeyCode::Digit7, "7"),
    (KeyCode::Digit8, "8"),
    (KeyCode::Digit9, "9"),
    (KeyCode::ArrowUp, "UP"),
    (KeyCode::ArrowDown, "DOWN"),
    (KeyCode::ArrowLeft, "LEFT"),
    (KeyCode::ArrowRight, "RIGHT"),
    (KeyCode::Space, "SPACE"),
    (KeyCode::Enter, "ENTER"),
    (KeyCode::Tab, "TAB"),
    (KeyCode::ShiftLeft, "LEFT SHIFT"),
    (KeyCode::ShiftRight, "RIGHT SHIFT"),
    (KeyCode::ControlLeft, "LEFT CTRL"),
    (KeyCode::ControlRight, "RIGHT CTRL"),
    (KeyCode::AltLeft, "LEFT ALT"),
    (KeyCode::AltRight, "RIGHT ALT"),
    (KeyCode::Comma, "COMMA"),
    (KeyCode::Period, "PERIOD"),
    (KeyCode::Slash, "SLASH"),
    (KeyCode::Semicolon, "SEMICOLON"),
    (KeyCode::Quote, "QUOTE"),
    (KeyCode::BracketLeft, "LEFT BRACKET"),
    (KeyCode::BracketRight, "RIGHT BRACKET"),
    (KeyCode::Backslash, "BACKSLASH"),
    (KeyCode::Minus, "MINUS"),
    (KeyCode::Equal, "EQUAL"),
    (KeyCode::Backquote, "BACKQUOTE"),
    (KeyCode::Numpad0, "NUM 0"),
    (KeyCode::Numpad1, "NUM 1"),
    (KeyCode::Numpad2, "NUM 2"),
    (KeyCode::Numpad3, "NUM 3"),
    (KeyCode::Numpad4, "NUM 4"),
    (KeyCode::Numpad5, "NUM 5"),
    (KeyCode::Numpad6, "NUM 6"),
    (KeyCode::Numpad7, "NUM 7"),
    (KeyCode::Numpad8, "NUM 8"),
    (KeyCode::Numpad9, "NUM 9"),
    (KeyCode::NumpadEnter, "NUM ENTER"),
    (KeyCode::NumpadAdd, "NUM PLUS"),
    (KeyCode::NumpadSubtract, "NUM MINUS"),
    (KeyCode::NumpadMultiply, "NUM STAR"),
    (KeyCode::NumpadDecimal, "NUM POINT"),
];

/// The name of `key` in ASCII capitals, by its place on a US keyboard (`KeyCode` is a place, not a letter).
pub fn key_label(key: KeyCode) -> String {
    KEYS.iter().find(|(known, _)| *known == key).map_or_else(|| format!("{key:?}").to_uppercase(), |(_, label)| label.to_string())
}

/// The key of a name in the file, which is the name of the `KeyCode`.
fn key_of(word: &str) -> Option<KeyCode> {
    KEYS.iter().map(|(key, _)| *key).find(|key| format!("{key:?}") == word)
}

/// One row of the key screen: something the player does in the game, and the key the game reads for it.
#[derive(Clone, Debug)]
pub struct KeyRow {
    key: KeyCode,
    name: String,
}

impl KeyRow {
    /// The row that is shown as `name`. `key` is what the input function of the game reads, and the key of
    /// the row until the player chooses another one.
    pub fn new(key: KeyCode, name: &str) -> Self {
        Self { key, name: name.to_string() }
    }
}

/// The words of the key screen. The defaults are ASCII capitals, like [`crate::Labels`].
#[derive(Clone, Debug)]
pub struct KeyWords {
    pub heading: String,
    /// Shown on the title, pause and end screens: how to open the key screen.
    pub open_hint: String,
    /// The keys of the key screen.
    pub menu_hint: String,
    /// Stands in place of the key of the row that waits for a new one.
    pub press: String,
    /// The line below the rows while a row waits.
    pub press_hint: String,
    /// The same line after a key that cannot be chosen.
    pub refused: String,
    /// The name of a key.
    pub key_name: fn(KeyCode) -> String,
}

impl Default for KeyWords {
    fn default() -> Self {
        Self {
            heading: "KEYS".to_string(),
            open_hint: "C: KEYS".to_string(),
            menu_hint: "UP DOWN: CHOOSE   ENTER: CHANGE   X: ALL DEFAULTS   BACKSPACE: BACK".to_string(),
            press: "PRESS A KEY".to_string(),
            press_hint: "BACKSPACE: KEEP THE OLD KEY".to_string(),
            refused: "THAT KEY CANNOT BE USED. PRESS ANOTHER ONE".to_string(),
            key_name: key_label,
        }
    }
}

/// The question for a new key.
#[derive(Debug, Default)]
struct Question {
    /// The keys that were down before, and the ones refused since: they answer only after they went up.
    /// `None` until the first look at the keyboard.
    ignored: Option<Vec<KeyCode>>,
    refused: bool,
}

#[derive(Debug)]
pub(crate) struct KeyMenu {
    rows: Vec<KeyRow>,
    /// The key of the player for each row. No key is in it twice.
    chosen: Vec<KeyCode>,
    pub(crate) words: KeyWords,
    cursor: usize,
    question: Option<Question>,
    /// Keys that do something else in the app.
    taken: Vec<KeyCode>,
    file: Option<PlayerFile>,
}

impl KeyMenu {
    pub(crate) fn new(rows: &[KeyRow], words: KeyWords) -> Self {
        let chosen: Vec<KeyCode> = rows.iter().map(|row| row.key).collect();
        for (i, key) in chosen.iter().enumerate() {
            assert!(!chosen[..i].contains(key), "two rows of the key screen have the key {key:?}");
            assert!(KEYS.iter().any(|(known, _)| known == key), "a row of the key screen has the key {key:?}, which a player cannot choose");
        }
        Self { rows: rows.to_vec(), chosen, words, cursor: 0, question: None, taken: Vec::new(), file: None }
    }

    pub(crate) fn enabled(&self) -> bool {
        !self.rows.is_empty()
    }

    pub(crate) fn open(&mut self) {
        self.cursor = 0;
        self.question = None;
    }

    /// A row waits for its new key: every press goes to [`KeyMenu::answer`].
    pub(crate) fn asking(&self) -> bool {
        self.question.is_some()
    }

    /// Takes the question back. `true` when there was one.
    pub(crate) fn cancel(&mut self) -> bool {
        self.question.take().is_some()
    }

    /// One press inside the menu. `true` when it did something.
    pub(crate) fn act(&mut self, action: Action) -> bool {
        let len = self.rows.len();
        if self.asking() {
            return false;
        }
        match action {
            Action::Up => self.cursor = (self.cursor + len - 1) % len,
            Action::Down => self.cursor = (self.cursor + 1) % len,
            Action::Confirm => self.question = Some(Question::default()),
            Action::Erase => {
                self.choose(self.rows.iter().map(|row| row.key).collect());
            }
            _ => return false,
        }
        true
    }

    /// Looks for a new press while a row waits. The key that ended the question is returned, so that it does
    /// nothing else. `back` keys end it without a change; `pause` keys would stop the game and are refused.
    pub(crate) fn answer(&mut self, input: &InputContext, back: &[KeyCode], pause: &[KeyCode]) -> Option<KeyCode> {
        let question = self.question.as_mut()?;
        let Some(ignored) = &mut question.ignored else {
            question.ignored = Some(input.held_keys().to_vec());
            return None;
        };
        ignored.retain(|key| input.held(*key));
        let key = *input.held_keys().iter().find(|key| !ignored.contains(key))?;
        if !back.contains(&key) {
            if pause.contains(&key) || !self.may_choose(key) {
                let question = self.question.as_mut()?;
                question.refused = true;
                question.ignored.get_or_insert_default().push(key);
                return None;
            }
            let mut chosen = self.chosen.clone();
            // The row that had the key gets the old key of this one, so that no key does two things.
            if let Some(other) = chosen.iter().position(|k| *k == key) {
                chosen[other] = chosen[self.cursor];
            }
            chosen[self.cursor] = key;
            self.choose(chosen);
        }
        self.question = None;
        Some(key)
    }

    fn may_choose(&self, key: KeyCode) -> bool {
        KEYS.iter().any(|(known, _)| *known == key) && !self.taken.contains(&key)
    }

    fn choose(&mut self, chosen: Vec<KeyCode>) {
        if chosen == self.chosen {
            return;
        }
        self.chosen = chosen;
        if let Some(file) = &self.file {
            if let Err(error) = file.write(&self.encode()) {
                eprintln!("the keys were not remembered in {}: {error}", file.path().display());
            }
        }
    }

    /// The key of the player for the key `key` of the game.
    pub(crate) fn chosen(&self, key: KeyCode) -> KeyCode {
        self.rows.iter().position(|row| row.key == key).map_or(key, |i| self.chosen[i])
    }

    /// What the input function of the game sees: each chosen key as the key of its row. A key of a row that
    /// the player gave away does nothing. `None` when every row has its own key.
    pub(crate) fn translate(&self, input: &InputContext) -> Option<InputContext> {
        if self.rows.iter().zip(&self.chosen).all(|(row, key)| row.key == *key) {
            return None;
        }
        Some(input.map_keys(|key| match self.chosen.iter().position(|k| *k == key) {
            Some(i) => Some(self.rows[i].key),
            None => (!self.rows.iter().any(|row| row.key == key)).then_some(key),
        }))
    }

    /// At most `max` rows around the cursor: the name, the key, and whether the cursor is on it.
    pub(crate) fn visible(&self, max: usize) -> impl Iterator<Item = (&str, String, bool)> {
        let max = max.max(1);
        let first = self.cursor.saturating_sub(max / 2).min(self.rows.len().saturating_sub(max));
        self.rows.iter().zip(&self.chosen).enumerate().skip(first).take(max).map(|(i, (row, key))| {
            let on = i == self.cursor;
            let key = if on && self.asking() { self.words.press.clone() } else { (self.words.key_name)(*key) };
            (row.name.as_str(), key, on)
        })
    }

    /// The line below the rows, and whether it is about a waiting row.
    pub(crate) fn hint(&self) -> (&str, bool) {
        match &self.question {
            None => (&self.words.menu_hint, false),
            Some(question) if question.refused => (&self.words.refused, true),
            Some(_) => (&self.words.press_hint, true),
        }
    }

    /// Uses the keys in the file and writes the changes into it. `taken` are keys of the app.
    pub(crate) fn remember(&mut self, place: Place, taken: Vec<KeyCode>, pause: &[KeyCode]) -> Result<(), SaveError> {
        self.taken = taken;
        let Some(file) = PlayerFile::locate(place, FILE, "keys")? else { return Ok(()) };
        match file.read().and_then(|text| text.map(|text| self.decode(&text, pause)).transpose()) {
            Ok(Some(chosen)) => self.chosen = chosen,
            Ok(None) => {}
            Err(why) => eprintln!("the remembered keys in {} are not used: {why}", file.path().display()),
        }
        self.file = Some(file);
        Ok(())
    }

    fn encode(&self) -> String {
        let changed = self.rows.iter().zip(&self.chosen).filter(|(row, key)| row.key != **key);
        changed.fold(format!("{HEADER}\n"), |out, (row, key)| format!("{out}{:?} {key:?}\n", row.key))
    }

    /// The file is used as a whole or not at all. A line for a row that the game no longer has is skipped,
    /// and a row without a line has its own key, so that a new version of a game can change its rows.
    fn decode(&self, text: &str, pause: &[KeyCode]) -> Result<Vec<KeyCode>, String> {
        if !text.ends_with('\n') {
            return Err("the file is cut off".to_string());
        }
        let mut lines = text.lines();
        let header = lines.next().unwrap_or_default();
        if header != HEADER {
            return Err(format!("the first line is {header:?}, this build reads only {HEADER:?}"));
        }
        let mut chosen: Vec<KeyCode> = self.rows.iter().map(|row| row.key).collect();
        let mut seen = Vec::new();
        for line in lines {
            let (row, key) = line.split_once(' ').and_then(|(row, key)| Some((key_of(row)?, key_of(key)?))).ok_or_else(|| format!("bad line {line:?}, expected two key names"))?;
            if seen.contains(&row) {
                return Err(format!("there are two lines for {row:?}"));
            }
            seen.push(row);
            let Some(at) = self.rows.iter().position(|r| r.key == row) else { continue };
            if pause.contains(&key) || !self.may_choose(key) {
                return Err(format!("the key {key:?} does something else"));
            }
            chosen[at] = key;
        }
        match chosen.iter().enumerate().find(|(i, key)| chosen[..*i].contains(key)) {
            Some((_, key)) => Err(format!("the key {key:?} is used twice")),
            None => Ok(chosen),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::input::{KeyLayout, Stick};

    fn keys(down: &[KeyCode]) -> InputContext {
        let mut input = InputContext::default();
        for key in down {
            input.set(*key, true);
        }
        input
    }

    fn menu() -> KeyMenu {
        KeyMenu::new(&[KeyRow::new(KeyCode::KeyW, "UP"), KeyRow::new(KeyCode::KeyS, "DOWN"), KeyRow::new(KeyCode::Space, "JUMP")], KeyWords::default())
    }

    /// Asks for a key for the row under the cursor and presses `key`.
    fn choose(menu: &mut KeyMenu, key: KeyCode) -> Option<KeyCode> {
        assert!(menu.act(Action::Confirm));
        assert_eq!(menu.answer(&keys(&[]), &[KeyCode::Backspace], &[KeyCode::KeyP]), None);
        menu.answer(&keys(&[key]), &[KeyCode::Backspace], &[KeyCode::KeyP])
    }

    fn stick(menu: &KeyMenu, down: &[KeyCode]) -> Stick {
        let input = keys(down);
        menu.translate(&input).unwrap_or(input).stick(&KeyLayout::WASD)
    }

    #[test]
    fn the_game_sees_the_chosen_key_as_its_own_and_the_old_one_does_nothing() {
        let mut menu = menu();
        assert!(menu.translate(&keys(&[KeyCode::KeyW])).is_none(), "nothing to change");
        assert_eq!(choose(&mut menu, KeyCode::KeyI), Some(KeyCode::KeyI));
        assert!(!menu.asking());
        assert_eq!(menu.chosen(KeyCode::KeyW), KeyCode::KeyI);
        assert_eq!(stick(&menu, &[KeyCode::KeyI]).y, 1);
        assert_eq!(stick(&menu, &[KeyCode::KeyW]).y, 0, "the old key was given away");
        assert_eq!(stick(&menu, &[KeyCode::KeyI, KeyCode::KeyA, KeyCode::Space]), Stick { x: -1, y: 1, action: true }, "the other keys stay");
        assert!(menu.act(Action::Erase));
        assert_eq!(stick(&menu, &[KeyCode::KeyW]).y, 1);
        assert_eq!(stick(&menu, &[KeyCode::KeyI]).y, 0);
    }

    #[test]
    fn a_key_of_another_row_changes_places_with_it() {
        let mut menu = menu();
        choose(&mut menu, KeyCode::KeyS);
        assert_eq!(menu.chosen, [KeyCode::KeyS, KeyCode::KeyW, KeyCode::Space]);
        assert_eq!((stick(&menu, &[KeyCode::KeyS]).y, stick(&menu, &[KeyCode::KeyW]).y), (1, -1));
        // The same key again changes nothing.
        choose(&mut menu, KeyCode::KeyS);
        assert_eq!(menu.chosen, [KeyCode::KeyS, KeyCode::KeyW, KeyCode::Space]);
    }

    #[test]
    fn keys_of_the_app_are_refused_and_the_question_stays() {
        let mut menu = menu();
        menu.taken = vec![KeyCode::KeyK];
        for key in [KeyCode::KeyP, KeyCode::KeyK, KeyCode::F5] {
            assert_eq!(choose(&mut menu, key), None, "{key:?}");
            assert_eq!(menu.hint(), (menu.words.refused.as_str(), true));
            assert_eq!(menu.answer(&keys(&[key]), &[], &[KeyCode::KeyP]), None, "still held");
            assert!(menu.cancel());
        }
        assert_eq!(choose(&mut menu, KeyCode::Backspace), Some(KeyCode::Backspace), "back ends the question");
        assert!(!menu.asking());
        assert_eq!(menu.chosen, [KeyCode::KeyW, KeyCode::KeyS, KeyCode::Space]);
    }

    #[test]
    fn a_key_that_was_down_before_the_question_is_no_answer_until_it_is_pressed_again() {
        let mut menu = menu();
        menu.act(Action::Confirm);
        let held = keys(&[KeyCode::Enter, KeyCode::KeyD]);
        assert_eq!((menu.answer(&held, &[], &[]), menu.answer(&held, &[], &[])), (None, None));
        assert_eq!(menu.answer(&keys(&[]), &[], &[]), None);
        assert_eq!(menu.answer(&keys(&[KeyCode::KeyD]), &[], &[]), Some(KeyCode::KeyD));
    }

    #[test]
    fn the_file_keeps_the_changes_and_a_wrong_one_is_refused_as_a_whole() {
        let path = std::env::temp_dir().join(format!("orr_app_keys_{}", std::process::id())).join(FILE);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
        let open = |taken: &[KeyCode]| {
            let mut menu = menu();
            menu.remember(Place::File(path.clone()), taken.to_vec(), &[KeyCode::KeyP]).unwrap();
            menu
        };
        let mut first = open(&[]);
        first.act(Action::Erase);
        assert!(!path.exists(), "nothing changed, nothing is written");
        choose(&mut first, KeyCode::KeyS);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "orrery-keys 1\nKeyW KeyS\nKeyS KeyW\n");
        assert_eq!(open(&[]).chosen, first.chosen);
        assert_eq!(open(&[KeyCode::KeyS]).chosen, menu().chosen, "the game took the key since");
        first.act(Action::Erase);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "orrery-keys 1\n");

        let read = |text: &str| menu().decode(text, &[KeyCode::KeyP]);
        assert_eq!(read("orrery-keys 1\r\nKeyW KeyI\r\n").unwrap()[0], KeyCode::KeyI, "an editor on Windows may change the line ends");
        assert_eq!(read("orrery-keys 1\nKeyQ KeyI\n"), Ok(menu().chosen), "a row that the game no longer has");
        for bad in ["", "orrery-keys 2\n", "orrery-keys 1\nKeyW KeyI", "orrery-keys 1\nKeyW\n", "orrery-keys 1\nKeyW F5\n", "orrery-keys 1\nKeyW KeyP\n", "orrery-keys 1\nKeyW KeyS\n", "orrery-keys 1\nKeyW KeyI\nKeyW KeyO\n", "orrery-keys 1\nKeyW KeyI KeyO\n"] {
            assert!(read(bad).is_err(), "{bad:?} was accepted");
        }
        assert!(menu().remember(Place::Game("../demo".to_string()), Vec::new(), &[]).is_err());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn every_key_has_its_own_name() {
        for (i, (key, label)) in KEYS.iter().enumerate() {
            assert!(!KEYS[..i].iter().any(|(k, l)| k == key || l == label), "{key:?}");
            assert_eq!(key_of(&format!("{key:?}")), Some(*key));
        }
    }

    #[test]
    #[should_panic(expected = "two rows")]
    fn two_rows_with_one_key_are_a_mistake_of_the_game() {
        KeyMenu::new(&[KeyRow::new(KeyCode::KeyW, "A"), KeyRow::new(KeyCode::KeyW, "B")], KeyWords::default());
    }
}
