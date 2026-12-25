//! The Profiler tab: time of each simulation system, recent tick times and the
//! editor's own latencies.

use egui::{Painter, Rect, RichText, Sense, Ui};

use super::EditorApp;
use crate::diagnostics::LatencyStats;
use crate::editor::{SimProfile, SystemRow, POLL_EVERY, WINDOW};
use crate::theme::{self, space};

/// The switch of the tab.
pub(super) const LBL_PROFILE: &str = "Profile systems";
const GRAPH_SIZE: egui::Vec2 = egui::vec2(240.0, 70.0);
const SHARE_SIZE: egui::Vec2 = egui::vec2(70.0, 8.0);
/// The budget line is part of the scale while the budget is at most this many times the slowest tick.
const BUDGET_IN_SCALE: f64 = 4.0;

impl EditorApp {
    pub(super) fn profiler_tab(&mut self, ui: &mut Ui) {
        let down = self.editor.down().is_some();
        if !down {
            self.editor.poll_sim_profile(ui.ctx().cumulative_frame_nr());
        }
        let mut on = self.editor.sim_profiling();
        ui.horizontal(|ui| {
            if ui
                .add_enabled(!down, egui::Checkbox::new(&mut on, LBL_PROFILE))
                .changed()
            {
                self.editor.set_sim_profiling(on);
            }
            ui.colored_label(theme::TEXT_WEAK, self.profiler_note(down));
        });
        if on && !down {
            ui.ctx().request_repaint_after(POLL_EVERY);
        }
        ui.add_space(space::SM);
        egui::ScrollArea::both()
            .id_salt("profiler_scroll")
            .auto_shrink([false, false])
            .show(ui, |ui| {
                ui.horizontal_top(|ui| {
                    let tick_rate = self.editor.sim().tick_rate.max(1);
                    if let Some(profile) =
                        self.editor.sim_profile().filter(|p| p.ticks > 0 && !down)
                    {
                        systems_table(ui, profile);
                        ui.add_space(space::XL);
                        ui.vertical(|ui| tick_graph(ui, profile, tick_rate));
                        ui.add_space(space::XL);
                    }
                    ui.vertical(|ui| latencies(ui, self));
                });
            });
    }

    /// One line that says what the numbers are, or why there are none.
    fn profiler_note(&self, down: bool) -> String {
        if down {
            return "Disconnected from the simulation host: no system timings.".into();
        }
        if let Some(error) = self.editor.sim_profile_error() {
            return format!("The host cannot profile: {error}");
        }
        if !self.editor.sim_profiling() {
            return "Profiling is off. Switch it on to time each simulation system.".into();
        }
        let measured = self.editor.sim_profile().is_some_and(|p| p.ticks > 0);
        let playing_mode = self.editor.is_playing_mode();
        let note = match (measured, playing_mode, self.editor.sim().playing) {
            (false, false, _) => "No play session: press Play or Step on the Timeline tab.",
            (false, true, _) => "Waiting for a tick: press Play or Step.",
            (true, false, _) => "No play session: these are the last measured ticks.",
            (true, true, false) => "Paused: these are the last measured ticks.",
            (true, true, true) => "Measuring.",
        };
        if self.editor.is_viewer() {
            format!("{note} Replay viewer: the times are of recorded ticks played back.")
        } else {
            note.into()
        }
    }
}

fn microseconds(value: f64) -> String {
    if value >= 1000.0 {
        format!("{:.2} ms", value / 1000.0)
    } else {
        format!("{value:.1} us")
    }
}

fn heading(ui: &mut Ui, text: &str) {
    ui.label(RichText::new(text).color(theme::TEXT_WEAK));
}

fn systems_table(ui: &mut Ui, profile: &SimProfile) {
    egui::Grid::new("profiler_systems")
        .striped(true)
        .spacing([space::XL, space::XS])
        .show(ui, |ui| {
            for title in ["System", "Average", "p95", "Max", "Last", "Share of tick"] {
                heading(ui, title);
            }
            ui.end_row();
            for row in &profile.systems {
                system_row(ui, row);
            }
            ui.strong("Whole tick");
            for value in [
                profile.tick.average_us,
                profile.tick.p95_us,
                profile.tick.max_us,
                profile.tick.last_us,
            ] {
                ui.monospace(microseconds(value));
            }
            ui.label(format!("{} ticks", profile.ticks));
            ui.end_row();
        });
}

fn system_row(ui: &mut Ui, row: &SystemRow) {
    ui.label(&row.name);
    for value in [
        row.times.average_us,
        row.times.p95_us,
        row.times.max_us,
        row.times.last_us,
    ] {
        ui.monospace(microseconds(value));
    }
    ui.horizontal(|ui| {
        let (rect, _) = ui.allocate_exact_size(SHARE_SIZE, Sense::hover());
        ui.painter().rect_filled(rect, theme::RADIUS, theme::INPUT);
        let filled = Rect::from_min_size(
            rect.min,
            egui::vec2(
                rect.width() * row.share.clamp(0.0, 1.0) as f32,
                rect.height(),
            ),
        );
        ui.painter()
            .rect_filled(filled, theme::RADIUS, theme::ACCENT);
        ui.monospace(format!("{:4.1}%", row.share * 100.0));
    });
    ui.end_row();
}

fn tick_graph(ui: &mut Ui, profile: &SimProfile, tick_rate: u32) {
    heading(ui, "Recent ticks");
    let budget = 1_000_000.0 / f64::from(tick_rate);
    let slowest = profile.recent_tick_us.iter().copied().fold(0.0, f64::max);
    let budget_fits = budget <= slowest * BUDGET_IN_SCALE;
    let top = if budget_fits {
        slowest.max(budget) * 1.1
    } else {
        slowest * 1.25
    }
    .max(1.0);
    let (rect, _) = ui.allocate_exact_size(GRAPH_SIZE, Sense::hover());
    let painter = ui.painter_at(rect);
    painter.rect_filled(rect, theme::RADIUS, theme::INPUT);
    tick_bars(&painter, rect, &profile.recent_tick_us, top, budget);
    let line = if budget_fits {
        rect.bottom() - (budget / top) as f32 * rect.height()
    } else {
        rect.top() + 1.0
    };
    budget_line(&painter, rect, line);
    let place = if budget_fits { "" } else { ", above the graph" };
    ui.colored_label(
        theme::WARN,
        format!(
            "Budget {} ({tick_rate} ticks/s{place})",
            microseconds(budget)
        ),
    );
    ui.label(format!(
        "Average tick uses {:.1}% of the budget",
        profile.tick.average_us / budget * 100.0
    ));
}

/// One bar per tick, red above the budget.
fn tick_bars(painter: &Painter, rect: Rect, ticks: &[f64], top: f64, budget: f64) {
    let width = rect.width() / WINDOW as f32;
    for (i, &tick) in ticks.iter().enumerate() {
        let height = ((tick / top) as f32 * rect.height()).max(1.0);
        let left = rect.left() + i as f32 * width;
        let bar = Rect::from_min_max(
            egui::pos2(left, rect.bottom() - height),
            egui::pos2(left + width.max(1.0), rect.bottom()),
        );
        let color = if tick > budget {
            theme::ERROR
        } else {
            theme::ACCENT
        };
        painter.rect_filled(bar, 0.0, color);
    }
}

fn budget_line(painter: &Painter, rect: Rect, height: f32) {
    let ends = [
        egui::pos2(rect.left(), height),
        egui::pos2(rect.right(), height),
    ];
    painter.extend(egui::Shape::dashed_line(
        &ends,
        egui::Stroke::new(1.0, theme::WARN),
        6.0,
        4.0,
    ));
}

fn latencies(ui: &mut Ui, app: &EditorApp) {
    let diagnostics = app.editor.diagnostics();
    heading(ui, "Editor latencies");
    egui::Grid::new("profiler_editor")
        .striped(true)
        .spacing([space::XL, space::XS])
        .show(ui, |ui| {
            for title in ["Measure", "Last", "p95", "Max"] {
                heading(ui, title);
            }
            ui.end_row();
            let rows: [(&str, LatencyStats); 5] = [
                ("UI frame", diagnostics.ui_frame),
                ("Pump", diagnostics.pump),
                ("Blocking request", diagnostics.sync_erp_wait),
                ("Async request", diagnostics.async_request),
                ("Snapshot read", diagnostics.snapshot_extract),
            ];
            for (name, stats) in rows {
                ui.label(name);
                for value in [stats.last, stats.p95, stats.max] {
                    if stats.samples == 0 {
                        ui.weak("none");
                    } else {
                        ui.monospace(microseconds(value.as_secs_f64() * 1_000_000.0));
                    }
                }
                ui.end_row();
            }
        });
    ui.label(format!(
        "Pending requests {} (most {})",
        diagnostics.pending_requests, diagnostics.pending_high_water
    ));
}
