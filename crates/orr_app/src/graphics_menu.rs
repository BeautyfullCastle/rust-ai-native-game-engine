//! The graphics screen of [`crate::Screens`]: window or whole screen, vertical sync, the frame
//! limit, and the quality of the 3D pictures.
//!
//! This file is the menu without keys or drawing. The presses are kept until `Screens::serve_graphics` gives them
//! to the views of the run, and [`crate::App`] carries them out. `screens.rs` owns when the menu is shown.

use std::borrow::Cow;

use crate::clicks::roll;
use crate::frame_limit::FrameLimit;
use crate::quality::Quality;
use crate::screens::Action;
use crate::views::Picture;

/// The words of the graphics screen. The defaults are ASCII capitals, like [`crate::Labels`].
#[derive(Clone, Debug)]
pub struct GraphicsWords {
    pub heading: String,
    /// Shown on the title, pause and end screens: how to open the graphics screen.
    pub open_hint: String,
    /// The keys of the graphics screen.
    pub menu_hint: String,
    /// The row that switches between the window and the whole screen.
    pub fullscreen: String,
    /// The row that waits for the display or not (see [`ViewContext::set_vsync`](crate::ViewContext::set_vsync)).
    /// Shown only where the system can do without.
    pub vsync: String,
    /// The row of the most pictures in a second (see [`ViewContext::set_fps_limit`](crate::ViewContext::set_fps_limit)).
    /// Without a limit it shows `off`.
    pub fps_limit: String,
    pub on: String,
    pub off: String,
    /// The row of the quality. Only a 3D game shows it.
    pub quality: String,
    pub low: String,
    pub medium: String,
    pub high: String,
}

impl Default for GraphicsWords {
    fn default() -> Self {
        Self {
            heading: "GRAPHICS".to_string(),
            open_hint: "G: GRAPHICS".to_string(),
            menu_hint: "UP DOWN: CHOOSE   LEFT RIGHT: CHANGE   BACKSPACE: BACK".to_string(),
            fullscreen: "FULL SCREEN".to_string(),
            vsync: "VSYNC".to_string(),
            fps_limit: "FPS LIMIT".to_string(),
            on: "ON".to_string(),
            off: "OFF".to_string(),
            quality: "QUALITY".to_string(),
            low: "LOW".to_string(),
            medium: "MEDIUM".to_string(),
            high: "HIGH".to_string(),
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum Row {
    Fullscreen(bool),
    Vsync(bool),
    Limit(FrameLimit),
    Quality(Quality),
}

#[derive(Debug)]
pub(crate) struct GraphicsMenu {
    pub(crate) words: GraphicsWords,
    cursor: usize,
    /// What the rows show. Without a setting there is no row for it, and without any the screen does not open.
    shown: Picture,
    /// What the player changed since the last `serve`.
    asked: Picture,
}

impl GraphicsMenu {
    pub(crate) fn new(words: GraphicsWords) -> Self {
        Self { words, cursor: 0, shown: Picture::default(), asked: Picture::default() }
    }

    fn list(&self) -> Vec<Row> {
        let Picture { fullscreen, vsync, limit, quality } = self.shown;
        [fullscreen.map(Row::Fullscreen), vsync.map(Row::Vsync), limit.map(Row::Limit), quality.map(Row::Quality)].into_iter().flatten().collect()
    }

    /// Whether there is a row to show and a view that serves the screen.
    pub(crate) fn enabled(&self) -> bool {
        self.shown != Picture::default()
    }

    pub(crate) fn open(&mut self) {
        self.cursor = 0;
    }

    /// One press inside the menu. `true` when it did something.
    pub(crate) fn act(&mut self, action: Action) -> bool {
        let rows = self.list();
        let Some(row) = rows.get(self.cursor) else { return false };
        match (*row, action) {
            (_, Action::Up) => self.cursor = (self.cursor + rows.len() - 1) % rows.len(),
            (_, Action::Down) => self.cursor = (self.cursor + 1) % rows.len(),
            (Row::Fullscreen(on), Action::Left | Action::Right | Action::Confirm) => {
                (self.shown.fullscreen, self.asked.fullscreen) = (Some(!on), Some(!on));
            }
            (Row::Vsync(on), Action::Left | Action::Right | Action::Confirm) => {
                (self.shown.vsync, self.asked.vsync) = (Some(!on), Some(!on));
            }
            (Row::Limit(limit), Action::Left | Action::Right | Action::Confirm) => {
                let to = match action {
                    Action::Left => limit.lower(),
                    Action::Right => limit.higher(),
                    _ => limit.next(),
                };
                (self.shown.limit, self.asked.limit) = (Some(to), Some(to));
            }
            (Row::Quality(quality), Action::Left | Action::Right | Action::Confirm) => {
                let to = match action {
                    Action::Left => quality.lower(),
                    Action::Right => quality.higher(),
                    _ => quality.next(),
                };
                (self.shown.quality, self.asked.quality) = (Some(to), Some(to));
            }
            _ => return false,
        }
        true
    }

    /// A click on row `at`: moves the cursor there, or changes the row that has it. `true` when it did something.
    pub(crate) fn point(&mut self, at: usize) -> bool {
        if at == self.cursor {
            return self.act(Action::Confirm);
        }
        let there = at < self.list().len();
        if there {
            self.cursor = at;
        }
        there
    }

    /// The wheel moves the cursor `rows` down. `true` when it moved.
    pub(crate) fn roll(&mut self, rows: i32) -> bool {
        let to = roll(self.cursor, rows, self.list().len());
        if let Some(to) = to {
            self.cursor = to;
        }
        to.is_some()
    }

    /// Shows how the pictures are `now`, which a key or the system can change too, and returns what the player asked for.
    pub(crate) fn serve(&mut self, now: Picture) -> Picture {
        let asked = std::mem::take(&mut self.asked);
        self.shown = asked.over(now);
        asked
    }

    /// The rows from the first: the name, the value, and whether the cursor is on it.
    pub(crate) fn rows(&self) -> impl Iterator<Item = (&str, Cow<'_, str>, bool)> {
        let words = &self.words;
        let on_or_off = move |on| Cow::from(if on { &words.on } else { &words.off });
        self.list().into_iter().enumerate().map(move |(i, row)| {
            let (name, value) = match row {
                Row::Limit(limit) => (&words.fps_limit, limit.fps().map_or(Cow::from(&words.off), |fps| fps.to_string().into())),
                Row::Fullscreen(on) => (&words.fullscreen, on_or_off(on)),
                Row::Vsync(on) => (&words.vsync, on_or_off(on)),
                Row::Quality(Quality::Low) => (&words.quality, Cow::from(&words.low)),
                Row::Quality(Quality::Medium) => (&words.quality, Cow::from(&words.medium)),
                Row::Quality(Quality::High) => (&words.quality, Cow::from(&words.high)),
            };
            (name.as_str(), value, i == self.cursor)
        })
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const NOW: Picture = Picture { fullscreen: Some(false), quality: Some(Quality::High), vsync: None, limit: None };

    fn menu(now: Picture) -> GraphicsMenu {
        let mut menu = GraphicsMenu::new(GraphicsWords::default());
        assert!(!menu.enabled(), "no view serves it yet");
        assert_eq!(menu.serve(now), Picture::default());
        menu
    }

    fn values(menu: &GraphicsMenu) -> Vec<Cow<'_, str>> {
        menu.rows().map(|(_, value, _)| value).collect()
    }

    #[test]
    fn the_arrows_stop_at_the_ends_of_the_quality_and_enter_goes_around() {
        let mut menu = menu(NOW);
        menu.act(Action::Down);
        for (action, value) in [
            (Action::Right, "HIGH"),
            (Action::Left, "MEDIUM"),
            (Action::Left, "LOW"),
            (Action::Left, "LOW"),
            (Action::Right, "MEDIUM"),
            (Action::Confirm, "LOW"),
            (Action::Confirm, "HIGH"),
        ] {
            assert!(menu.act(action));
            assert_eq!(values(&menu), ["OFF", value], "{action:?}");
        }
        assert!(!menu.act(Action::Erase) && !menu.act(Action::Restart));
    }

    #[test]
    fn a_change_is_asked_for_once_and_the_rows_follow_the_window() {
        let mut menu = menu(NOW);
        menu.act(Action::Confirm);
        let asked = menu.serve(NOW);
        assert_eq!(asked, Picture { fullscreen: Some(true), ..Picture::default() }, "only what the player changed");
        assert_eq!(values(&menu), ["ON", "HIGH"], "not a frame of the old value");
        assert_eq!(menu.serve(NOW), Picture::default());
        assert_eq!(values(&menu), ["OFF", "HIGH"], "the system refused it, or a key changed it back");
    }

    #[test]
    fn the_vsync_row_is_there_only_where_the_system_can_do_without() {
        let mut menu = menu(Picture { vsync: Some(true), ..NOW });
        assert_eq!(menu.rows().map(|(name, _, _)| name).collect::<Vec<_>>(), ["FULL SCREEN", "VSYNC", "QUALITY"]);
        menu.act(Action::Down);
        for value in ["OFF", "ON", "OFF"] {
            assert!(menu.act(Action::Left));
            assert_eq!(values(&menu), ["OFF", value, "HIGH"]);
        }
        assert_eq!(menu.serve(NOW), Picture { vsync: Some(false), ..Picture::default() });
        assert_eq!(menu.serve(NOW), Picture::default());
        assert_eq!(values(&menu), ["OFF", "HIGH"]);
    }

    #[test]
    fn the_row_of_the_frame_limit_shows_the_number_and_only_no_limit_is_past_the_highest() {
        let mut menu = menu(Picture { limit: Some(FrameLimit::NONE), ..NOW });
        assert_eq!(menu.rows().map(|(name, _, _)| name).collect::<Vec<_>>(), ["FULL SCREEN", "FPS LIMIT", "QUALITY"]);
        menu.act(Action::Down);
        for (action, value) in [
            (Action::Right, "OFF"),
            (Action::Left, "240"),
            (Action::Left, "165"),
            (Action::Right, "240"),
            (Action::Right, "OFF"),
            (Action::Confirm, "240"),
        ] {
            assert!(menu.act(action));
            assert_eq!(values(&menu), ["OFF", value, "HIGH"], "{action:?}");
        }
        assert_eq!(menu.serve(NOW), Picture { limit: Some(FrameLimit::new(Some(240))), ..Picture::default() });
        assert_eq!(menu.serve(NOW), Picture::default());
    }

    #[test]
    fn a_2d_game_has_no_row_for_the_quality_and_a_run_without_a_window_has_no_screen() {
        let mut flat = menu(Picture { quality: None, ..NOW });
        assert!(flat.enabled() && flat.act(Action::Down) && flat.point(0) && !flat.point(1));
        assert_eq!(values(&flat), ["ON"]);
        let mut none = menu(Picture::default());
        assert!(!none.enabled() && !none.act(Action::Down) && !none.point(0) && !none.roll(1));
    }
}
