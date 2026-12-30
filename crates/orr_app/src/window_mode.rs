//! Window or whole screen, as the player chose it (see [`crate::App::fullscreen_key`]), the size of the window, the
//! quality of the pictures (see [`crate::App::quality_key`]), vertical sync and the frame limit.
//!
//! The choice can be kept in a small text file, `window.txt`. The last five lines are there only after the player
//! resized or maximized the window, chose a quality or a frame limit or turned vertical sync off:
//!
//! ```text
//! orrery-window 1
//! fullscreen on
//! size 1280x720
//! maximized on
//! quality low
//! vsync off
//! fps 60
//! ```

use std::time::{Duration, Instant};

use winit::keyboard::KeyCode;

use crate::frame_limit::FrameLimit;
use crate::player_file::{Place, PlayerFile};
use crate::quality::Quality;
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
    /// `None` until the player chose one.
    quality: Option<Quality>,
    /// The pictures do not wait for the display.
    no_vsync: bool,
    limit: FrameLimit,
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
    quality_key: Option<KeyCode>,
    /// What the game starts with when the player chose nothing yet.
    game_quality: Quality,
    /// The run was given a quality (`--quality`), or the player changed that one in this run.
    fixed_quality: Option<Quality>,
    /// Like `fixed_quality`, for `--no-vsync`.
    fixed_vsync: Option<bool>,
    /// Like `fixed_quality`, for `--fps-limit`.
    fixed_limit: Option<FrameLimit>,
}

impl WindowMode {
    /// `fullscreen` is what the game starts with when the player chose nothing yet.
    pub(crate) fn new(key: Option<KeyCode>, fullscreen: bool, fixed_size: bool) -> Self {
        Self { key, choice: Choice { fullscreen, ..Choice::default() }, fixed_size, ..Self::default() }
    }

    /// `game`: the quality to start with when the player chose nothing yet. `fixed`: the one of `--quality`.
    pub(crate) fn with_quality(mut self, key: Option<KeyCode>, game: Quality, fixed: Option<Quality>) -> Self {
        (self.quality_key, self.game_quality, self.fixed_quality) = (key, game, fixed);
        self
    }

    /// `fixed`: what the command line says, if it does.
    pub(crate) fn with_vsync(mut self, fixed: Option<bool>) -> Self {
        self.fixed_vsync = fixed;
        self
    }

    pub(crate) fn vsync(&self) -> bool {
        self.fixed_vsync.unwrap_or(!self.choice.no_vsync)
    }

    /// The player wants the pictures to wait for the display, or not.
    pub(crate) fn choose_vsync(&mut self, on: bool) {
        if self.fixed_vsync.is_some() {
            self.fixed_vsync = Some(on);
        } else {
            self.choice.no_vsync = !on;
            self.write();
        }
    }

    /// `fixed`: what the command line says, if it does.
    pub(crate) fn with_limit(mut self, fixed: Option<FrameLimit>) -> Self {
        self.fixed_limit = fixed;
        self
    }

    pub(crate) fn limit(&self) -> FrameLimit {
        self.fixed_limit.unwrap_or(self.choice.limit)
    }

    /// The player wants at most so many pictures in a second.
    pub(crate) fn choose_limit(&mut self, limit: FrameLimit) {
        if self.fixed_limit.is_some() {
            self.fixed_limit = Some(limit);
        } else {
            self.choice.limit = limit;
            self.write();
        }
    }

    pub(crate) fn is_quality_key(&self, key: KeyCode) -> bool {
        self.quality_key == Some(key)
    }

    pub(crate) fn quality(&self) -> Quality {
        self.fixed_quality.or(self.choice.quality).unwrap_or(self.game_quality)
    }

    /// The player chose this quality.
    pub(crate) fn choose_quality(&mut self, quality: Quality) {
        if self.fixed_quality.is_some() {
            self.fixed_quality = Some(quality);
        } else {
            self.choice.quality = Some(quality);
            self.write();
        }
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

    /// The player chose the whole screen or the window.
    pub(crate) fn choose_fullscreen(&mut self, fullscreen: bool) {
        self.choice.fullscreen = fullscreen;
        self.write();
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
    if let Some(quality) = choice.quality {
        text += &format!("quality {}\n", quality.name());
    }
    if choice.no_vsync {
        text += "vsync off\n";
    }
    if let Some(fps) = choice.limit.fps() {
        text += &format!("fps {fps}\n");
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
            Some(("quality", value)) => choice.quality = Quality::from_name(value),
            Some(("vsync", value)) => choice.no_vsync = value == "off",
            Some(("fps", value)) => choice.limit = FrameLimit::new(value.parse().ok()),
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

        run(false).choose_fullscreen(true);
        assert!(run(false).fullscreen());
        run(true).choose_fullscreen(false);
        assert!(!run(true).fullscreen(), "the player wins over the game");

        for bad in ["", "orrery-window 2\nfullscreen on\n", "orrery-window 1\nfullscreen o", "orrery-window 1\nfullscreen maybe\n", "orrery-window 1\nfullscreen on\nsize 9x9\n", "orrery-window 1\nfullscreen on\nsize 800\n", "orrery-window 1\nfullscreen on\nmaximized off\n"] {
            std::fs::write(&path, bad).unwrap();
            assert!(!run(false).fullscreen() && run(true).fullscreen(), "{bad:?}");
            assert_eq!(std::fs::read_to_string(&path).unwrap(), bad, "left alone without a change");
        }
        run(false).choose_fullscreen(true);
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
        mode.choose_fullscreen(true);
        let next = run(false);
        assert!(next.fullscreen() && next.maximized() && next.size(None) == Some((1200, 700)), "the key keeps the size");
        mode.choose_fullscreen(false);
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
    fn the_quality_of_the_player_is_kept_beside_the_window_and_one_of_the_command_line_is_not() {
        let path = std::env::temp_dir().join(format!("orr_app_window_quality_{}", std::process::id()));
        std::fs::write(&path, "orrery-window 1\nfullscreen off\nsize 1200x700\n").unwrap();
        let run = |game, fixed| {
            let mut mode = WindowMode::new(None, false, false).with_quality(Some(KeyCode::F10), game, fixed);
            mode.remember(Place::File(path.clone())).unwrap();
            mode
        };
        assert_eq!(run(Quality::Medium, None).quality(), Quality::Medium, "a file of an older build: the game decides");
        run(Quality::Medium, None).choose_quality(Quality::Low);
        let next = run(Quality::High, None);
        assert_eq!((next.quality(), next.size(None)), (Quality::Low, Some((1200, 700))));

        let mut fixed = run(Quality::High, Some(Quality::High));
        assert_eq!(fixed.quality(), Quality::High);
        fixed.choose_quality(Quality::Medium);
        assert_eq!(fixed.quality(), Quality::Medium);
        fixed.choose_fullscreen(true);
        assert_eq!(run(Quality::High, None).quality(), Quality::Low, "the choice of the player stays");

        std::fs::write(&path, "orrery-window 1\nfullscreen on\nquality best\n").unwrap();
        let bad = run(Quality::High, None);
        assert_eq!((bad.quality(), bad.fullscreen()), (Quality::High, false), "a file is used as a whole or not at all");
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn vsync_stays_as_the_player_left_it_and_the_command_line_changes_one_run() {
        let path = std::env::temp_dir().join(format!("orr_app_window_vsync_{}", std::process::id()));
        std::fs::write(&path, "orrery-window 1\nfullscreen off\nquality low\n").unwrap();
        let run = |fixed| {
            let mut mode = WindowMode::new(None, false, false).with_vsync(fixed);
            mode.remember(Place::File(path.clone())).unwrap();
            mode
        };
        assert!(run(None).vsync(), "on until the player turns it off");
        run(None).choose_vsync(false);
        assert_eq!((run(None).vsync(), run(None).quality()), (false, Quality::Low));
        run(None).choose_vsync(true);
        assert!(run(None).vsync());
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "orrery-window 1\nfullscreen off\nquality low\n");

        let mut fixed = run(Some(false));
        assert!(!fixed.vsync());
        fixed.choose_vsync(true);
        assert!(fixed.vsync());
        fixed.choose_vsync(false);
        fixed.choose_fullscreen(true);
        assert!(run(None).vsync() && run(None).fullscreen(), "the choice of the player stays");

        std::fs::write(&path, "orrery-window 1\nfullscreen on\nvsync on\n").unwrap();
        assert!(!run(None).fullscreen(), "not a text that this build writes");
        let _ = std::fs::remove_file(path);
    }

    #[test]
    fn the_frame_limit_stays_as_the_player_left_it_and_the_command_line_changes_one_run() {
        let path = std::env::temp_dir().join(format!("orr_app_window_fps_{}", std::process::id()));
        std::fs::write(&path, "orrery-window 1\nfullscreen off\nvsync off\n").unwrap();
        let run = |fixed| {
            let mut mode = WindowMode::new(None, false, false).with_limit(fixed);
            mode.remember(Place::File(path.clone())).unwrap();
            mode
        };
        let (none, sixty) = (FrameLimit::NONE, FrameLimit::new(Some(60)));
        assert_eq!(run(None).limit(), none, "a file of an older build");
        run(None).choose_limit(sixty);
        assert_eq!((run(None).limit(), run(None).vsync()), (sixty, false));

        let mut fixed = run(Some(none));
        assert_eq!(fixed.limit(), none);
        fixed.choose_limit(FrameLimit::new(Some(30)));
        assert_eq!(fixed.limit(), FrameLimit::new(Some(30)));
        fixed.choose_fullscreen(true);
        assert_eq!((run(None).limit(), run(None).fullscreen()), (sixty, true), "the choice of the player stays");

        run(None).choose_limit(none);
        assert_eq!(std::fs::read_to_string(&path).unwrap(), "orrery-window 1\nfullscreen on\nvsync off\n");
        for bad in ["5", "060", "off", "99999"] {
            std::fs::write(&path, format!("orrery-window 1\nfullscreen on\nfps {bad}\n")).unwrap();
            assert_eq!((run(None).limit(), run(None).fullscreen()), (none, false), "{bad}");
        }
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
