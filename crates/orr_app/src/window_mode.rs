//! Window or whole screen, as the player chose it (see [`crate::App::fullscreen_key`]).
//!
//! The choice can be kept in a small text file, `window.txt`:
//!
//! ```text
//! orrery-window 1
//! fullscreen on
//! ```

use winit::keyboard::KeyCode;

use crate::player_file::{Place, PlayerFile};
use crate::save::SaveError;

const FILE: &str = "window.txt";
const WINDOW: &str = "orrery-window 1\nfullscreen off\n";
const WHOLE: &str = "orrery-window 1\nfullscreen on\n";

#[derive(Debug, Default)]
pub(crate) struct WindowMode {
    key: Option<KeyCode>,
    /// The window opens on the whole screen.
    pub(crate) fullscreen: bool,
    file: Option<PlayerFile>,
}

impl WindowMode {
    /// `fullscreen` is what the game starts with when the player chose nothing yet.
    pub(crate) fn new(key: Option<KeyCode>, fullscreen: bool) -> Self {
        Self { key, fullscreen, file: None }
    }

    pub(crate) fn is_key(&self, key: KeyCode) -> bool {
        self.key == Some(key)
    }

    /// Uses the choice in the file and writes the changes into it. Fails for a bad game id only.
    pub(crate) fn remember(&mut self, place: Place) -> Result<(), SaveError> {
        let Some(file) = PlayerFile::locate(place, FILE, "window settings")? else { return Ok(()) };
        match file.read().and_then(|text| text.map(|text| decode(&text)).transpose()) {
            Ok(Some(fullscreen)) => self.fullscreen = fullscreen,
            Ok(None) => {}
            Err(why) => eprintln!("the remembered window settings in {} are not used: {why}", file.path().display()),
        }
        self.file = Some(file);
        Ok(())
    }

    /// The player pressed the key while the window was (`now`) on the whole screen or not. Returns what it is to
    /// be. The window is asked, not this struct: the system can change it too (the green button of macOS).
    pub(crate) fn toggle(&mut self, now: bool) -> bool {
        self.fullscreen = !now;
        if let Some(file) = &self.file {
            if let Err(error) = file.write(if self.fullscreen { WHOLE } else { WINDOW }) {
                eprintln!("the window settings were not remembered in {}: {error}", file.path().display());
            }
        }
        self.fullscreen
    }
}

/// The file is used as a whole or not at all.
fn decode(text: &str) -> Result<bool, String> {
    match text {
        WHOLE => Ok(true),
        WINDOW => Ok(false),
        _ => Err(format!("this build reads only {WHOLE:?} and {WINDOW:?}")),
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
            let mut mode = WindowMode::new(Some(KeyCode::F11), default);
            mode.remember(Place::File(path.clone())).unwrap();
            mode
        };
        assert!(run(true).fullscreen && !run(false).fullscreen, "without a file the game decides");
        assert!(!path.exists(), "nothing was changed yet");

        assert!(run(false).toggle(false));
        assert!(run(false).fullscreen);
        assert!(!run(true).toggle(true));
        assert!(!run(true).fullscreen, "the player wins over the game");
        // The system took the window off the whole screen: the key brings it back.
        let mut mode = run(false);
        mode.toggle(false);
        assert!(mode.toggle(false));

        for bad in ["", "orrery-window 2\nfullscreen on\n", "orrery-window 1\nfullscreen o", "orrery-window 1\nfullscreen maybe\n"] {
            std::fs::write(&path, bad).unwrap();
            assert!(!run(false).fullscreen && run(true).fullscreen, "{bad:?}");
            assert_eq!(std::fs::read_to_string(&path).unwrap(), bad, "left alone without a change");
        }
        run(false).toggle(false);
        assert!(run(false).fullscreen, "the next change replaces the bad file");
        let _ = std::fs::remove_file(path);
    }
}
