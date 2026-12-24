//! The sound screen of [`crate::Screens`]: the volumes a player turns up, down or off.
//!
//! This file is the menu without keys or drawing. The presses are kept until `Screens::serve_sound`
//! gives them to the [`Audio`] of the run, which owns the volumes. `screens.rs` owns when the menu is shown.

use orr_audio::Bus;

use crate::audio::{Audio, SoundHandle};
use crate::clicks::roll;
use crate::screens::Action;

/// A volume that a player can set.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum Volume {
    /// Everything the run plays.
    Master,
    /// The sounds of one bus (see [`crate::App::sound_bus`]).
    Bus(Bus),
}

/// One row of the sound screen.
#[derive(Clone, Debug)]
pub struct SoundRow {
    volume: Volume,
    name: String,
    sample: Option<String>,
}

impl SoundRow {
    /// The row that sets `volume`, shown as `name`.
    pub fn new(volume: Volume, name: &str) -> Self {
        Self { volume, name: name.to_string(), sample: None }
    }

    /// Plays the registered sound `sound` (see [`crate::App::sound`]) after each change of this row, so
    /// that the player hears the new volume. Music that plays already needs none.
    pub fn sample(mut self, sound: &str) -> Self {
        self.sample = Some(sound.to_string());
        self
    }
}

/// The words of the sound screen. The defaults are ASCII capitals, like [`crate::Labels`].
#[derive(Clone, Debug)]
pub struct SoundWords {
    pub heading: String,
    /// Shown on the title, pause and end screens: how to open the sound screen.
    pub open_hint: String,
    /// The keys of the sound screen.
    pub menu_hint: String,
    /// Stands in place of the volume of a muted row.
    pub muted: String,
}

impl Default for SoundWords {
    fn default() -> Self {
        Self {
            heading: "SOUND".to_string(),
            open_hint: "V: SOUND".to_string(),
            menu_hint: "UP DOWN: CHOOSE   LEFT RIGHT: VOLUME   ENTER: MUTE   BACKSPACE: BACK".to_string(),
            muted: "OFF".to_string(),
        }
    }
}

/// What a row shows.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Level {
    pub(crate) volume: f32,
    pub(crate) muted: bool,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Change {
    Down,
    Up,
    Mute,
    /// This many tenths.
    To(u8),
}

#[derive(Debug)]
pub(crate) struct SoundMenu {
    rows: Vec<SoundRow>,
    pub(crate) words: SoundWords,
    cursor: usize,
    /// The volumes of the rows at the last `serve`. Empty until the first one: the screen does not open.
    levels: Vec<Level>,
    /// Presses that `serve` did not carry out yet: the row and the change.
    changes: Vec<(usize, Change)>,
    /// The tenths that the mouse last chose on a bar.
    pointed: u8,
    /// The master volume has no mute of its own: what to bring back after Enter took it to 0.
    master_before: f32,
    playing: Option<SoundHandle>,
}

impl SoundMenu {
    pub(crate) fn new(rows: &[SoundRow], words: SoundWords) -> Self {
        Self { rows: rows.to_vec(), words, cursor: 0, levels: Vec::new(), changes: Vec::new(), pointed: 0, master_before: 1.0, playing: None }
    }

    /// Whether there is a row to show and a view that serves the screen.
    pub(crate) fn enabled(&self) -> bool {
        !self.levels.is_empty()
    }

    pub(crate) fn open(&mut self) {
        self.cursor = 0;
    }

    /// One press inside the menu. `true` when it did something.
    pub(crate) fn act(&mut self, action: Action) -> bool {
        let len = self.rows.len();
        let change = match action {
            Action::Up => {
                self.cursor = (self.cursor + len - 1) % len;
                return true;
            }
            Action::Down => {
                self.cursor = (self.cursor + 1) % len;
                return true;
            }
            Action::Left => Change::Down,
            Action::Right => Change::Up,
            Action::Confirm => Change::Mute,
            _ => return false,
        };
        self.changes.push((self.cursor, change));
        true
    }

    /// A click on row `at`: moves the cursor there, or turns the row that has it on or off. `true` when it did something.
    pub(crate) fn point(&mut self, at: usize) -> bool {
        if at == self.cursor {
            return self.act(Action::Confirm);
        }
        let there = at < self.rows.len();
        if there {
            self.cursor = at;
        }
        there
    }

    /// The wheel moves the cursor `rows` down. `true` when it moved.
    pub(crate) fn roll(&mut self, rows: i32) -> bool {
        let to = roll(self.cursor, rows, self.rows.len());
        if let Some(to) = to {
            self.cursor = to;
        }
        to.is_some()
    }

    /// A click on the bar of row `at`, `along` (0 to 1) of its length from the left: the nearest tenth.
    pub(crate) fn point_bar(&mut self, at: usize, along: f32) -> bool {
        let there = at < self.rows.len();
        if there {
            self.cursor = at;
            self.pointed = tenths(along);
            self.changes.push((at, Change::To(self.pointed)));
        }
        there
    }

    /// The mouse pulls the bar that it clicked to `along`. Within one tenth nothing changes, and no sample plays.
    pub(crate) fn pull_bar(&mut self, at: usize, along: f32) -> bool {
        tenths(along) != self.pointed && self.point_bar(at, along)
    }

    /// Gives the presses to `audio` and reads the volumes back. The game may have changed them too.
    pub(crate) fn serve(&mut self, audio: &mut Audio) {
        for (at, change) in std::mem::take(&mut self.changes) {
            let volume = self.rows[at].volume;
            let level = level_of(volume, audio);
            match (volume, change) {
                (Volume::Master, Change::Mute) if level.volume > 0.0 => {
                    self.master_before = level.volume;
                    audio.set_master_volume(0.0);
                }
                (Volume::Master, Change::Mute) => audio.set_master_volume(self.master_before),
                (Volume::Master, _) => audio.set_master_volume(step(level.volume, change)),
                (Volume::Bus(bus), Change::Mute) => audio.set_bus_muted(bus, !level.muted),
                (Volume::Bus(bus), _) => {
                    audio.set_bus_volume(bus, step(level.volume, change));
                    // Louder means "let me hear it". Quieter must not bring a muted bus back.
                    if matches!(change, Change::Up | Change::To(1..)) {
                        audio.set_bus_muted(bus, false);
                    }
                }
            }
            if let Some(sample) = &self.rows[at].sample {
                if let Some(before) = self.playing.take() {
                    audio.stop(before);
                }
                self.playing = audio.play_named(sample);
            }
        }
        self.levels = self.rows.iter().map(|row| level_of(row.volume, audio)).collect();
    }

    /// The rows from the first: the name, the volume, and whether the cursor is on it.
    pub(crate) fn rows(&self) -> impl Iterator<Item = (&str, Level, bool)> {
        self.rows.iter().zip(&self.levels).enumerate().map(|(i, (row, level))| (row.name.as_str(), *level, i == self.cursor))
    }
}

fn level_of(volume: Volume, audio: &Audio) -> Level {
    match volume {
        Volume::Master => Level { volume: audio.master_volume(), muted: false },
        Volume::Bus(bus) => Level { volume: audio.bus_volume(bus), muted: audio.is_bus_muted(bus) },
    }
}

/// The tenth that was asked for, or the next one below or above `volume`, so that a volume between two tenths lands on one.
fn step(volume: f32, change: Change) -> f32 {
    if let Change::To(tenths) = change {
        return f32::from(tenths) / 10.0;
    }
    const SLACK: f32 = 0.001; // 0.7 * 10 is not exactly 7
    let tenths = volume * 10.0;
    let next = if change == Change::Up { (tenths + SLACK).floor() + 1.0 } else { (tenths - SLACK).ceil() - 1.0 };
    next.clamp(0.0, 10.0) / 10.0
}

fn tenths(along: f32) -> u8 {
    (along * 10.0).round().clamp(0.0, 10.0) as u8
}

#[cfg(test)]
mod tests {
    use super::*;

    const ROWS: [Volume; 2] = [Volume::Master, Volume::Bus(Bus::Music)];

    fn menu() -> (SoundMenu, Audio) {
        let (mut menu, mut audio) = (SoundMenu::new(&ROWS.map(|v| SoundRow::new(v, "X")), SoundWords::default()), Audio::default());
        assert!(!menu.enabled(), "no view serves it yet");
        menu.serve(&mut audio);
        assert!(menu.enabled());
        (menu, audio)
    }

    fn press(menu: &mut SoundMenu, audio: &mut Audio, action: Action) {
        assert!(menu.act(action));
        menu.serve(audio);
    }

    #[test]
    fn ten_presses_walk_the_whole_range_and_stop_at_its_ends() {
        let (mut menu, mut audio) = menu();
        for want in (0..10).rev().chain([0]) {
            press(&mut menu, &mut audio, Action::Left);
            assert_eq!(audio.master_volume(), want as f32 / 10.0);
        }
        for want in (1..=10).chain([10]) {
            press(&mut menu, &mut audio, Action::Right);
            assert_eq!(audio.master_volume(), want as f32 / 10.0);
        }
        audio.set_master_volume(0.55);
        press(&mut menu, &mut audio, Action::Right);
        assert_eq!(audio.master_volume(), 0.6, "a volume between two steps lands on the next one");
        audio.set_master_volume(0.55);
        press(&mut menu, &mut audio, Action::Left);
        assert_eq!(audio.master_volume(), 0.5);
        assert_eq!(audio.bus_volume(Bus::Music), 1.0, "the other row did not move");
    }

    #[test]
    fn enter_mutes_a_bus_and_louder_brings_it_back() {
        let (mut menu, mut audio) = menu();
        audio.set_bus_volume(Bus::Music, 0.5);
        press(&mut menu, &mut audio, Action::Down);
        press(&mut menu, &mut audio, Action::Confirm);
        assert!(audio.is_bus_muted(Bus::Music));
        assert_eq!(menu.rows().nth(1).unwrap(), ("X", Level { volume: 0.5, muted: true }, true));
        press(&mut menu, &mut audio, Action::Left);
        assert!(audio.is_bus_muted(Bus::Music), "quieter stays silent");
        press(&mut menu, &mut audio, Action::Right);
        assert_eq!((audio.is_bus_muted(Bus::Music), audio.bus_volume(Bus::Music)), (false, 0.5));
        assert!(!audio.is_bus_muted(Bus::Effects) && audio.master_volume() == 1.0);
    }

    #[test]
    fn enter_on_the_master_row_silences_everything_and_restores_the_volume() {
        let (mut menu, mut audio) = menu();
        audio.set_master_volume(0.3);
        press(&mut menu, &mut audio, Action::Confirm);
        assert_eq!(audio.master_volume(), 0.0);
        press(&mut menu, &mut audio, Action::Confirm);
        assert_eq!(audio.master_volume(), 0.3);

        // A run that starts at 0 (a remembered volume) has nothing to restore: full volume.
        let (mut menu, mut audio) = self::menu();
        audio.set_master_volume(0.0);
        press(&mut menu, &mut audio, Action::Confirm);
        assert_eq!(audio.master_volume(), 1.0);
    }

    #[test]
    fn a_pulled_bar_changes_only_from_one_tenth_to_the_next() {
        let (mut menu, _) = menu();
        menu.point_bar(1, 0.5);
        let pulled = [0.51, 0.54, 0.56, 0.6, 1.0, 1.0, 0.5].map(|along| menu.pull_bar(1, along));
        assert_eq!(pulled, [false, false, true, false, true, false, true]);
        assert_eq!(menu.changes, [5, 6, 10, 5].map(|tenths| (1, Change::To(tenths))));
    }

    #[test]
    fn presses_between_two_frames_all_count_and_a_change_by_the_game_shows() {
        let (mut menu, mut audio) = menu();
        menu.act(Action::Left);
        menu.act(Action::Left);
        menu.act(Action::Down);
        menu.act(Action::Left);
        menu.serve(&mut audio);
        assert_eq!((audio.master_volume(), audio.bus_volume(Bus::Music)), (0.8, 0.9));
        audio.set_bus_volume(Bus::Music, 0.2);
        menu.serve(&mut audio);
        assert_eq!(menu.rows().map(|(_, level, _)| level.volume).collect::<Vec<_>>(), [0.8, 0.2]);
        assert!(!menu.act(Action::Erase) && !menu.act(Action::Restart));
    }
}
