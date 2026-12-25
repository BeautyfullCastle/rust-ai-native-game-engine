//! The save slot menu of [`crate::Screens`]: the list a player picks a slot from to save, load or erase.
//!
//! This file is the menu without keys or drawing: rows, the cursor, the second press that an
//! overwrite or an erase needs, and the request that `Screens::serve_saves` carries out with the
//! files. `screens.rs` owns when the menu is shown.

use std::cell::Cell;
use std::cmp::Reverse;
use std::time::{SystemTime, UNIX_EPOCH};

use crate::clicks::{roll, scroll};
use crate::save::{SaveEntry, SaveNotice};
use crate::screens::Action;

/// The words of the save menu. The defaults are ASCII capitals, like [`crate::Labels`].
#[derive(Clone, Debug)]
pub struct SaveWords {
    /// Heading of the list that saves.
    pub save: String,
    /// Heading of the list that loads.
    pub load: String,
    /// Shown on the title and end screens: how to open the list that loads.
    pub load_hint: String,
    /// Shown on the pause screen: how to open both lists.
    pub save_hint: String,
    /// The keys of the menu.
    pub menu_hint: String,
    /// A slot without a save.
    pub empty: String,
    /// The list that loads has no save at all.
    pub no_saves: String,
    /// A file that cannot be used (damaged, or of another version). Choosing it reports why.
    pub damaged: String,
    /// Asks for the second press before an older save is replaced.
    pub overwrite: String,
    /// Asks for the second press before a save is erased.
    pub erase: String,
    /// How long ago a save was made, from its age in seconds.
    pub age: fn(u64) -> String,
}

impl Default for SaveWords {
    fn default() -> Self {
        Self {
            save: "SAVE GAME".to_string(),
            load: "LOAD GAME".to_string(),
            load_hint: "L: LOAD".to_string(),
            save_hint: "S: SAVE   L: LOAD".to_string(),
            menu_hint: "UP DOWN: CHOOSE   ENTER: OK   X: ERASE   BACKSPACE: BACK".to_string(),
            empty: "EMPTY".to_string(),
            no_saves: "NO SAVES".to_string(),
            damaged: "CANNOT BE USED".to_string(),
            overwrite: "ENTER AGAIN: REPLACE THIS SAVE".to_string(),
            erase: "X AGAIN: ERASE THIS SAVE".to_string(),
            age: |seconds| match seconds {
                0..=59 => "NOW".to_string(),
                60..=3599 => format!("{} MIN AGO", seconds / 60),
                3600..=86_399 => format!("{} H AGO", seconds / 3600),
                _ => format!("{} D AGO", seconds / 86_400),
            },
        }
    }
}

/// Which list is shown.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Mode {
    Save,
    Load,
}

/// What the player asked the files to do.
#[derive(Clone, Debug, PartialEq, Eq)]
pub(crate) enum Request {
    Save(String),
    Load(String),
    Erase(String),
}

#[derive(Clone, Debug, PartialEq, Eq)]
struct Row {
    slot: String,
    /// The slot has a file (good or not).
    used: bool,
    text: String,
}

#[derive(Debug)]
pub(crate) struct SaveMenu {
    /// The slots the player can save into, with the name shown for each.
    slots: Vec<(String, String)>,
    pub(crate) words: SaveWords,
    /// Whether the run has save slots. Unknown (`false`) until the first `serve_saves`.
    pub(crate) enabled: bool,
    rows: Vec<Row>,
    cursor: usize,
    /// The first row that is shown.
    first: Cell<usize>,
    /// The first press of an overwrite or an erase.
    armed: Option<Request>,
    pub(crate) request: Option<Request>,
    /// The rows must be read again.
    pub(crate) stale: bool,
    /// The `ViewContext::saves_moved` for which the rows were read.
    pub(crate) moved: u64,
    /// Why the folder could not be listed.
    error: Option<String>,
    seen: Option<SaveNotice>,
}

impl SaveMenu {
    pub(crate) fn new(slots: &[(&str, &str)], words: SaveWords) -> Self {
        Self {
            slots: slots.iter().map(|(slot, name)| (slot.to_string(), name.to_string())).collect(),
            words,
            enabled: false,
            rows: Vec::new(),
            cursor: 0,
            first: Cell::new(0),
            armed: None,
            request: None,
            stale: false,
            moved: 0,
            error: None,
            seen: None,
        }
    }

    pub(crate) fn open(&mut self) {
        self.rows.clear();
        self.cursor = 0;
        self.first.set(0);
        self.armed = None;
        self.request = None;
        self.error = None;
        self.stale = true;
    }

    /// Takes back the first press of an overwrite or an erase. `false`: there was none.
    pub(crate) fn disarm(&mut self) -> bool {
        self.armed.take().is_some()
    }

    /// One press inside the menu. `true` when it did something.
    pub(crate) fn act(&mut self, mode: Mode, action: Action) -> bool {
        // The key of an action of another screen may be the key that answers the question here.
        if !matches!(action, Action::Up | Action::Down | Action::Confirm | Action::Erase) {
            return false;
        }
        let armed = self.armed.take();
        let Some(row) = self.rows.get(self.cursor) else { return false };
        let (request, ask) = match action {
            Action::Up | Action::Down => {
                let step = if action == Action::Up { self.rows.len() - 1 } else { 1 };
                self.cursor = (self.cursor + step) % self.rows.len();
                return true;
            }
            Action::Confirm if mode == Mode::Save => (Request::Save(row.slot.clone()), row.used),
            Action::Confirm if row.used => (Request::Load(row.slot.clone()), false),
            Action::Erase if row.used => (Request::Erase(row.slot.clone()), true),
            _ => return armed.is_some(),
        };
        if ask && armed.as_ref() != Some(&request) {
            self.armed = Some(request);
        } else {
            self.request = Some(request);
        }
        true
    }

    /// A save, load or checkpoint that happened since the last call makes the rows stale (F5 while the menu is open).
    pub(crate) fn watch(&mut self, notice: Option<&SaveNotice>) {
        if self.seen.as_ref() != notice {
            self.stale |= notice.is_some();
            self.seen = notice.cloned();
        }
    }

    /// Makes the rows from the save folder. The list that saves has the slots of the game in their
    /// order. The list that loads has every file, the newest first, then the files that cannot be used.
    /// The cursor stays on its slot.
    pub(crate) fn fill(&mut self, mode: Mode, entries: Result<Vec<SaveEntry>, String>) {
        let now = SystemTime::now().duration_since(UNIX_EPOCH).map_or(0, |d| d.as_secs());
        self.fill_at(mode, entries, now);
    }

    fn fill_at(&mut self, mode: Mode, entries: Result<Vec<SaveEntry>, String>, now: u64) {
        let at = self.rows.get(self.cursor).map(|row| row.slot.clone());
        self.stale = false;
        self.armed = None;
        self.rows.clear();
        let mut entries = match entries {
            Ok(entries) => {
                self.error = None;
                entries
            }
            Err(error) => {
                self.error = Some(error);
                return;
            }
        };
        self.rows = match mode {
            Mode::Save => {
                let find = |slot: &str| entries.iter().find(|entry| entry.slot == slot);
                self.slots.iter().map(|(slot, _)| self.row(slot, find(slot), now)).collect()
            }
            Mode::Load => {
                // The sort is stable, so files of the same second stay in name order.
                entries.sort_by_key(|entry| Reverse(entry.info.as_ref().ok().map(|info| info.saved_at)));
                entries.iter().map(|entry| self.row(&entry.slot, Some(entry), now)).collect()
            }
        };
        let last = self.rows.len().saturating_sub(1);
        self.cursor = at.and_then(|slot| self.rows.iter().position(|row| row.slot == slot)).unwrap_or(self.cursor.min(last));
    }

    fn row(&self, slot: &str, entry: Option<&SaveEntry>, now: u64) -> Row {
        let name = self.slots.iter().find(|(id, _)| id == slot).map_or(slot, |(_, name)| name);
        let text = match entry.map(|entry| &entry.info) {
            None => format!("{name}   {}", self.words.empty),
            Some(Err(_)) => format!("{name}   {}", self.words.damaged),
            Some(Ok(info)) => {
                let age = (self.words.age)(now.saturating_sub(info.saved_at));
                let label = if info.label.is_empty() { String::new() } else { format!("{}   ", info.label) };
                format!("{name}   {label}{age}")
            }
        };
        Row { slot: slot.to_string(), used: entry.is_some(), text }
    }

    /// A click on row `at`: moves the cursor there, or chooses the row that has it. `true` when it did something.
    pub(crate) fn point(&mut self, mode: Mode, at: usize) -> bool {
        if at == self.cursor {
            return self.act(mode, Action::Confirm);
        }
        let there = at < self.rows.len();
        if there {
            self.cursor = at;
            self.armed = None;
        }
        there
    }

    /// The wheel moves the cursor `rows` down. `true` when it moved.
    pub(crate) fn roll(&mut self, rows: i32) -> bool {
        let to = roll(self.cursor, rows, self.rows.len());
        if let Some(to) = to {
            self.cursor = to;
            self.armed = None;
        }
        to.is_some()
    }

    /// At most `max` rows with the cursor among them, from row [`SaveMenu::first`]: the text, and whether the cursor is on it.
    pub(crate) fn visible(&self, max: usize) -> impl Iterator<Item = (&str, bool)> {
        let max = max.max(1);
        let first = scroll(&self.first, self.cursor, self.rows.len(), max);
        self.rows.iter().enumerate().skip(first).take(max).map(|(i, row)| (row.text.as_str(), i == self.cursor))
    }

    /// The first row of the last [`SaveMenu::visible`].
    pub(crate) fn first(&self) -> usize {
        self.first.get()
    }

    /// What stands in place of the rows when there are none.
    pub(crate) fn nothing(&self) -> Option<&str> {
        match &self.error {
            Some(error) => Some(error),
            None => (self.rows.is_empty() && !self.stale).then_some(self.words.no_saves.as_str()),
        }
    }

    /// The line below the rows, what its last parts do on a click, and whether it asks for a second press.
    pub(crate) fn hint(&self) -> (&str, &'static [Action], bool) {
        match self.armed {
            Some(Request::Erase(_)) => (&self.words.erase, &[Action::Erase], true),
            Some(_) => (&self.words.overwrite, &[Action::Confirm], true),
            None => (&self.words.menu_hint, &[Action::Confirm, Action::Erase, Action::Back], false),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::save::{SaveError, SaveInfo};

    fn entry(slot: &str, label: &str, saved_at: u64) -> SaveEntry {
        let info = SaveInfo { slot: slot.into(), label: label.into(), saved_at, tick: 1, checksum: 1, game_version: 1, players: 1, tick_rate: 60 };
        SaveEntry { slot: slot.into(), info: Ok(info) }
    }

    fn broken(slot: &str) -> SaveEntry {
        SaveEntry { slot: slot.into(), info: Err(SaveError::Corrupt("cut".into())) }
    }

    fn menu() -> SaveMenu {
        SaveMenu::new(&[("a", "SLOT 1"), ("b", "SLOT 2")], SaveWords::default())
    }

    fn texts(menu: &SaveMenu) -> Vec<String> {
        menu.visible(99).map(|(text, on)| format!("{}{text}", if on { "> " } else { "" })).collect()
    }

    #[test]
    fn the_save_list_has_the_slots_of_the_game_and_the_load_list_every_file_newest_first() {
        let files = || Ok(vec![entry("b", "LEVEL 2", 1000), broken("c"), entry("quick", "", 5000), entry("zoo", "", 100)]);
        let mut menu = menu();
        menu.fill_at(Mode::Save, files(), 4600);
        assert_eq!(texts(&menu), ["> SLOT 1   EMPTY", "SLOT 2   LEVEL 2   1 H AGO"]);
        menu.open();
        menu.fill_at(Mode::Load, files(), 4600);
        // "quick" is from the future (the clock was set back): it reads as new, not as an underflow.
        assert_eq!(texts(&menu), ["> quick   NOW", "SLOT 2   LEVEL 2   1 H AGO", "zoo   1 H AGO", "c   CANNOT BE USED"]);
    }

    #[test]
    fn an_older_save_is_replaced_or_erased_only_by_a_second_press_of_the_same_key() {
        let mut menu = menu();
        menu.fill_at(Mode::Save, Ok(vec![entry("b", "", 0)]), 0);
        assert!(menu.act(Mode::Save, Action::Confirm));
        assert_eq!(menu.request.take(), Some(Request::Save("a".into())), "an empty slot is written at once");
        assert!(!menu.act(Mode::Save, Action::Erase), "nothing to erase");

        menu.act(Mode::Save, Action::Down);
        menu.act(Mode::Save, Action::Confirm);
        assert_eq!((menu.request.clone(), menu.hint().2), (None, true), "a used slot asks first");
        menu.act(Mode::Save, Action::Erase);
        assert_eq!(menu.request, None, "another key does not confirm the first question, it asks its own");
        menu.act(Mode::Save, Action::Confirm);
        assert_eq!(menu.request, None);
        menu.act(Mode::Save, Action::Confirm);
        assert_eq!(menu.request.take(), Some(Request::Save("b".into())));

        menu.act(Mode::Save, Action::Erase);
        menu.act(Mode::Save, Action::Down);
        menu.act(Mode::Save, Action::Up);
        menu.act(Mode::Save, Action::Erase);
        assert_eq!(menu.request, None, "moving away takes the first press back");
        menu.act(Mode::Save, Action::Erase);
        assert_eq!(menu.request.take(), Some(Request::Erase("b".into())));
    }

    #[test]
    fn a_new_reading_keeps_the_cursor_on_its_slot_and_takes_the_first_press_back() {
        let mut menu = menu();
        menu.fill_at(Mode::Load, Ok(vec![entry("a", "", 20), entry("b", "", 10)]), 30);
        menu.act(Mode::Load, Action::Down);
        menu.act(Mode::Load, Action::Erase);
        menu.fill_at(Mode::Load, Ok(vec![entry("a", "", 20), entry("b", "", 10), entry("quick", "", 30)]), 30);
        assert_eq!(texts(&menu)[2], "> SLOT 2   NOW");
        assert!(!menu.disarm(), "the question was about an older list");
        menu.fill_at(Mode::Load, Ok(vec![entry("a", "", 20)]), 30);
        assert_eq!(texts(&menu), ["> SLOT 1   NOW"], "the slot is gone: the last row");
        menu.fill_at(Mode::Load, Ok(Vec::new()), 30);
        assert_eq!(menu.nothing(), Some("NO SAVES"));
        assert!(!menu.act(Mode::Load, Action::Confirm) && !menu.act(Mode::Load, Action::Down), "no row to act on");
        menu.fill_at(Mode::Load, Err("no folder".into()), 30);
        assert_eq!(menu.nothing(), Some("no folder"));
    }

    #[test]
    fn a_long_list_scrolls_with_the_cursor() {
        let mut menu = menu();
        menu.fill_at(Mode::Load, Ok((0..10).map(|i| entry(&format!("s{i}"), "", 100 - i)).collect()), 100);
        for at in 0..10 {
            let shown: Vec<_> = menu.visible(3).collect();
            assert_eq!(shown.len(), 3);
            assert!(shown.iter().any(|(text, on)| *on && text.starts_with(&format!("s{at} "))), "row {at}: {shown:?}");
            menu.act(Mode::Load, Action::Down);
        }
        assert!(menu.visible(3).next().unwrap().1, "after the last row comes the first");
    }

    #[test]
    fn a_new_notice_makes_the_list_stale_once() {
        let mut menu = menu();
        let saved = SaveNotice::Saved { slot: "quick".into(), tick: 3 };
        menu.watch(Some(&saved));
        assert!(std::mem::take(&mut menu.stale));
        menu.watch(Some(&saved));
        menu.watch(None);
        assert!(!menu.stale, "the same notice, or its end, is no news");
    }
}
