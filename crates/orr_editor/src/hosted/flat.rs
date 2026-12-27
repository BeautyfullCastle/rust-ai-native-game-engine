//! The 2D view of a hosted game without `orr_physics3d` bodies: one marker per entity that has a
//! position. The game's shapes and colors are code of the game, so a marker says only where an
//! entity is, and its color which kind of entity it is.

use orr_fp::{FPVec2, FP};
use orr_reflect::{Kind, Range, TypeRegistry, Value};
use orr_remote::json::json_to_value;
use orr_render::Camera;
use orr_sample::editor_view::{Drawable, Outline};
use orr_view::{fp_to_f32, Shape, Style};
use serde_json::Value as J;

/// Radius of a marker on screen, in pixels, at every zoom.
const MARKER_PIXELS: f32 = 9.0;
const COLORS: [[f32; 4]; 6] = [
    [0.35, 0.70, 0.95, 1.0],
    [1.00, 0.80, 0.25, 1.0],
    [0.95, 0.45, 0.40, 1.0],
    [0.45, 0.85, 0.50, 1.0],
    [0.75, 0.55, 0.95, 1.0],
    [0.95, 0.60, 0.80, 1.0],
];

enum Coords {
    /// A two-number vector field.
    Vector { field: String, range: Range },
    /// The fields `x` and `y`.
    Axes([Kind; 2]),
}

/// A component that says where its entity is.
pub(crate) struct Place {
    pub(crate) component: String,
    coords: Coords,
    /// Its name says that it is a position, so it wins over a component that only has `x` and `y`.
    named: bool,
}

/// The components of the game that hold a 2D position, the ones named so first: a vector field
/// `pos` or `position`, or number fields `x` and `y` without a `z`.
pub(crate) fn places(types: &TypeRegistry) -> Vec<Place> {
    let mut places: Vec<Place> = types.components().filter_map(|info| {
        let Kind::Struct { fields, .. } = &info.desc().kind else { return None };
        let kind = |name: &str| fields.iter().find(|field| field.name == name).map(|field| &field.ty.kind);
        let component = info.name().to_string();
        if let Some((field, Kind::Vec2 { range })) = ["pos", "position"].into_iter().find_map(|name| Some((name, kind(name)?))) {
            return Some(Place { component, coords: Coords::Vector { field: field.to_string(), range: *range }, named: true });
        }
        let number = |kind: &&Kind| matches!(kind, Kind::Fixed { .. } | Kind::Int { .. });
        let (x, y) = (kind("x").filter(number)?, kind("y").filter(number)?);
        let named = component.rsplit("::").next().is_some_and(|name| name.to_ascii_lowercase().contains("pos"));
        kind("z").is_none().then(|| Place { coords: Coords::Axes([x.clone(), y.clone()]), component, named })
    }).collect();
    places.sort_by_key(|place| !place.named);
    places
}

fn clamped(raw: i128, range: &Range) -> i128 {
    let raw = range.max.map_or(raw, |max| raw.min(max));
    range.min.map_or(raw, |min| raw.max(min))
}

fn fixed(v: FP, range: &Range) -> FP {
    i64::try_from(clamped(i128::from(v.raw()), range)).map_or(v, FP::from_raw)
}

impl Place {
    fn read(&self, value: &Value) -> Option<[f32; 2]> {
        let Value::Struct(fields) = value else { return None };
        let get = |name: &str| fields.iter().find(|(field, _)| field == name).map(|(_, value)| value);
        match &self.coords {
            Coords::Vector { field, .. } => match get(field)? {
                Value::Vec2(at) => Some([fp_to_f32(at.x), fp_to_f32(at.y)]),
                _ => None,
            },
            Coords::Axes(_) => {
                let axis = |name| match get(name)? {
                    Value::Fixed(v) => Some(fp_to_f32(*v)),
                    Value::Int(v) => Some(*v as f32),
                    _ => None,
                };
                Some([axis("x")?, axis("y")?])
            }
        }
    }

    /// The fields to write for a new position, held inside the ranges the game states. A whole
    /// number field takes the nearest one.
    pub(crate) fn writes(&self, to: FPVec2) -> Vec<(String, Value)> {
        match &self.coords {
            Coords::Vector { field, range } => {
                vec![(field.clone(), Value::Vec2(FPVec2::new(fixed(to.x, range), fixed(to.y, range))))]
            }
            Coords::Axes(kinds) => ["x", "y"].into_iter().zip([to.x, to.y]).zip(kinds).map(|((name, v), kind)| {
                let value = match kind {
                    Kind::Int { int, range, .. } => {
                        let nearest = i128::from(v.raw().saturating_add(FP::HALF.raw()).div_euclid(FP::ONE.raw()));
                        Value::Int(clamped(clamped(nearest, range), &Range { min: Some(int.min()), max: Some(int.max()) }))
                    }
                    Kind::Fixed { range } => Value::Fixed(fixed(v, range)),
                    _ => Value::Fixed(v),
                };
                (name.to_string(), value)
            }).collect(),
        }
    }
}

/// The markers of a `world.query` result (with values).
pub(crate) fn markers(query: &J, places: &[Place], types: &TypeRegistry) -> Vec<Drawable> {
    let order: Vec<&str> = types.components().map(|info| info.name()).collect();
    query["entities"].as_array().into_iter().flatten().filter_map(|entity| {
        let handle = entity["handle"].as_str().and_then(orr_remote::json::parse_handle)?;
        let values = entity["values"].as_object()?;
        let place = places.iter().find(|place| values.contains_key(&place.component))?;
        let desc = types.get(&place.component)?.desc();
        let pos = place.read(&json_to_value(desc, &values[&place.component], false).ok()?)?;
        // Entities with the same first component besides the position look the same.
        let kind = order.iter().position(|name| *name != place.component && values.contains_key(*name));
        let color = COLORS[kind.map_or(0, |at| at % COLORS.len())];
        let style = Style { shape: Shape::Circle, size: 1.0, half_y: 0.0, color };
        Some(Drawable { entity: handle, pos, angle: 0.0, style, turn: 0.0, outline: Outline::Circle { radius: 1.0 } })
    }).collect()
}

/// Gives the markers their size on screen for this camera.
pub(crate) fn resize(markers: &mut [Drawable], camera: &Camera, viewport: (u32, u32)) {
    let radius = MARKER_PIXELS / camera.pixels_per_unit(viewport.0, viewport.1);
    for marker in markers {
        marker.style.size = radius;
        marker.outline = Outline::Circle { radius };
    }
}

/// A camera that shows every marker.
pub(crate) fn camera(markers: &[Drawable]) -> Camera {
    let bounds = |axis: usize| {
        let all = markers.iter().map(|marker| marker.pos[axis]);
        all.fold((f32::INFINITY, f32::NEG_INFINITY), |(low, high), v| (low.min(v), high.max(v)))
    };
    if markers.is_empty() {
        return Camera::new([0.0, 0.0], 5.0);
    }
    let (x, y) = (bounds(0), bounds(1));
    let extent = (x.1 - x.0).max(y.1 - y.0);
    Camera::new([(x.0 + x.1) * 0.5, (y.0 + y.1) * 0.5], (extent * 0.75).max(5.0))
}

#[cfg(test)]
mod tests {
    use super::*;
    use orr_reflect::{FieldDesc, IntKind, TypeDesc, TypeKind};

    fn component(types: &mut TypeRegistry, name: &'static str, fields: Vec<(&str, TypeDesc)>) {
        let mut size = 0;
        let fields = fields.into_iter().map(|(name, ty)| {
            let field = FieldDesc::new(name, size, ty);
            size += field.ty.size();
            field
        }).collect();
        types.register_described(name, TypeKind::Component, TypeDesc::structure(size, fields));
    }

    #[test]
    fn a_named_position_wins_and_a_3d_one_is_left_out() {
        let mut types = TypeRegistry::new();
        let fp = TypeDesc::fixed;
        component(&mut types, "Aim", vec![("x", fp()), ("y", fp())]);
        component(&mut types, "game::GridPos", vec![("x", TypeDesc::int(IntKind::I32)), ("y", TypeDesc::int(IntKind::I32))]);
        component(&mut types, "Point3", vec![("x", fp()), ("y", fp()), ("z", fp())]);
        component(&mut types, "Speed", vec![("value", fp())]);
        component(&mut types, "Walker", vec![("position", TypeDesc::new(Kind::Vec2 { range: Range::default() }))]);
        let found: Vec<String> = places(&types).into_iter().map(|place| place.component).collect();
        assert_eq!(found.last().map(String::as_str), Some("Aim"));
        let mut named = found[..found.len() - 1].to_vec();
        named.sort();
        assert_eq!(named, ["Walker", "game::GridPos"]);
    }

    #[test]
    fn a_move_keeps_to_whole_numbers_and_ranges() {
        let at = |x: &str, y: &str| FPVec2::new(orr_reflect::decimal::parse_fp(x).unwrap(), orr_reflect::decimal::parse_fp(y).unwrap());
        let place = |kind: Kind| Place { component: "Pos".into(), coords: Coords::Axes([kind.clone(), kind]), named: true };
        let int = place(Kind::Int { int: IntKind::I32, range: Range { min: Some(-3), max: None }, asset: None });
        assert_eq!(int.writes(at("1.6", "-9")), [("x".into(), Value::Int(2)), ("y".into(), Value::Int(-3))]);
        assert_eq!(int.writes(at("-1.6", "-1.4")), [("x".into(), Value::Int(-2)), ("y".into(), Value::Int(-1))]);
        let unsigned = place(Kind::Int { int: IntKind::U8, range: Range::default(), asset: None });
        assert_eq!(unsigned.writes(at("-4", "300")), [("x".into(), Value::Int(0)), ("y".into(), Value::Int(255))]);
        let one = FP::ONE;
        let near = place(Kind::Fixed { range: Range { min: None, max: Some(i128::from(one.raw())) } });
        assert_eq!(near.writes(at("7", "0.5")), [("x".into(), Value::Fixed(one)), ("y".into(), Value::Fixed(FP::HALF))]);
    }
}
