//! Window or whole screen, as the player chose it (see [`crate::App::fullscreen_key`]), and the size of the window.
//!
//! The choice can be kept in a small text file, `window.txt`. The last two lines are there only after the player
//! resized or maximized the window:
//!
//! ```text
//! orrery-window 1
//! fullscreen on
//! size 1280x720
//! maximized on
//! ```

use std::time::{Duration, Instant};

use winit::keyboard::KeyCode;

use crate::player_file::{Place, PlayerFile};
use crate::save::SaveError;

const FILE: &str = "window.txt";
const HEAD: &str = "orrery-window 1";
/// How long the size must stay the same before it counts. The border can still be moving, and the system can
/// report a new size a moment before it says that the window is maximized.
const SETTLE: Duration = Duration::from_millis(300);
/// A window outside these sizes (in logical pixels) is not remembered.
const MIN: (u32, u32) = (160, 120);
const MAX: (u32, u32) = (16384, 16384);

/// What the file holds. Sizes are in logical pixels, so another display scale keeps the apparent size.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Choice {
    fullscreen: bool,
    /// The size while not maximized and not on the whole screen; `None` until the player changed it.
    size: Option<(u32, u32)>,
    maximized: bool,
}

#[derive(Debug, Default)]
pub(crate) struct WindowMode {
    key: Option<KeyCode>,
    choice: Choice,
    file: Option<PlayerFile>,
    /// The run was given a size (`--size`): the remembered one is neither used nor changed.
    fixed_size: bool,
    /// When the size changed last, until it settled.
    resized: Option<Instant>,
    /// The last settled size. The first one of a run is what the system made of the size that was asked for,
    /// not a choice of the player.
    seen: Option<(u32, u32)>,
}

impl WindowMode {
    /// `fullscreen` is what the game starts with when the player chose nothing yet.
    pub(crate) fn new(key: Option<KeyCode>, fullscreen: bool, fixed_size: bool) -> Self {
        Self { key, choice: Choice { fullscreen, ..Choice::default() }, fixed_size, ..Self::default() }
    }

    pub(crate) fn is_key(&self, key: KeyCode) -> bool {
        self.key == Some(key)
    }

    /// The window opens on the whole screen.
    pub(crate) fn fullscreen(&self) -> bool {
        self.choice.fullscreen
    }

    /// The window opens maximized.
    pub(crate) fn maximized(&self) -> bool {
        self.choice.maximized && !self.fixed_size
    }

    /// The remembered size to open with, not larger than the `screen` (a smaller one than last time).
    pub(crate) fn size(&self, screen: Option<(u32, u32)>) -> Option<(u32, u32)> {
        let (w, h) = self.choice.size.filter(|_| !self.fixed_size)?;
        Some(screen.map_or((w, h), |(sw, sh)| (w.min(sw).max(MIN.0), h.min(sh).max(MIN.1))))
    }

    /// Uses the choice in the file and writes the changes into it. Fails for a bad game id only.
    pub(crate) fn remember(&mut self, place: Place) -> Result<(), SaveError> {
        let Some(file) = PlayerFile::locate(place, FILE, "window settings")? else { return Ok(()) };
        match file.read().and_then(|text| text.map(|text| decode(&text)).transpose()) {
            Ok(Some(choice)) => self.choice = choice,
            Ok(None) => {}
            Err(why) => eprintln!("the remembered window settings in {} are not used: {why}", file.path().display()),
        }
        self.file = Some(file);
        Ok(())
    }

    /// The player pressed the key while the window was (`now`) on the whole screen or not. Returns what it is to
    /// be. The window is asked, not this struct: the system can change it too (the green button of macOS).
    pub(crate) fn toggle(&mut self, now: bool) -> bool {
        self.choice.fullscreen = !now;
        self.write();
        self.choice.fullscreen
    }

    /// The window opened or its size changed.
    pub(crate) fn resized(&mut self, now: Instant) {
        if self.file.is_some() && !self.fixed_size {
            self.resized = Some(now);
        }
    }

    /// `true` once after each change, when the size stayed the same for a moment: time to call [`Self::settled`].
    pub(crate) fn has_settled(&mut self, now: Instant) -> bool {
        self.resized.take_if(|at| now.saturating_duration_since(*at) >= SETTLE).is_some()
    }

    /// The window, which is not on the whole screen and not minimized, has this size in logical pixels now.
    pub(crate) fn settled(&mut self, size: (u32, u32), maximized: bool) {
        let before = self.choice;
        self.choice.maximized = maximized;
        let fits = (MIN.0..=MAX.0).contains(&size.0) && (MIN.1..=MAX.1).contains(&size.1);
        // A maximized window goes back to the size it had before, so that one stays remembered.
        if !maximized && fits && self.seen.replace(size).is_some_and(|seen| seen != size) {
            self.choice.size = Some(size);
        }
        if self.choice != before {
            self.write();
        }
    }

    fn write(&self) {
        if let Some(file) = &self.file {
            if let Err(error) = file.write(&encode(&self.choice)) {
                eprintln!("the window settings were not remembered in {}: {error}", file.path().display());
            }
        }
    }
}

fn encode(choice: &Choice) -> String {
    let mut text = format!("{HEAD}\nfullscreen {}\n", if choice.fullscreen { "on" } else { "off" });
    if let Some((w, h)) = choice.size {
        text += &format!("size {w}x{h}\n");
    }
    if choice.maximized {
        text += "maximized on\n";
    }
    text
}

/// The file is used as a whole or not at all: only a text that [`encode`] writes is good.
fn decode(text: &str) -> Result<Choice, String> {
    let mut choice = Choice::default();
    for line in text.lines().skip(1) {
        match line.split_once(' ') {
            Some(("fullscreen", value)) => choice.fullscreen = value == "on",
            Some(("maximized", value)) => choice.maximized = value == "on",
            Some(("size", value)) => {
                choice.size = value
                    .split_once('x')
                    .and_then(|(w, h)| Some((w.parse().ok()?, h.parse().ok()?)))
                    .filter(|(w, h)| (MIN.0..=MAX.0).contains(w) && (MIN.1..=MAX.1).contains(h));
            }
            _ => {}
        }
    }
    if encode(&choice) == text {
        Ok(choice)
    } else {
        Err(format!("it is not a {HEAD:?} file as this build writes it"))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_choice_is_there_in_the_next_run_and_a_bad_file_is_not_used() {
        let path = std::env::temp_dir().join(format!("orr_app_window_{}", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let run = |default| {
            let mut mode = WindowMode::new(Some(KeyCode::F11), default, false);
            mode.remember(Place::File(path.clone())).unwrap();
            mode
        };
        assert!(run(true).fullscreen() && !run(false).fullscreen(), "without a file the game decides");
        assert!(!path.exists(), "nothing was changed yet");

        assert!(run(false).toggle(false));
        assert!(run(false).fullscreen());
        assert!(!run(true).toggle(true));
        assert!(!run(true).fullscreen(), "the player wins over the game");
        // The system took the window off the whole screen: the key brings it back.
        let mut mode = run(false);
        mode.toggle(false);
        assert!(mode.toggle(false));

        for bad in ["", "orrery-window 2\nfullscreen on\n", "orrery-window 1\nfullscreen o", "orrery-window 1\nfullscreen maybe\n", "orrery-window 1\nfullscreen on\nsize 9x9\n", "orrery-window 1\nfullscreen on\nsize 800\n", "orrery-window 1\nfullscreen on\nmaximized off\n"] {
            std::fs::write(&path, bad).unwrap();
            assert!(!run(false).fullscreen() && run(true).fullscreen(), "{bad:?}");
            assert_eq!(std::fs::read_to_string(&path).unwrap(), bad, "left alone without a change");
        }
        run(false).toggle(false);
        assert!(run(false).fullscreen(), "the next change replaces the bad file");
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn a_window_that_the_player_resized_opens_the_same_way_again() {
        let path = std::env::temp_dir().join(format!("orr_app_window_size_{}", std::process::id()));
        let _ = std::fs::remove_file(&path);
        let run = |fixed_size| {
            let mut mode = WindowMode::new(Some(KeyCode::F11), false, fixed_size);
            mode.remember(Place::File(path.clone())).unwrap();
            mode
        };
        let mut mode = run(false);
        assert_eq!(mode.size(None), None, "the game decides");
        mode.settled((900, 860), false);
        assert!(!path.exists(), "a size that the system made is not a choice");
        mode.settled((1200, 700), false);
        assert_eq!(run(false).size(None), Some((1200, 700)));
        assert_eq!(run(false).size(Some((1000, 1000))), Some((1000, 700)), "a smaller screen");

        // Maximized: the size to go back to stays.
        mode.settled((1920, 1050), true);
        assert!(run(false).maximized());
        assert_eq!(run(false).size(None), Some((1200, 700)));
        mode.toggle(false);
        let next = run(false);
        assert!(next.fullscreen() && next.maximized() && next.size(None) == Some((1200, 700)), "the key keeps the size");
        mode.toggle(true);
        mode.settled((1200, 700), false);
        assert!(!run(false).maximized());

        // Back on a smaller screen: what fits there does not replace the size, a choice made there does.
        let mut mode = run(false);
        mode.settled((1000, 700), false);
        assert_eq!(run(false).size(None), Some((1200, 700)));
        mode.settled((20, 20), false);
        assert_eq!(run(false).size(None), Some((1200, 700)), "too small to be useful");
        mode.settled((800, 600), false);
        assert_eq!(run(false).size(None), Some((800, 600)));

        // `--size` wins for this run and leaves the file alone.
        let mut fixed = run(true);
        assert!(fixed.size(None).is_none() && !fixed.maximized());
        fixed.resized(Instant::now());
        assert!(fixed.resized.is_none());
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn a_size_counts_once_and_only_after_it_stopped_changing() {
        let mut mode = WindowMode::new(None, false, false);
        mode.file = PlayerFile::locate(Place::File("never_written".into()), FILE, "").unwrap();
        let start = Instant::now();
        assert!(!mode.has_settled(start + SETTLE), "nothing changed");
        mode.resized(start);
        mode.resized(start + SETTLE / 2);
        assert!(!mode.has_settled(start + SETTLE));
        assert!(mode.has_settled(start + SETTLE * 2));
        assert!(!mode.has_settled(start + SETTLE * 3));
    }
}
