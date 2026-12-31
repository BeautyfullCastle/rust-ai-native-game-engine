//! `--times`: where the time of a window goes. A panel over the game shows the last second, and the whole run is
//! printed when it ends, so that two runs can be compared.

use std::fmt::Write;
use std::sync::{Arc, Mutex, MutexGuard, PoisonError};
use std::time::{Duration, Instant};

use orr_sim::StepObserver;

use crate::overlay::Overlay;
use crate::typeset::{Align, Anchor, ScreenRect};

/// How often the panel shows new numbers.
const REFRESH: Duration = Duration::from_secs(1);
/// Pictures that do not count: the first ones wait for the window and for the shaders.
const WARM_UP: u32 = 10;
/// Systems with a line in the panel. The text at the end of the run has all of them.
const PANEL_SYSTEMS: usize = 8;
/// Letters of the name of a system in the panel.
const PANEL_NAME: usize = 24;

#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
struct Span {
    count: u32,
    sum: Duration,
    max: Duration,
}

impl Span {
    fn add(&mut self, time: Duration) {
        self.count += 1;
        self.sum += time;
        self.max = self.max.max(time);
    }

    fn average(&self) -> Duration {
        self.sum.checked_div(self.count).unwrap_or_default()
    }
}

/// The last second and the whole run.
#[derive(Clone, Copy, Default)]
struct Both {
    recent: Span,
    all: Span,
}

impl Both {
    fn add(&mut self, time: Duration) {
        self.recent.add(time);
        self.all.add(time);
    }
}

struct SystemTime {
    name: &'static str,
    started: Instant,
    time: Both,
}

#[derive(Default)]
struct Steps {
    started: Option<Instant>,
    ticks: Both,
    /// In schedule order.
    systems: Vec<SystemTime>,
}

/// Times the ticks and their systems, on the thread that runs the rules.
#[derive(Default)]
pub(crate) struct StepTimes(Mutex<Steps>);

impl StepTimes {
    fn steps(&self) -> MutexGuard<'_, Steps> {
        self.0.lock().unwrap_or_else(PoisonError::into_inner)
    }
}

impl StepObserver for StepTimes {
    fn tick_started(&self) {
        self.steps().started = Some(Instant::now());
    }

    fn system_started(&self, index: usize, name: &'static str) {
        let mut steps = self.steps();
        let started = Instant::now();
        match steps.systems.get_mut(index) {
            Some(system) => system.started = started,
            None => steps.systems.push(SystemTime { name, started, time: Both::default() }),
        }
    }

    fn system_finished(&self, index: usize) {
        if let Some(system) = self.steps().systems.get_mut(index) {
            system.time.add(system.started.elapsed());
        }
    }

    fn tick_finished(&self) {
        let mut steps = self.steps();
        if let Some(started) = steps.started.take() {
            steps.ticks.add(started.elapsed());
        }
    }
}

/// What the window did since the last mark.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub(crate) enum Part {
    /// The ticks of an offline game, and the state that the views read.
    Game,
    /// The input function, the views and the movement between two ticks.
    Views,
    /// The draw lists, the renderer and the wait for the display.
    Drawing,
}

const PARTS: [(Part, &str); 3] = [(Part::Game, "game"), (Part::Views, "views"), (Part::Drawing, "drawing + display")];

pub(crate) struct Times {
    steps: Arc<StepTimes>,
    mark: Instant,
    /// The parts of the picture that is made now.
    now: [Duration; PARTS.len()],
    /// The last picture was drawn; it counts when its whole time is known.
    drawn: bool,
    skipped: u32,
    pictures: Both,
    parts: [Both; PARTS.len()],
    refreshed: Option<Instant>,
    panel: String,
}

impl Times {
    pub(crate) fn new() -> Self {
        Self {
            steps: Arc::default(),
            mark: Instant::now(),
            now: Default::default(),
            drawn: false,
            skipped: 0,
            pictures: Both::default(),
            parts: Default::default(),
            refreshed: None,
            panel: "times: measuring".to_string(),
        }
    }

    pub(crate) fn steps(&self) -> Arc<StepTimes> {
        self.steps.clone()
    }

    /// A picture begins at `now`, `since` after the one before it began.
    pub(crate) fn picture(&mut self, now: Instant, since: Duration) {
        if std::mem::take(&mut self.drawn) {
            if self.skipped < WARM_UP {
                self.skipped += 1;
            } else {
                self.pictures.add(since);
                for (part, time) in self.parts.iter_mut().zip(self.now) {
                    part.add(time);
                }
            }
        }
        self.now = Default::default();
        self.mark = now;
        let refreshed = *self.refreshed.get_or_insert(now);
        if now.saturating_duration_since(refreshed) >= REFRESH {
            self.refreshed = Some(now);
            self.panel = self.report(|both| std::mem::take(&mut both.recent), Some(PANEL_SYSTEMS));
        }
    }

    /// The time since the last mark was for `part`.
    pub(crate) fn mark(&mut self, part: Part) {
        let now = Instant::now();
        self.now[part as usize] += now - std::mem::replace(&mut self.mark, now);
    }

    /// The picture is on the screen.
    pub(crate) fn drawn(&mut self) {
        self.mark(Part::Drawing);
        self.drawn = true;
    }

    /// The whole run, for the terminal. `None` when nothing was measured.
    pub(crate) fn summary(&mut self) -> Option<String> {
        let measured = self.pictures.all.count > 0 || self.steps.steps().ticks.all.count > 0;
        measured.then(|| self.report(|both| both.all, None))
    }

    /// `of` picks the span. `most`: this many systems, and short names.
    fn report(&mut self, of: impl Fn(&mut Both) -> Span, most: Option<usize>) -> String {
        let mut out = String::new();
        let pictures = of(&mut self.pictures);
        let parts = self.parts.each_mut().map(&of);
        if pictures.count > 0 {
            let rate = f64::from(pictures.count) / pictures.sum.as_secs_f64().max(f64::EPSILON);
            let _ = writeln!(out, "{rate:.0} pictures a second");
            line(&mut out, "picture", &pictures);
            for ((_, name), span) in PARTS.iter().zip(&parts) {
                line(&mut out, &format!("  {name}"), span);
            }
        }
        let mut steps = self.steps.steps();
        let ticks = of(&mut steps.ticks);
        let mut systems: Vec<_> = steps.systems.iter_mut().map(|system| (system.name, of(&mut system.time))).collect();
        drop(steps);
        if ticks.count > 0 {
            line(&mut out, "tick", &ticks);
            systems.sort_by_key(|(_, span)| std::cmp::Reverse(span.sum));
            let shown = most.unwrap_or(systems.len());
            for (name, span) in systems.iter().take(shown) {
                let name = most.map_or_else(|| (*name).to_string(), |_| short(name));
                line(&mut out, &format!("  {name}"), span);
            }
            if systems.len() > shown {
                let _ = writeln!(out, "  and {} more systems", systems.len() - shown);
            }
        }
        if out.is_empty() {
            out.push_str("times: nothing ran in the last second");
        }
        out.trim_end().to_string()
    }

    /// The panel in the top right corner. Names on the left, numbers in a column on the right.
    pub(crate) fn draw(&self, overlay: &mut Overlay) {
        let scale = overlay.ui_scale();
        let (size, step, pad) = (11.0 * scale, 20.0 * scale, 10.0 * scale);
        let rows: Vec<(&str, &str)> = self.panel.lines().map(|row| row.split_once('\t').unwrap_or((row, ""))).collect();
        let widest = |texts: &mut dyn Iterator<Item = &str>| texts.map(|text| overlay.measure(text, size)[0]).fold(0.0, f32::max);
        let numbers = widest(&mut rows.iter().map(|row| row.1));
        let names = widest(&mut rows.iter().filter(|row| !row.1.is_empty()).map(|row| row.0));
        let alone = widest(&mut rows.iter().filter(|row| row.1.is_empty()).map(|row| row.0));
        let width = (names + 2.0 * pad + numbers).max(alone);
        let height = step * rows.len() as f32;
        let area = overlay.screen_rect().anchored(Anchor::TopRight, width + 2.0 * pad, height + 2.0 * pad, [-pad, pad]);
        overlay.panel(area, [0.0, 0.0, 0.0, 0.8]);
        for (i, (name, number)) in rows.iter().enumerate() {
            let row = ScreenRect::new(area.x + pad, area.y + pad + i as f32 * step, width, step);
            // Only the start of a line is left out by `text`, so the indent of the systems is drawn as a place.
            let indent = if name.starts_with(' ') { pad } else { 0.0 };
            overlay.text([row.x + indent, row.y + 0.25 * step], size, [1.0; 4], name.trim_start());
            let shift = Align::Right.offset(width, overlay.measure(number, size)[0]);
            overlay.text([row.x + shift, row.y + 0.25 * step], size, [0.75, 0.9, 1.0, 1.0], number);
        }
    }
}

/// One line of a report: the name, a tab, the average and the slowest time.
fn line(out: &mut String, name: &str, span: &Span) {
    let ms = |time: Duration| time.as_secs_f64() * 1000.0;
    let _ = writeln!(out, "{name}\t{:.3} ms, max {:.3}", ms(span.average()), ms(span.max));
}

fn short(name: &str) -> String {
    if name.chars().count() <= PANEL_NAME {
        return name.to_string();
    }
    // The end of a path says more than its beginning.
    let end: Vec<char> = name.chars().rev().take(PANEL_NAME - 2).collect();
    format!("..{}", end.into_iter().rev().collect::<String>())
}

/// The columns of a report under each other, for the terminal.
pub(crate) fn columns(report: &str) -> String {
    let names = report.lines().filter_map(|row| row.split_once('\t')).map(|(name, _)| name.chars().count()).max().unwrap_or(0);
    let rows = report.lines().map(|row| match row.split_once('\t') {
        Some((name, numbers)) => format!("  {name:names$}  {numbers}\n"),
        None => format!("  {row}\n"),
    });
    rows.collect()
}

#[cfg(test)]
mod tests {
    use super::*;

    const MS: Duration = Duration::from_millis(1);

    #[test]
    fn a_picture_counts_with_its_parts_when_it_was_drawn_and_the_window_is_warm() {
        let mut times = Times::new();
        let mut now = Instant::now();
        let mut picture = |times: &mut Times, took: Duration, drawn: bool| {
            times.now = [2 * MS, MS, 5 * MS];
            times.drawn = drawn;
            now += took;
            times.picture(now, took);
        };
        for _ in 0..WARM_UP {
            picture(&mut times, 500 * MS, true);
        }
        assert_eq!(times.summary(), None, "the first pictures wait for the shaders");
        picture(&mut times, 700 * MS, false);
        assert_eq!(times.summary(), None, "a menu before the game has no picture of it");
        picture(&mut times, 10 * MS, true);
        picture(&mut times, 30 * MS, true);
        let expected = "50 pictures a second\npicture\t20.000 ms, max 30.000\n  game\t2.000 ms, max 2.000\n  views\t1.000 ms, max 1.000\n  drawing + display\t5.000 ms, max 5.000";
        assert_eq!(times.summary().as_deref(), Some(expected));

        // The panel has the last second only, the summary keeps the whole run.
        picture(&mut times, REFRESH, false);
        assert_eq!(times.panel, expected);
        picture(&mut times, REFRESH, false);
        assert_eq!(times.panel, "times: nothing ran in the last second");
        assert_eq!(times.summary().as_deref(), Some(expected));
    }

    #[test]
    fn systems_are_listed_slowest_first_and_the_panel_leaves_the_rest_out() {
        let names = ["a", "b", "c", "d", "e", "f", "g", "h", "i", "my_game::rules::a_very_long_name"];
        let mut times = Times::new();
        let steps = times.steps();
        steps.tick_started();
        for (i, name) in names.iter().enumerate() {
            steps.system_started(i, name);
            steps.system_finished(i);
            steps.steps().systems[i].time = Both::default();
            steps.steps().systems[i].time.add(MS * i as u32);
        }
        steps.tick_finished();
        let first = |report: &str| report.lines().skip(1).map(|line| line.split('\t').next().unwrap().trim().to_string()).collect::<Vec<_>>();
        let all = first(&times.summary().unwrap());
        assert_eq!((all.len(), all[0].as_str(), all[1].as_str(), all[9].as_str()), (10, names[9], "i", "a"));
        let panel = first(&times.report(|both| both.recent, Some(PANEL_SYSTEMS)));
        assert_eq!((panel.len(), panel[0].as_str(), panel[8].as_str()), (9, "..ules::a_very_long_name", "and 2 more systems"));
    }

    #[test]
    fn the_panel_stays_in_the_window_and_the_terminal_gets_columns() {
        let mut times = Times::new();
        times.panel = "60 pictures a second\npicture\t16.000 ms, max 17.000\n  game\t1.000 ms, max 2.000".to_string();
        let mut overlay = Overlay::default();
        overlay.set_screen_size([900.0, 900.0]);
        times.draw(&mut overlay);
        let (area, _) = overlay.panels()[0];
        assert!(area.x > 450.0 && area.x + area.w <= 900.0, "{area:?}");
        for text in overlay.texts() {
            let right = text.pos[0] + overlay.measure(&text.text, text.size)[0];
            assert!(text.pos[0] >= area.x && right <= area.x + area.w && text.pos[1] + text.size <= area.y + area.h, "{text:?}");
        }
        assert_eq!(columns(&times.panel), "  60 pictures a second\n  picture  16.000 ms, max 17.000\n    game   1.000 ms, max 2.000\n");
    }
}
