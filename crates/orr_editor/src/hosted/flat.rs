//! The 2D view of a hosted game without `orr_physics3d` bodies. An entity with an `orr_physics` body
//! and collider is drawn as its collider, like in the physics sample, and joints as their markers.
//! Any other entity with a position gets a marker: the game's own shapes and colors are code of the
//! game, so a marker says only where an entity is, and its color which kind of entity it is.

use std::collections::BTreeMap;

use orr_bridge::FrameView;
use orr_ecs::{Entity, Frame};
use orr_fp::{FPVec2, FP};
use orr_reflect::{Kind, Range, TypeRegistry, Value};
use orr_remote::json::json_to_value;
use orr_render::Camera;
use orr_sample::editor_view::{Drawable, Outline};
use orr_sample::physics_view::{body_views, component_registry, joint_views, JointView, Pose};
use orr_view::{fp_to_f32, Shape, Style};
use serde_json::Value as J;

pub(crate) const BODY: &str = "orr_physics::Body";
pub(crate) const COLLIDER: &str = "orr_physics::Collider";
const JOINT: &str = "orr_physics::Joint";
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
/// `pos` or `position`, or number fields `x` and `y` without a `z`. A physics body comes before the
/// game's own, because its collider is drawn at the place of the body.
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
    places.sort_by_key(|place| (place.component != BODY, !place.named));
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

/// What the 2D view shows of a `world.query` result.
#[derive(Default)]
pub(crate) struct Scene {
    /// The colliders, the widest first, and then the markers: a small thing is on top of the ground
    /// it stands on.
    pub(crate) bodies: Vec<Drawable>,
    /// The bodies with a collider, by index.
    pub(crate) colliders: Vec<Collider>,
    pub(crate) joints: Vec<JointView>,
}

/// A body that is drawn as its collider, or as a marker while the collider is smaller than one on
/// screen, so that it stays visible and in reach.
pub(crate) struct Collider {
    index: usize,
    /// The drawing that is not in `bodies` now.
    other: Drawable,
    reach: f32,
    /// The collider is the one in `bodies`.
    shown: bool,
}

/// Reads a `world.query` result (with values). `physics`: the host's `orr_physics` types are the
/// ones of this editor.
pub(crate) fn scene(query: &J, places: &[Place], types: &TypeRegistry, physics: bool) -> Scene {
    let order: Vec<&str> = types.components().map(|info| info.name()).collect();
    let mut markers: Vec<Drawable> = query["entities"].as_array().into_iter().flatten().filter_map(|entity| {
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
    }).collect();
    if !physics {
        return Scene { bodies: markers, ..Scene::default() };
    }
    let (shapes, joints) = physics_views(query, types);
    let mut shapes: BTreeMap<Entity, Drawable> = shapes.into_iter().map(|shape| (shape.entity, shape)).collect();
    let mut found: Vec<(Drawable, Drawable)> = Vec::new();
    markers.retain(|marker| match shapes.remove(&marker.entity) {
        Some(shape) => {
            found.push((marker.clone(), shape));
            false
        }
        None => true,
    });
    found.sort_by(|a, b| b.1.outline.extent().total_cmp(&a.1.outline.extent()));
    let mut bodies = Vec::with_capacity(found.len() + markers.len());
    let mut colliders = Vec::with_capacity(found.len());
    for (index, (marker, shape)) in found.into_iter().enumerate() {
        colliders.push(Collider { index, reach: shape.outline.extent(), other: marker, shown: true });
        bodies.push(shape);
    }
    bodies.append(&mut markers);
    Scene { bodies, colliders, joints }
}

/// The colliders and joints of the query, read by the view code of the physics sample. They carry
/// the entity handles of the host.
fn physics_views(query: &J, types: &TypeRegistry) -> (Vec<Drawable>, Vec<JointView>) {
    let mut frame = Frame::new(component_registry());
    let mut hosts: BTreeMap<Entity, Entity> = BTreeMap::new();
    // A joint names its bodies by GUID, or by handle when a body has none.
    let mut names: BTreeMap<&str, Entity> = BTreeMap::new();
    let mut joints = Vec::new();
    for entity in query["entities"].as_array().into_iter().flatten() {
        let Some(handle) = entity["handle"].as_str() else { continue };
        let (Some(host), Some(values)) = (orr_remote::json::parse_handle(handle), entity["values"].as_object()) else { continue };
        let value = |name: &str| json_to_value(types.get(name)?.desc(), values.get(name)?, false).ok();
        let joint = value(JOINT);
        if joint.is_none() && !values.contains_key(BODY) {
            continue;
        }
        let local = frame.spawn();
        hosts.insert(local, host);
        names.insert(handle, local);
        names.extend(entity["guid"].as_str().map(|guid| (guid, local)));
        for name in [BODY, COLLIDER] {
            if let Some(value) = value(name) {
                let _ = types.add_component_value(&mut frame, local, name, &value);
            }
        }
        joints.extend(joint.map(|joint| (local, joint, &values[JOINT])));
    }
    for (local, mut joint, json) in joints {
        let Value::Struct(fields) = &mut joint else { continue };
        for (name, value) in fields.iter_mut().filter(|(name, _)| name == "a" || name == "b") {
            let body = json[name.as_str()].as_str().and_then(|body| names.get(body));
            *value = Value::Entity(body.copied().unwrap_or(Entity::NONE));
        }
        let _ = types.add_component_value(&mut frame, local, JOINT, &joint);
    }
    let view = FrameView::of(&frame);
    let (mut shapes, mut joints) = (body_views(view), joint_views(view));
    shapes.iter_mut().for_each(|shape| shape.entity = hosts[&shape.entity]);
    joints.iter_mut().for_each(|joint| joint.entity = hosts[&joint.entity]);
    (shapes, joints)
}

/// Gives the markers their size on screen for this camera, and shows a collider that is smaller
/// than a marker as one.
pub(crate) fn resize(bodies: &mut [Drawable], colliders: &mut [Collider], camera: &Camera, viewport: (u32, u32)) {
    let radius = MARKER_PIXELS / camera.pixels_per_unit(viewport.0, viewport.1);
    let size = |marker: &mut Drawable| {
        marker.style.size = radius;
        marker.outline = Outline::Circle { radius };
    };
    for collider in colliders.iter_mut() {
        let shown = collider.reach >= radius;
        if shown != collider.shown {
            std::mem::swap(&mut bodies[collider.index], &mut collider.other);
            collider.shown = shown;
        }
        if !shown {
            size(&mut bodies[collider.index]);
        }
    }
    // The colliders come first.
    bodies[colliders.len()..].iter_mut().for_each(size);
}

/// The corners of the box around a drawing.
fn bounds(body: &Drawable) -> [[f32; 2]; 2] {
    let pose = Pose { pos: body.pos, angle: body.angle };
    let (points, radius) = match &body.outline {
        Outline::Circle { radius } => (vec![[0.0, 0.0]], *radius),
        Outline::Capsule { a, b, radius } => (vec![*a, *b], *radius),
        Outline::Polygon(points) => (points.clone(), 0.0),
    };
    let mut out = [body.pos; 2];
    for point in points.into_iter().map(|point| pose.to_world(point)) {
        for axis in 0..2 {
            out[0][axis] = out[0][axis].min(point[axis] - radius);
            out[1][axis] = out[1][axis].max(point[axis] + radius);
        }
    }
    out
}

/// A camera that shows every marker and collider.
pub(crate) fn camera(bodies: &[Drawable], colliders: &[Collider]) -> Camera {
    if bodies.is_empty() {
        return Camera::new([0.0, 0.0], 5.0);
    }
    let (mut low, mut high) = ([f32::INFINITY; 2], [f32::NEG_INFINITY; 2]);
    for (index, body) in bodies.iter().enumerate() {
        // The size of a marker follows the camera, so only its place counts.
        let [from, to] = match colliders.get(index) {
            Some(collider) => bounds(if collider.shown { body } else { &collider.other }),
            None => [body.pos; 2],
        };
        for axis in 0..2 {
            low[axis] = low[axis].min(from[axis]);
            high[axis] = high[axis].max(to[axis]);
        }
    }
    let extent = (high[0] - low[0]).max(high[1] - low[1]);
    Camera::new([(low[0] + high[0]) * 0.5, (low[1] + high[1]) * 0.5], (extent * 0.75).max(5.0))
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
