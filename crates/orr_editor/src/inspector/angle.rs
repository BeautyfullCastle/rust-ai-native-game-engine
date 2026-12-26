//! A field whose descriptor states an angle unit, shown in degrees.
//!
//! Only the view converts: what is written stays in radians, computed in fixed point.

use egui::{Id, Ui};
use orr_fp::FP;
use orr_reflect::{decimal, Kind, Range, TypeDesc, Unit, Value};

use super::{axis_fields, fixed_field, InspEvent, Num, FIELD_WIDTH};

/// Pi in Q32.
pub(super) const PI_Q32: i128 = 13_493_037_705;
const HALF_TURN: i128 = 180 << 32;
/// Typed numbers remembered per field, so that undo and redo bring them back.
const KEPT: usize = 32;

fn div_round(n: i128, d: i128) -> i128 {
    (n + if n < 0 { -d / 2 } else { d / 2 }) / d
}

fn saturate(v: i128) -> i64 {
    v.clamp(i128::from(i64::MIN), i128::from(i64::MAX)) as i64
}

/// Raw radians of raw degrees.
fn to_radians(degrees: i64) -> i64 {
    saturate(div_round(i128::from(degrees) * PI_Q32, HALF_TURN))
}

/// Raw degrees of raw radians; the step is fine enough that [`to_radians`] gives the input back.
fn to_degrees(radians: i64) -> i64 {
    saturate(div_round(i128::from(radians).saturating_mul(HALF_TURN), PI_Q32))
}

/// Degrees as shown: two decimals hide the 1/65536 radian step of the stored value.
fn rounded(degrees: i64) -> i64 {
    let hundredths = div_round(i128::from(degrees) * 100, 1 << 16);
    saturate(div_round(hundredths << 16, 100))
}

fn suffix(unit: Unit) -> &'static str {
    match unit {
        Unit::Radians => "\u{B0}",
        Unit::RadiansPerSecond => "\u{B0}/s",
    }
}

fn words(unit: Unit) -> &'static str {
    match unit {
        Unit::Radians => "degrees",
        Unit::RadiansPerSecond => "degrees per second",
    }
}

fn range_of(ty: &TypeDesc) -> Range {
    match &ty.kind {
        Kind::Fixed { range } | Kind::Vec2 { range } | Kind::Vec3 { range } => *range,
        _ => Range::default(),
    }
}

/// `[min, max]` in degrees, as shown.
fn range_in_degrees(range: &Range) -> String {
    let bound = |b: Option<i128>| b.map_or_else(|| "..".to_string(), |r| decimal::fp_to_decimal(FP::from_raw(rounded(to_degrees(saturate(r))))));
    format!("[{}, {}]", bound(range.min), bound(range.max))
}

pub(super) fn hover_text(doc: &str, ty: &TypeDesc, unit: Unit) -> String {
    let mut s = doc.to_string();
    if !s.is_empty() {
        s.push('\n');
    }
    s.push_str(&format!("Shown in {}; stored in {}.", words(unit), unit.name()));
    let range = range_of(ty);
    if !range.is_open() {
        s.push_str(&format!("\nrange {} {}", range_in_degrees(&range), words(unit)));
    }
    s
}

/// Stored raw radians and the raw degrees typed for them.
#[derive(Clone, Default)]
struct Typed(Vec<(i64, i64)>);

impl Typed {
    fn degrees(&self, radians: i64) -> i64 {
        self.0.iter().find(|(r, _)| *r == radians).map_or_else(|| rounded(to_degrees(radians)), |(_, d)| *d)
    }

    fn remember(&mut self, radians: i64, degrees: i64) {
        self.0.retain(|(r, _)| *r != radians);
        if rounded(to_degrees(radians)) != degrees {
            self.0.push((radians, degrees));
            if self.0.len() > KEPT {
                self.0.remove(0);
            }
        }
    }
}

/// The number or vector of a field with a unit. Events carry radians.
#[allow(clippy::too_many_arguments)]
pub(super) fn field(ui: &mut Ui, id: Id, ty: &TypeDesc, unit: Unit, value: &Value, path: &str, label: &str, hover: &str, out: &mut Vec<InspEvent>) {
    let axes: Vec<(&str, i64)> = match value {
        Value::Fixed(v) => vec![("", v.raw())],
        Value::Vec2(v) => vec![("x", v.x.raw()), ("y", v.y.raw())],
        Value::Vec3(v) => vec![("x", v.x.raw()), ("y", v.y.raw()), ("z", v.z.raw())],
        _ => {
            ui.colored_label(ui.visuals().warn_fg_color, format!("cannot show a {}", value.kind_name()));
            return;
        }
    };
    // Each axis of a vector remembers its own numbers.
    let mut typed: Vec<Typed> = axes.iter().map(|(a, _)| ui.data(|d| d.get_temp(id.with(("typed", a)))).unwrap_or_default()).collect();
    let shown: Vec<(&str, i64)> = axes.iter().zip(&typed).map(|((a, r), t)| (*a, t.degrees(*r))).collect();
    let range = range_of(ty);
    let degrees = Range { min: range.min.map(|r| i128::from(to_degrees(saturate(r)))), max: range.max.map(|r| i128::from(to_degrees(saturate(r)))) };

    let mut events = Vec::new();
    match value {
        Value::Fixed(_) => fixed_field(ui, id, path, label, Num::Fp, shown[0].1, &degrees, hover, FIELD_WIDTH, &mut events),
        _ => axis_fields(ui, id, path, label, &shown, &degrees, hover, &mut events),
    }
    ui.weak(suffix(unit)).on_hover_text(hover);

    // A drag is not remembered: its numbers are read back from the stored value.
    let drag_id = id.with("angle drag");
    if !ui.input(|i| i.pointer.any_down() || i.pointer.any_released()) {
        ui.data_mut(|d| d.remove::<bool>(drag_id));
    }
    for event in events {
        match event {
            InspEvent::Set { path: leaf, value: Value::Fixed(v) } => {
                let axis = axes.iter().position(|(a, _)| !a.is_empty() && leaf.ends_with(a)).unwrap_or(0);
                let radians = to_radians(v.raw());
                if !range.contains(i128::from(radians)) {
                    let name = if axes[axis].0.is_empty() { label.to_string() } else { format!("{label}.{}", axes[axis].0) };
                    let typed = decimal::fp_to_decimal(v);
                    out.push(InspEvent::Error(format!("{name}: {typed} is outside {} {}", range_in_degrees(&range), words(unit))));
                    continue;
                }
                if !ui.data(|d| d.get_temp::<bool>(drag_id)).unwrap_or(false) {
                    typed[axis].remember(radians, v.raw());
                }
                out.push(InspEvent::Set { path: leaf, value: Value::Fixed(FP::from_raw(radians)) });
            }
            InspEvent::Begin(name) => {
                ui.data_mut(|d| d.insert_temp(drag_id, true));
                out.push(InspEvent::Begin(name));
            }
            InspEvent::End => {
                ui.data_mut(|d| d.remove::<bool>(drag_id));
                out.push(InspEvent::End);
            }
            other => out.push(other),
        }
    }
    for ((a, _), t) in axes.iter().zip(typed) {
        ui.data_mut(|d| d.insert_temp(id.with(("typed", a)), t));
    }
}

#[cfg(test)]
#[path = "angle_tests.rs"]
mod tests;
