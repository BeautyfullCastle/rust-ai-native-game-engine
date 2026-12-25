//! The key screen of [`crate::Screens`]: the keys, mouse buttons and pad buttons a player gives to the actions of the game.
//!
//! The game keeps reading the keys it was written with. A press of the key that the player chose reaches
//! its input function as the key of the row ([`KeyRow`]), so a [`crate::KeyLayout`], an
//! `InputContext::axis` and an `InputContext::held` all follow without a change. A row for a pad button
//! ([`KeyRow::pad`]) does the same for `InputContext::pad_button` and `InputContext::pad_stick`,
//! and one for a mouse button ([`KeyRow::mouse`]) for `InputContext::mouse_held`. Keys and mouse buttons can take
//! each other's place: the game sees a key that was chosen for a mouse button as that button.
//!
//! The choice can be kept in a small text file, `keys.txt`, with one line per changed row: the key or the
//! button of the game, then the one of the player.
//!
//! ```text
//! orrery-keys 1
//! KeyW KeyI
//! PadSouth PadWest
//! MouseLeft KeyF
//! ```

use std::cell::Cell;

use winit::event::MouseButton;
use winit::keyboard::KeyCode;

use crate::clicks::{roll, scroll};
use crate::gamepad::PadButton;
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

/// The mouse buttons a player can choose. The others have only a number, which differs between systems.
const CLICKS: [(MouseButton, &str); 5] = [
    (MouseButton::Left, "LEFT CLICK"),
    (MouseButton::Right, "RIGHT CLICK"),
    (MouseButton::Middle, "MIDDLE CLICK"),
    (MouseButton::Back, "MOUSE BACK"),
    (MouseButton::Forward, "MOUSE FORWARD"),
];

/// The name of the mouse button `button` in ASCII capitals.
pub fn mouse_label(button: MouseButton) -> String {
    CLICKS.iter().find(|(known, _)| *known == button).map_or_else(|| format!("{button:?}").to_uppercase(), |(_, label)| label.to_string())
}

/// The name of `key` in ASCII capitals, by its place on a US keyboard (`KeyCode` is a place, not a letter).
pub fn key_label(key: KeyCode) -> String {
    KEYS.iter().find(|(known, _)| *known == key).map_or_else(|| format!("{key:?}").to_uppercase(), |(_, label)| label.to_string())
}

/// The name of `button` in ASCII capitals, with the letters of an Xbox pad (`PadButton` is a place, not a letter).
pub fn button_label(button: PadButton) -> String {
    match button {
        PadButton::South => "PAD A",
        PadButton::East => "PAD B",
        PadButton::West => "PAD X",
        PadButton::North => "PAD Y",
        PadButton::Start => "PAD START",
        PadButton::Select => "PAD SELECT",
        PadButton::LeftBumper => "LEFT BUMPER",
        PadButton::RightBumper => "RIGHT BUMPER",
        PadButton::DPadUp => "PAD UP",
        PadButton::DPadDown => "PAD DOWN",
        PadButton::DPadLeft => "PAD LEFT",
        PadButton::DPadRight => "PAD RIGHT",
        PadButton::LeftTrigger => "LEFT TRIGGER",
        PadButton::RightTrigger => "RIGHT TRIGGER",
        PadButton::LeftStick => "LEFT STICK",
        PadButton::RightStick => "RIGHT STICK",
    }
    .to_string()
}

/// What a row is played with. A row for a pad button only ever gets a pad button, the other rows a key or a mouse button.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Bind {
    Key(KeyCode),
    Mouse(MouseButton),
    Button(PadButton),
}

impl Bind {
    /// The name in the file: the one of the `KeyCode`, or the one of the button after `Mouse` or `Pad`.
    fn word(self) -> String {
        match self {
            Bind::Key(key) => format!("{key:?}"),
            Bind::Mouse(button) => format!("Mouse{button:?}"),
            Bind::Button(button) => format!("Pad{button:?}"),
        }
    }

    fn of(word: &str) -> Option<Bind> {
        let keys = KEYS.iter().map(|(key, _)| Bind::Key(*key));
        let clicks = CLICKS.iter().map(|(button, _)| Bind::Mouse(*button));
        keys.chain(clicks).chain(PadButton::ALL.map(Bind::Button)).find(|bind| bind.word() == word)
    }

    fn same_kind(self, other: Bind) -> bool {
        matches!(self, Bind::Button(_)) == matches!(other, Bind::Button(_))
    }
}

/// One row of the key screen: something the player does in the game, and the key, the mouse button or the
/// pad button the game reads for it.
#[derive(Clone, Debug)]
pub struct KeyRow {
    bind: Bind,
    name: String,
    /// The row of a key that pauses the game.
    pauses: bool,
}

impl KeyRow {
    /// The row that is shown as `name`. `key` is what the input function of the game reads, and the key of
    /// the row until the player chooses another one.
    pub fn new(key: KeyCode, name: &str) -> Self {
        Self { bind: Bind::Key(key), name: name.to_string(), pauses: false }
    }

    /// The row of the key that pauses the game and goes on again. `key` is one of [`crate::ActionMap::pause_keys`]
    /// (`P` by default), and the player's key takes its place there. Write `{pause}` in
    /// [`crate::Labels::paused_hint`] for its name.
    ///
    /// The row takes only a key, and none that another action of the screens has, such as Enter, an arrow key
    /// or W: on a screen that key would do two things. Once another key pauses, `key` is free for the other rows.
    pub fn pause(key: KeyCode, name: &str) -> Self {
        Self { pauses: true, ..Self::new(key, name) }
    }

    /// The row of a mouse button: like [`KeyRow::new`], for what the game reads with [`InputContext::mouse_held`].
    /// With at least one such row, every row but those of pad buttons takes a key or a mouse button. Without
    /// one, no row takes a mouse button.
    pub fn mouse(button: MouseButton, name: &str) -> Self {
        Self { bind: Bind::Mouse(button), name: name.to_string(), pauses: false }
    }

    /// The row of a pad button: like [`KeyRow::new`], for what the game reads with
    /// [`InputContext::pad_button`] or [`InputContext::pad_stick`]. The choice counts for every pad.
    pub fn pad(button: PadButton, name: &str) -> Self {
        Self { bind: Bind::Button(button), name: name.to_string(), pauses: false }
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
    /// [`KeyWords::press`] for the row of a pad button.
    pub press_button: String,
    /// [`KeyWords::press_hint`] for the row of a pad button.
    pub press_button_hint: String,
    /// The name of a pad button.
    pub button_name: fn(PadButton) -> String,
    /// [`KeyWords::press`] on a screen with a [`KeyRow::mouse`].
    pub press_or_click: String,
    /// The name of a mouse button.
    pub mouse_name: fn(MouseButton) -> String,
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
            press_button: "PRESS A BUTTON".to_string(),
            press_button_hint: "START OR BACKSPACE: KEEP THE OLD BUTTON".to_string(),
            button_name: button_label,
            press_or_click: "PRESS A KEY OR CLICK".to_string(),
            mouse_name: mouse_label,
        }
    }
}

/// The keys that the screens themselves use, which limit what a row can have.
#[derive(Clone, Debug, Default)]
pub(crate) struct ScreenKeys {
    /// They end the question for a key without a change.
    pub(crate) back: Vec<KeyCode>,
    /// They pause the game as the game was written, before the player chose another key.
    pub(crate) pause: Vec<KeyCode>,
    /// They do anything else on a screen.
    pub(crate) others: Vec<KeyCode>,
}

/// The question for a new key or button.
#[derive(Debug, Default)]
struct Question {
    /// What was down before, and the keys refused since: they answer only after they went up.
    /// `None` until the first look at the keyboard and the pads.
    ignored: Option<Vec<Bind>>,
    refused: bool,
}

#[derive(Debug)]
pub(crate) struct KeyMenu {
    rows: Vec<KeyRow>,
    /// The key or button of the player for each row, of the kinds that the row can have. Nothing is in it twice.
    chosen: Vec<Bind>,
    pub(crate) words: KeyWords,
    cursor: usize,
    /// The first row that is shown.
    first: Cell<usize>,
    question: Option<Question>,
    /// Keys that do something else in the app.
    taken: Vec<KeyCode>,
    file: Option<PlayerFile>,
}

impl KeyMenu {
    pub(crate) fn new(rows: &[KeyRow], words: KeyWords) -> Self {
        let chosen: Vec<Bind> = rows.iter().map(|row| row.bind).collect();
        for (i, bind) in chosen.iter().enumerate() {
            assert!(!chosen[..i].contains(bind), "two rows of the key screen have {bind:?}");
            assert!(Bind::of(&bind.word()).is_some(), "a row of the key screen has {bind:?}, which a player cannot choose");
        }
        Self { rows: rows.to_vec(), chosen, words, cursor: 0, first: Cell::new(0), question: None, taken: Vec::new(), file: None }
    }

    pub(crate) fn enabled(&self) -> bool {
        !self.rows.is_empty()
    }

    pub(crate) fn open(&mut self) {
        self.cursor = 0;
        self.first.set(0);
        self.question = None;
    }

    /// A row waits for its new key: every press goes to [`KeyMenu::answer`] or [`KeyMenu::answer_button`].
    pub(crate) fn asking(&self) -> bool {
        self.question.is_some()
    }

    /// The row that waits is one of a pad button.
    pub(crate) fn asks_for_button(&self) -> bool {
        self.asking() && self.on_button()
    }

    fn on_button(&self) -> bool {
        matches!(self.rows[self.cursor].bind, Bind::Button(_))
    }

    /// The player can give a mouse button to a row.
    fn takes_clicks(&self) -> bool {
        self.rows.iter().any(|row| matches!(row.bind, Bind::Mouse(_)))
    }

    /// The row that waits takes a mouse button, so a click is an answer. Only the hint below the rows still
    /// takes the question back.
    pub(crate) fn asks_for_click(&self) -> bool {
        self.asking() && !self.on_button() && !self.rows[self.cursor].pauses && self.takes_clicks()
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
                self.choose(self.rows.iter().map(|row| row.bind).collect());
            }
            _ => return false,
        }
        true
    }

    /// A click on row `at`: moves the cursor there, or asks for the new key of the row that has it. `true` when it did something.
    pub(crate) fn point(&mut self, at: usize) -> bool {
        if self.asking() || at >= self.rows.len() {
            return false;
        }
        if at == self.cursor {
            return self.act(Action::Confirm);
        }
        self.cursor = at;
        true
    }

    /// The wheel moves the cursor `rows` down. Not while a row waits for its key. `true` when it moved.
    pub(crate) fn roll(&mut self, rows: i32) -> bool {
        if self.asking() {
            return false;
        }
        let to = roll(self.cursor, rows, self.rows.len());
        if let Some(to) = to {
            self.cursor = to;
        }
        to.is_some()
    }

    /// The keys that pause the game when the rows have `chosen`: the ones of the screens, with the key of the
    /// player in place of the one of a [`KeyRow::pause`].
    fn pause_with(&self, chosen: &[Bind], pause: &[KeyCode]) -> Vec<KeyCode> {
        let rows = || self.rows.iter().zip(chosen).filter(|(row, _)| row.pauses);
        let fixed = pause.iter().copied().filter(|key| !rows().any(|(row, _)| row.bind == Bind::Key(*key)));
        fixed.chain(rows().filter_map(|(_, bind)| if let Bind::Key(key) = bind { Some(*key) } else { None })).collect()
    }

    /// The keys that pause the game now. `pause` are the ones the screens were made with.
    pub(crate) fn pause_keys(&self, pause: &[KeyCode]) -> Vec<KeyCode> {
        self.pause_with(&self.chosen, pause)
    }

    /// Row `at` of `chosen` has a key that a screen needs for something else. What a player chose for another row
    /// may be a key of a screen, because a screen and the game never read it at the same time. A key that
    /// pauses is read during the game, and it also closes the screens.
    fn clashes(&self, chosen: &[Bind], at: usize, screens: &ScreenKeys) -> bool {
        let Bind::Key(key) = chosen[at] else { return self.rows[at].pauses };
        if self.rows[at].pauses {
            // Its own key is among the ones that pause; a second time means that it is a fixed one too.
            let pausing = self.pause_with(chosen, &screens.pause).iter().filter(|k| **k == key).count();
            return pausing > 1 || screens.others.contains(&key) || screens.back.contains(&key);
        }
        self.pause_with(chosen, &screens.pause).contains(&key)
    }

    /// Looks for a new press while a row waits. The key or mouse button that ended the question is returned, so
    /// that it does nothing else. The keys that go back end it without a change; one that clashes with the
    /// `screens` (see [`KeyMenu::clashes`]) is refused.
    pub(crate) fn answer(&mut self, input: &InputContext, screens: &ScreenKeys) -> Option<Bind> {
        let clicks = input.mouse_buttons().filter(|_| self.asks_for_click()).map(Bind::Mouse);
        let bind = self.fresh(input.held_keys().map(Bind::Key).chain(clicks).collect())?;
        if !matches!(bind, Bind::Key(key) if screens.back.contains(&key)) {
            let mut chosen = self.chosen.clone();
            chosen[self.cursor] = bind;
            if self.clashes(&chosen, self.cursor, screens) || !self.may_choose(bind) {
                let question = self.question.as_mut()?;
                question.refused = true;
                question.ignored.get_or_insert_default().push(bind);
                return None;
            }
            self.give(bind);
        }
        self.question = None;
        Some(bind)
    }

    /// [`KeyMenu::answer`] for the row of a pad button. The `quit` buttons (the ones that pause the game) and the
    /// `back` keys end the question without a change. Every other button can be chosen, also the one that goes
    /// back in a menu.
    pub(crate) fn answer_button(&mut self, input: &InputContext, back: &[KeyCode], quit: &[PadButton]) -> Option<Bind> {
        let keys = input.held_keys().filter(|key| back.contains(key)).map(Bind::Key);
        let buttons = PadButton::ALL.into_iter().filter(|button| input.any_pad_button(*button)).map(Bind::Button);
        let bind = self.fresh(keys.chain(buttons).collect())?;
        if matches!(bind, Bind::Button(button) if !quit.contains(&button)) {
            self.give(bind);
        }
        self.question = None;
        Some(bind)
    }

    /// The first of `held` that went down since the question was asked.
    fn fresh(&mut self, held: Vec<Bind>) -> Option<Bind> {
        let question = self.question.as_mut()?;
        let Some(ignored) = &mut question.ignored else {
            question.ignored = Some(held);
            return None;
        };
        ignored.retain(|bind| held.contains(bind));
        held.into_iter().find(|bind| !ignored.contains(bind))
    }

    /// Gives `bind` to the row under the cursor. The row that had it gets the old one of this row, so that
    /// nothing does two things.
    fn give(&mut self, bind: Bind) {
        let mut chosen = self.chosen.clone();
        if let Some(other) = chosen.iter().position(|b| *b == bind) {
            chosen[other] = chosen[self.cursor];
        }
        chosen[self.cursor] = bind;
        self.choose(chosen);
    }

    fn may_choose(&self, bind: Bind) -> bool {
        match bind {
            Bind::Key(key) => KEYS.iter().any(|(known, _)| *known == key) && !self.taken.contains(&key),
            Bind::Mouse(button) => CLICKS.iter().any(|(known, _)| *known == button) && self.takes_clicks(),
            Bind::Button(_) => true,
        }
    }

    fn choose(&mut self, chosen: Vec<Bind>) {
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

    /// The key of the player for the key `key` of the game. `key` itself when the player chose a mouse button.
    pub(crate) fn chosen(&self, key: KeyCode) -> KeyCode {
        match self.chosen_for(Bind::Key(key)) {
            Bind::Key(key) => key,
            _ => key,
        }
    }

    /// The button of the player for the pad button `button` of the game.
    pub(crate) fn chosen_button(&self, button: PadButton) -> PadButton {
        match self.chosen_for(Bind::Button(button)) {
            Bind::Button(button) => button,
            _ => button,
        }
    }

    /// The name of what the player presses for `bind` of the game.
    pub(crate) fn name_for(&self, bind: Bind) -> String {
        self.name(self.chosen_for(bind))
    }

    fn name(&self, bind: Bind) -> String {
        match bind {
            Bind::Key(key) => (self.words.key_name)(key),
            Bind::Mouse(button) => (self.words.mouse_name)(button),
            Bind::Button(button) => (self.words.button_name)(button),
        }
    }

    fn chosen_for(&self, bind: Bind) -> Bind {
        self.rows.iter().position(|row| row.bind == bind).map_or(bind, |i| self.chosen[i])
    }

    /// What the input function of the game sees: each chosen key and button as the one of its row. One of a row
    /// that the player gave away does nothing. `None` when every row has its own.
    pub(crate) fn translate(&self, input: &InputContext) -> Option<InputContext> {
        if self.rows.iter().zip(&self.chosen).all(|(row, bind)| row.bind == *bind) {
            return None;
        }
        let to = |bind: Bind| match self.chosen.iter().position(|b| *b == bind) {
            Some(i) => Some(self.rows[i].bind),
            None => (!self.rows.iter().any(|row| row.bind == bind)).then_some(bind),
        };
        Some(input.map(to))
    }

    /// At most `max` rows with the cursor among them, from row [`KeyMenu::first`]: the name, the key, and whether the cursor is on it.
    pub(crate) fn visible(&self, max: usize) -> impl Iterator<Item = (&str, String, bool)> {
        let max = max.max(1);
        let first = scroll(&self.first, self.cursor, self.rows.len(), max);
        self.rows.iter().zip(&self.chosen).enumerate().skip(first).take(max).map(|(i, (row, bind))| {
            let on = i == self.cursor;
            let shown = match bind {
                _ if !on || !self.asking() => self.name(*bind),
                Bind::Button(_) => self.words.press_button.clone(),
                _ if self.asks_for_click() => self.words.press_or_click.clone(),
                _ => self.words.press.clone(),
            };
            (row.name.as_str(), shown, on)
        })
    }

    /// The first row of the last [`KeyMenu::visible`].
    pub(crate) fn first(&self) -> usize {
        self.first.get()
    }

    /// The line below the rows, what its last parts do on a click, and whether it is about a waiting row.
    pub(crate) fn hint(&self) -> (&str, &'static [Action], bool) {
        match &self.question {
            None => (&self.words.menu_hint, &[Action::Confirm, Action::Erase, Action::Back], false),
            Some(question) if question.refused => (&self.words.refused, &[], true),
            Some(_) if self.on_button() => (&self.words.press_button_hint, &[Action::Back], true),
            Some(_) => (&self.words.press_hint, &[Action::Back], true),
        }
    }

    /// Uses the keys in the file and writes the changes into it. `taken` are keys of the app, `quit` are the
    /// pad buttons that pause the game.
    pub(crate) fn remember(&mut self, place: Place, taken: Vec<KeyCode>, screens: &ScreenKeys, quit: &[PadButton]) -> Result<(), SaveError> {
        self.taken = taken;
        let Some(file) = PlayerFile::locate(place, FILE, "keys")? else { return Ok(()) };
        match file.read().and_then(|text| text.map(|text| self.decode(&text, screens, quit)).transpose()) {
            Ok(Some(chosen)) => self.chosen = chosen,
            Ok(None) => {}
            Err(why) => eprintln!("the remembered keys in {} are not used: {why}", file.path().display()),
        }
        self.file = Some(file);
        Ok(())
    }

    fn encode(&self) -> String {
        let changed = self.rows.iter().zip(&self.chosen).filter(|(row, bind)| row.bind != **bind);
        changed.fold(format!("{HEADER}\n"), |out, (row, bind)| format!("{out}{} {}\n", row.bind.word(), bind.word()))
    }

    /// The file is used as a whole or not at all. A line for a row that the game no longer has is skipped,
    /// and a row without a line has its own key, so that a new version of a game can change its rows.
    fn decode(&self, text: &str, screens: &ScreenKeys, quit: &[PadButton]) -> Result<Vec<Bind>, String> {
        if !text.ends_with('\n') {
            return Err("the file is cut off".to_string());
        }
        let mut lines = text.lines();
        let header = lines.next().unwrap_or_default();
        if header != HEADER {
            return Err(format!("the first line is {header:?}, this build reads only {HEADER:?}"));
        }
        let mut chosen: Vec<Bind> = self.rows.iter().map(|row| row.bind).collect();
        let mut seen = Vec::new();
        for line in lines {
            let names = line.split_once(' ').and_then(|(row, bind)| Some((Bind::of(row)?, Bind::of(bind)?)));
            let (row, bind) = names.filter(|(row, bind)| row.same_kind(*bind)).ok_or_else(|| format!("bad line {line:?}, expected two names of keys or mouse buttons, or two of pad buttons"))?;
            if seen.contains(&row) {
                return Err(format!("there are two lines for {row:?}"));
            }
            seen.push(row);
            let Some(at) = self.rows.iter().position(|r| r.bind == row) else { continue };
            if matches!(bind, Bind::Button(button) if quit.contains(&button)) || !self.may_choose(bind) {
                return Err(format!("{} does something else", bind.word()));
            }
            chosen[at] = bind;
        }
        // Only the rows that the file changed: a game may be written with a key that its screens use too.
        if let Some(at) = (0..chosen.len()).find(|at| chosen[*at] != self.rows[*at].bind && self.clashes(&chosen, *at, screens)) {
            return Err(format!("{} does something else", chosen[at].word()));
        }
        match chosen.iter().enumerate().find(|(i, bind)| chosen[..*i].contains(bind)) {
            Some((_, bind)) => Err(format!("{} is used twice", bind.word())),
            None => Ok(chosen),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::gamepad::{PadAxis, PadEvent};
    use crate::input::{KeyLayout, Stick};

    fn keys(down: &[KeyCode]) -> InputContext {
        let mut input = InputContext::default();
        for key in down {
            input.set(*key, true);
        }
        input
    }

    fn screens() -> ScreenKeys {
        ScreenKeys { back: vec![KeyCode::Backspace], pause: vec![KeyCode::KeyP], others: vec![KeyCode::Enter, KeyCode::KeyW, KeyCode::KeyR] }
    }

    fn menu() -> KeyMenu {
        KeyMenu::new(&[KeyRow::new(KeyCode::KeyW, "UP"), KeyRow::new(KeyCode::KeyS, "DOWN"), KeyRow::new(KeyCode::Space, "JUMP")], KeyWords::default())
    }

    /// Asks for a key for the row under the cursor and presses `key`.
    fn choose(menu: &mut KeyMenu, key: KeyCode) -> Option<Bind> {
        assert!(menu.act(Action::Confirm));
        assert_eq!(menu.answer(&keys(&[]), &screens()), None);
        menu.answer(&keys(&[key]), &screens())
    }

    fn stick(menu: &KeyMenu, down: &[KeyCode]) -> Stick {
        let input = keys(down);
        menu.translate(&input).unwrap_or(input).stick(&KeyLayout::WASD)
    }

    #[test]
    fn the_game_sees_the_chosen_key_as_its_own_and_the_old_one_does_nothing() {
        let mut menu = menu();
        assert!(menu.translate(&keys(&[KeyCode::KeyW])).is_none(), "nothing to change");
        assert_eq!(choose(&mut menu, KeyCode::KeyI), Some(Bind::Key(KeyCode::KeyI)));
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
        assert_eq!(menu.chosen, [KeyCode::KeyS, KeyCode::KeyW, KeyCode::Space].map(Bind::Key));
        assert_eq!((stick(&menu, &[KeyCode::KeyS]).y, stick(&menu, &[KeyCode::KeyW]).y), (1, -1));
        // The same key again changes nothing.
        choose(&mut menu, KeyCode::KeyS);
        assert_eq!(menu.chosen, [KeyCode::KeyS, KeyCode::KeyW, KeyCode::Space].map(Bind::Key));
    }

    #[test]
    fn keys_of_the_app_are_refused_and_the_question_stays() {
        let mut menu = menu();
        menu.taken = vec![KeyCode::KeyK];
        for key in [KeyCode::KeyP, KeyCode::KeyK, KeyCode::F5] {
            assert_eq!(choose(&mut menu, key), None, "{key:?}");
            assert_eq!(menu.hint(), (menu.words.refused.as_str(), &[][..], true));
            assert_eq!(menu.answer(&keys(&[key]), &screens()), None, "still held");
            assert!(menu.cancel());
        }
        assert_eq!(choose(&mut menu, KeyCode::Backspace), Some(Bind::Key(KeyCode::Backspace)), "back ends the question");
        assert!(!menu.asking());
        assert_eq!(menu.chosen, [KeyCode::KeyW, KeyCode::KeyS, KeyCode::Space].map(Bind::Key));
    }

    #[test]
    fn a_key_that_was_down_before_the_question_is_no_answer_until_it_is_pressed_again() {
        let mut menu = menu();
        menu.act(Action::Confirm);
        let held = keys(&[KeyCode::Enter, KeyCode::KeyD]);
        assert_eq!((menu.answer(&held, &ScreenKeys::default()), menu.answer(&held, &ScreenKeys::default())), (None, None));
        assert_eq!(menu.answer(&keys(&[]), &ScreenKeys::default()), None);
        assert_eq!(menu.answer(&keys(&[KeyCode::KeyD]), &ScreenKeys::default()), Some(Bind::Key(KeyCode::KeyD)));
    }

    #[test]
    fn the_file_keeps_the_changes_and_a_wrong_one_is_refused_as_a_whole() {
        let path = std::env::temp_dir().join(format!("orr_app_keys_{}", std::process::id())).join(FILE);
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
        let open = |taken: &[KeyCode]| {
            let mut menu = menu();
            menu.remember(Place::File(path.clone()), taken.to_vec(), &screens(), &[PadButton::Start]).unwrap();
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

        let read = |text: &str| menu().decode(text, &screens(), &[PadButton::Start]);
        assert_eq!(read("orrery-keys 1\r\nKeyW KeyI\r\n").unwrap()[0], Bind::Key(KeyCode::KeyI), "an editor on Windows may change the line ends");
        assert_eq!(read("orrery-keys 1\nKeyQ KeyI\n"), Ok(menu().chosen), "a row that the game no longer has");
        for bad in ["", "orrery-keys 2\n", "orrery-keys 1\nKeyW KeyI", "orrery-keys 1\nKeyW\n", "orrery-keys 1\nKeyW F5\n", "orrery-keys 1\nKeyW KeyP\n", "orrery-keys 1\nKeyW KeyS\n", "orrery-keys 1\nKeyW KeyI\nKeyW KeyO\n", "orrery-keys 1\nKeyW KeyI KeyO\n"] {
            assert!(read(bad).is_err(), "{bad:?} was accepted");
        }
        assert!(menu().remember(Place::Game("../demo".to_string()), Vec::new(), &ScreenKeys::default(), &[]).is_err());
        let _ = std::fs::remove_dir_all(path.parent().unwrap());
    }

    fn pads(down: &[(u8, PadButton)]) -> InputContext {
        let mut input = InputContext::default();
        for (pad, button) in down {
            input.apply_pad(PadEvent::Button { pad: *pad, button: *button, down: true });
        }
        input
    }

    fn pad_menu() -> KeyMenu {
        KeyMenu::new(&[KeyRow::new(KeyCode::Space, "JUMP"), KeyRow::pad(PadButton::South, "PAD JUMP"), KeyRow::pad(PadButton::West, "PAD DASH")], KeyWords::default())
    }

    /// Asks for a button for the row under the cursor and presses `button` on the second pad.
    fn choose_button(menu: &mut KeyMenu, button: PadButton) -> Option<Bind> {
        assert!(menu.act(Action::Confirm) && menu.asks_for_button());
        assert_eq!(menu.answer_button(&pads(&[]), &[KeyCode::Backspace], &[PadButton::Start]), None);
        menu.answer_button(&pads(&[(1, button)]), &[KeyCode::Backspace], &[PadButton::Start])
    }

    #[test]
    fn a_chosen_button_reads_as_the_one_of_its_row_on_every_pad() {
        let mut menu = pad_menu();
        menu.act(Action::Down);
        assert_eq!(choose_button(&mut menu, PadButton::East), Some(Bind::Button(PadButton::East)), "the back button of the menus can be chosen");
        assert_eq!((menu.chosen_button(PadButton::South), menu.chosen(KeyCode::Space)), (PadButton::East, KeyCode::Space));
        let mut input = pads(&[(0, PadButton::East), (1, PadButton::South), (1, PadButton::DPadUp)]);
        input.apply_pad(PadEvent::Axis { pad: 0, axis: PadAxis::LeftX, value: 1.0 });
        input.set(KeyCode::Space, true);
        let seen = menu.translate(&input).unwrap();
        assert_eq!(seen.pad_stick(0), Stick { x: 1, y: 0, action: true }, "the stick stays");
        assert_eq!(seen.pad_stick(1), Stick { x: 0, y: 1, action: false }, "the old button was given away");
        assert!(!seen.pad_button(0, PadButton::East) && seen.held(KeyCode::Space));
        // A button of another row changes places with it.
        choose_button(&mut menu, PadButton::West);
        assert_eq!((menu.chosen_button(PadButton::South), menu.chosen_button(PadButton::West)), (PadButton::West, PadButton::East));
        assert!(menu.act(Action::Erase));
        assert!(menu.translate(&input).is_none());
    }

    #[test]
    fn a_button_question_takes_no_key_and_ends_with_the_pause_button_or_a_back_key() {
        let mut menu = pad_menu();
        menu.act(Action::Down);
        assert_eq!(choose_button(&mut menu, PadButton::Start), Some(Bind::Button(PadButton::Start)));
        assert!(!menu.asking());
        menu.act(Action::Confirm);
        assert_eq!(menu.hint(), (menu.words.press_button_hint.as_str(), &[Action::Back][..], true));
        let ask = |menu: &mut KeyMenu, input: &InputContext| menu.answer_button(input, &[KeyCode::Backspace], &[PadButton::Start]);
        // South asked the question: held, it is no answer.
        assert_eq!((ask(&mut menu, &pads(&[(0, PadButton::South)])), ask(&mut menu, &pads(&[(0, PadButton::South)]))), (None, None));
        assert_eq!(ask(&mut menu, &keys(&[KeyCode::KeyI])), None);
        assert_eq!(ask(&mut menu, &keys(&[KeyCode::KeyI, KeyCode::Backspace])), Some(Bind::Key(KeyCode::Backspace)));
        assert!(!menu.asking());
        assert_eq!(menu.chosen, pad_menu().chosen);
    }

    #[test]
    fn the_file_keeps_buttons_and_does_not_mix_them_with_keys() {
        let mut menu = pad_menu();
        choose(&mut menu, KeyCode::KeyI);
        menu.act(Action::Down);
        choose_button(&mut menu, PadButton::DPadUp);
        let read = |text: &str| pad_menu().decode(text, &screens(), &[PadButton::Start]);
        assert_eq!(menu.encode(), "orrery-keys 1\nSpace KeyI\nPadSouth PadDPadUp\n");
        assert_eq!(read(&menu.encode()), Ok(menu.chosen));
        for bad in ["PadSouth KeyI", "Space PadSouth", "PadSouth PadStart", "PadSouth PadWest", "PadSouth South", "PadSouth PadGuide"] {
            assert!(read(&format!("orrery-keys 1\n{bad}\n")).is_err(), "{bad:?} was accepted");
        }
    }

    fn clicks(down: &[MouseButton]) -> InputContext {
        let mut input = InputContext::default();
        for button in down {
            input.set_mouse(*button, true);
        }
        input
    }

    fn mouse_menu() -> KeyMenu {
        KeyMenu::new(&[KeyRow::new(KeyCode::Space, "JUMP"), KeyRow::mouse(MouseButton::Left, "FIRE"), KeyRow::pad(PadButton::South, "PAD JUMP")], KeyWords::default())
    }

    /// Asks for a key or a click for the row under the cursor and presses `button`.
    fn choose_click(menu: &mut KeyMenu, button: MouseButton) -> Option<Bind> {
        assert!(menu.act(Action::Confirm));
        assert_eq!(menu.answer(&clicks(&[]), &ScreenKeys::default()), None);
        menu.answer(&clicks(&[button]), &ScreenKeys::default())
    }

    #[test]
    fn keys_and_mouse_buttons_take_the_place_of_each_other() {
        let mut menu = mouse_menu();
        // What the game sees of Space and the left button.
        let seen = |menu: &KeyMenu, input: InputContext| {
            let input = menu.translate(&input).unwrap_or(input);
            (input.held(KeyCode::Space), input.mouse_held(MouseButton::Left))
        };
        assert_eq!(choose_click(&mut menu, MouseButton::Right), Some(Bind::Mouse(MouseButton::Right)));
        assert_eq!(seen(&menu, clicks(&[MouseButton::Right])), (true, false));
        assert_eq!(seen(&menu, clicks(&[MouseButton::Left, MouseButton::Right])), (true, true));
        assert_eq!(seen(&menu, keys(&[KeyCode::Space])), (false, false), "the old key was given away");
        assert_eq!(menu.name_for(Bind::Key(KeyCode::Space)), "RIGHT CLICK");
        menu.act(Action::Down);
        assert_eq!(choose(&mut menu, KeyCode::KeyF), Some(Bind::Key(KeyCode::KeyF)));
        assert_eq!((seen(&menu, keys(&[KeyCode::KeyF])), seen(&menu, clicks(&[MouseButton::Left]))), ((false, true), (false, false)));
        // The button of another row changes places with it.
        choose_click(&mut menu, MouseButton::Right);
        assert_eq!(menu.chosen[..2], [Bind::Key(KeyCode::KeyF), Bind::Mouse(MouseButton::Right)]);
        let mut input = clicks(&[MouseButton::Right]);
        input.move_pointer(Some([3.0, 4.0]));
        assert_eq!(menu.translate(&input).unwrap().pointer(), Some([3.0, 4.0]), "the pointer stays");
        assert!(menu.act(Action::Erase));
        assert!(menu.translate(&input).is_none());
    }

    #[test]
    fn only_a_screen_with_a_mouse_row_takes_a_click_and_a_pad_row_never() {
        let mut keys_only = menu();
        assert_eq!(choose_click(&mut keys_only, MouseButton::Left), None);
        assert!(keys_only.asking() && !keys_only.asks_for_click() && keys_only.hint().0 == keys_only.words.press_hint);
        assert!(keys_only.decode("orrery-keys 1\nKeyW MouseLeft\n", &ScreenKeys::default(), &[]).is_err());

        let mut menu = mouse_menu();
        assert_eq!(choose_click(&mut menu, MouseButton::Other(9)), None, "a button without a name");
        assert!(menu.asks_for_click() && menu.hint().0 == menu.words.refused);
        menu.cancel();
        menu.act(Action::Up);
        menu.act(Action::Confirm);
        assert!(menu.asks_for_button() && !menu.asks_for_click());
    }

    #[test]
    fn the_file_keeps_mouse_buttons_and_does_not_mix_them_with_pad_buttons() {
        let mut menu = mouse_menu();
        choose_click(&mut menu, MouseButton::Left);
        assert_eq!(menu.encode(), "orrery-keys 1\nSpace MouseLeft\nMouseLeft Space\n");
        assert_eq!(mouse_menu().decode(&menu.encode(), &ScreenKeys::default(), &[]), Ok(menu.chosen));
        for bad in ["MouseLeft PadSouth", "PadSouth MouseLeft", "Space MouseLeft", "Space MouseOther(9)", "Space Left"] {
            assert!(mouse_menu().decode(&format!("orrery-keys 1\n{bad}\n"), &ScreenKeys::default(), &[]).is_err(), "{bad:?} was accepted");
        }
    }

    #[test]
    fn every_key_has_its_own_name() {
        for (i, (key, label)) in KEYS.iter().enumerate() {
            assert!(!KEYS[..i].iter().any(|(k, l)| k == key || l == label), "{key:?}");
            assert_eq!(Bind::of(&format!("{key:?}")), Some(Bind::Key(*key)));
        }
        for (i, (button, label)) in CLICKS.iter().enumerate() {
            assert!(!CLICKS[..i].iter().any(|(b, l)| b == button || l == label), "{button:?}");
            assert_eq!(Bind::of(&Bind::Mouse(*button).word()), Some(Bind::Mouse(*button)));
        }
        for (i, button) in PadButton::ALL.into_iter().enumerate() {
            assert!(!PadButton::ALL[..i].iter().any(|b| *b == button || button_label(*b) == button_label(button)), "{button:?}");
            assert_eq!(Bind::of(&Bind::Button(button).word()), Some(Bind::Button(button)));
        }
    }

    #[test]
    #[should_panic(expected = "two rows")]
    fn two_rows_with_one_key_are_a_mistake_of_the_game() {
        KeyMenu::new(&[KeyRow::new(KeyCode::KeyW, "A"), KeyRow::new(KeyCode::KeyW, "B")], KeyWords::default());
    }

    /// "PAUSE" is the row under the cursor.
    fn pause_menu() -> KeyMenu {
        let rows = [KeyRow::pause(KeyCode::KeyP, "PAUSE"), KeyRow::new(KeyCode::KeyE, "USE"), KeyRow::new(KeyCode::KeyW, "UP")];
        KeyMenu::new(&rows, KeyWords::default())
    }

    #[test]
    fn the_row_of_the_pause_key_moves_the_pause_and_frees_its_own_key() {
        let mut menu = pause_menu();
        assert_eq!(menu.pause_keys(&[KeyCode::KeyP, KeyCode::Pause]), [KeyCode::Pause, KeyCode::KeyP]);
        assert_eq!(choose(&mut menu, KeyCode::KeyP), Some(Bind::Key(KeyCode::KeyP)), "its own key again");
        assert_eq!(choose(&mut menu, KeyCode::Tab), Some(Bind::Key(KeyCode::Tab)));
        assert_eq!(menu.pause_keys(&[KeyCode::KeyP, KeyCode::Pause]), [KeyCode::Pause, KeyCode::Tab]);
        // The other rows: P is free now, and Tab is not.
        menu.act(Action::Down);
        assert_eq!(choose(&mut menu, KeyCode::Tab), None);
        assert!(menu.cancel());
        assert_eq!(choose(&mut menu, KeyCode::KeyP), Some(Bind::Key(KeyCode::KeyP)));
        assert!(menu.translate(&keys(&[KeyCode::KeyP])).unwrap().held(KeyCode::KeyE));
        assert!(menu.act(Action::Erase));
        assert_eq!(menu.pause_keys(&[KeyCode::KeyP]), [KeyCode::KeyP]);
    }

    #[test]
    fn the_pause_key_cannot_be_a_key_of_the_screens_and_changes_places_with_one_of_the_game() {
        let mut menu = pause_menu();
        // W moves in a list: the row "UP" has it and may, the pause may not.
        for key in [KeyCode::Enter, KeyCode::KeyR, KeyCode::KeyW, KeyCode::F5] {
            assert_eq!(choose(&mut menu, key), None, "{key:?}");
            assert!(menu.cancel());
        }
        let two = ScreenKeys { pause: vec![KeyCode::KeyP, KeyCode::KeyO], ..screens() };
        menu.act(Action::Confirm);
        menu.answer(&keys(&[]), &two);
        assert_eq!(menu.answer(&keys(&[KeyCode::KeyO]), &two), None, "it pauses already");
        assert!(menu.cancel());
        assert!(choose(&mut menu, KeyCode::KeyE).is_some());
        assert_eq!(menu.chosen, [KeyCode::KeyE, KeyCode::KeyP, KeyCode::KeyW].map(Bind::Key));
    }

    #[test]
    fn a_remembered_pause_key_is_checked_like_a_chosen_one() {
        let read = |text: &str| pause_menu().decode(&format!("orrery-keys 1\n{text}"), &screens(), &[]);
        let mut menu = pause_menu();
        choose(&mut menu, KeyCode::KeyE);
        assert_eq!(menu.encode(), "orrery-keys 1\nKeyP KeyE\nKeyE KeyP\n");
        assert_eq!(pause_menu().decode(&menu.encode(), &screens(), &[]), Ok(menu.chosen));
        for bad in ["KeyE KeyP\n", "KeyP Enter\n", "KeyP KeyW\nKeyW KeyP\n", "KeyP MouseLeft\n", "KeyP Tab\nKeyE Tab\n"] {
            assert!(read(bad).is_err(), "{bad:?} was accepted");
        }
        assert!(read("KeyP Tab\nKeyW KeyP\n").is_ok());
    }

    #[test]
    fn the_pause_row_takes_no_click_even_on_a_screen_with_a_mouse_row() {
        let rows = [KeyRow::pause(KeyCode::KeyP, "PAUSE"), KeyRow::mouse(MouseButton::Left, "FIRE")];
        let mut menu = KeyMenu::new(&rows, KeyWords::default());
        assert!(menu.act(Action::Confirm));
        assert_eq!(menu.answer(&clicks(&[]), &screens()), None);
        assert_eq!(menu.answer(&clicks(&[MouseButton::Left]), &screens()), None);
        assert!(menu.asking() && !menu.asks_for_click());
        assert_eq!(menu.chosen, [Bind::Key(KeyCode::KeyP), Bind::Mouse(MouseButton::Left)]);
    }
}
