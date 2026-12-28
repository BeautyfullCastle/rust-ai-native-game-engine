//! A game the editor was not compiled with.
//!
//! Its types come from the host (`registry.types`, `registry.schema`) and its entities from
//! `world.query`; no `Frame` of it is decoded. A type that reads like one of the engine's own is
//! taken over from the compiled registry, with its hooks. Bodies of `orr_physics3d` are copied into
//! a frame of Yard3D types, so that the 3D view draws them as it draws Yard3D. A game without them
//! gets a 2D view of colliders and markers (see [`flat`]).

pub(crate) mod flat;

use std::collections::{BTreeMap, BTreeSet};
use std::sync::Mutex;

use orr_bridge::FrameView;
use orr_ecs::{Entity, Frame};
use orr_reflect::{
    decimal, Kind, Range, TaggedDesc, TypeDesc, TypeKind, TypeRegistry, Unit, Value, VariantDesc, ViewField,
};
use orr_remote::json::json_to_value;
use serde_json::Value as J;

use crate::viewport3d::YardFrame;

const BODY: &str = "orr_physics3d::Body";
const COLLIDER: &str = "orr_physics3d::Collider";
const JOINT: &str = "orr_physics3d::Joint";
const MAX_ARRAY_BYTES: usize = 1 << 20;
const MAX_ELEMENTS: usize = 4096;
/// The limit of a text field whose schema states none.
const DEFAULT_TEXT_BYTES: usize = 1024;

/// What the host said about its types.
pub(crate) struct Hosted {
    pub(crate) types: TypeRegistry,
    /// It has `orr_physics3d` bodies the 3D view can draw.
    pub(crate) bodies: bool,
    /// Without those bodies: the components that place an entity in the 2D view.
    pub(crate) places: Vec<flat::Place>,
    /// Without those bodies: it has the `orr_physics` bodies the 2D view can draw.
    pub(crate) flat_bodies: bool,
    /// Types that cannot be shown, with the reason.
    pub(crate) skipped: Vec<String>,
}

/// The registries whose types a host may share with the editor.
fn engine_types() -> [TypeRegistry; 2] {
    let mut spatial = TypeRegistry::new();
    orr_sample::yard3d_game::register_reflect(&mut spatial);
    let mut flat = TypeRegistry::new();
    orr_sample::physics_game::register_reflect(&mut flat);
    [spatial, flat]
}

/// A name that lives as long as the program, kept once however often the editor reconnects.
fn intern(name: &str) -> &'static str {
    static NAMES: Mutex<BTreeSet<&'static str>> = Mutex::new(BTreeSet::new());
    let mut names = NAMES.lock().unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(known) = names.get(name) {
        return known;
    }
    let kept: &'static str = Box::leak(name.to_string().into_boxed_str());
    names.insert(kept);
    kept
}

/// Builds the registry from the results of `registry.types` and `registry.schema`.
pub(crate) fn types(listed: &J, schema: &J) -> Result<Hosted, String> {
    let listed = listed["types"].as_array().ok_or("registry.types: no list of types")?;
    let defs = schema.pointer("/schema/$defs").and_then(J::as_object).ok_or("registry.schema: no $defs")?;
    let known: Vec<(TypeRegistry, J)> = engine_types()
        .into_iter()
        .map(|registry| {
            let schema = serde_json::from_str(&registry.legacy_json_schema()).expect("an emitted schema is JSON");
            (registry, schema)
        })
        .collect();
    let mut types = TypeRegistry::new();
    let mut skipped = Vec::new();
    let mut shared = BTreeSet::new();
    for entry in listed {
        let name = entry["name"].as_str().ok_or("registry.types: a type without a name")?;
        let kind = match entry["kind"].as_str() {
            Some("component") => TypeKind::Component,
            Some("singleton") => TypeKind::Singleton,
            _ => return Err(format!("registry.types: {name} is neither a component nor a singleton")),
        };
        let node = &defs.get(name).ok_or_else(|| format!("registry.schema: {name} is missing"))?;
        let same = known.iter().find_map(|(registry, schema)| {
            let info = registry.get(name).filter(|info| info.kind() == kind)?;
            (schema["$defs"][name] == **node).then_some(info)
        });
        if let Some(info) = same {
            types.register_info(info);
            shared.insert(name);
            continue;
        }
        match describe(node) {
            Ok(desc) => {
                let desc = desc.with_doc(node["description"].as_str().unwrap_or_default());
                types.register_described(intern(name), kind, desc);
            }
            Err(why) => skipped.push(format!("{name}: {why}")),
        }
    }
    let bodies = shared.contains(BODY) && shared.contains(COLLIDER);
    let places = if bodies { Vec::new() } else { flat::places(&types) };
    let flat_bodies = !bodies && shared.contains(flat::BODY) && shared.contains(flat::COLLIDER);
    Ok(Hosted { types, bodies, places, flat_bodies, skipped })
}

/// The descriptor behind one node of a scene schema (the reverse of `orr_reflect`'s emitter).
fn describe(node: &J) -> Result<TypeDesc, String> {
    if let Some(reference) = node["$ref"].as_str() {
        return match reference {
            "#/$defs/orr.Fixed" => Ok(TypeDesc::fixed()),
            "#/$defs/orr.Fixed32" => Ok(TypeDesc::fixed32()),
            "#/$defs/orr.EntityRef" => Ok(TypeDesc::entity()),
            other => Err(format!("unknown reference {other}")),
        };
    }
    if let Some(variants) = node["oneOf"].as_array() {
        return tagged(variants);
    }
    if let Some(names) = node["enum"].as_array() {
        let names = names.iter().map(text).collect::<Result<Vec<_>, _>>()?;
        let variants: Vec<(&str, u64)> = names.iter().copied().zip(0..).collect();
        return Ok(TypeDesc::enumeration(4, &variants));
    }
    match node["type"].as_str() {
        Some("boolean") => Ok(TypeDesc::bool_of_width(4)),
        Some("integer") => integer(node),
        Some("number") => number(node),
        Some("string") => Ok(TypeDesc::text(max_bytes(node))),
        Some("object") => structure(node),
        Some("array") => array(node),
        _ => Err("a shape the editor does not know".to_string()),
    }
}

fn text(node: &J) -> Result<&str, String> {
    node.as_str().ok_or_else(|| "a name that is not text".to_string())
}

fn integer(node: &J) -> Result<TypeDesc, String> {
    let bound = |key: &str| {
        let n = node[key].as_number().ok_or_else(|| format!("an integer without {key}"))?;
        decimal::parse_int(&n.to_string()).map_err(|_| format!("{key} is not an integer"))
    };
    let (min, max) = (bound("minimum")?, bound("maximum")?);
    use orr_reflect::IntKind::*;
    let kinds = [U8, U16, U32, U64, I8, I16, I32, I64];
    if let Some(int) = kinds.into_iter().find(|k| k.min() == min && k.max() == max) {
        return Ok(TypeDesc::int(int));
    }
    let int = kinds.into_iter().find(|k| k.min() <= min && k.max() >= max).ok_or("an integer range that fits no type")?;
    Ok(TypeDesc::new(Kind::Int { int, range: Range { min: Some(min), max: Some(max) }, asset: None }))
}

fn fixed_range(node: &J) -> Result<Range, String> {
    let bound = |key: &str| match node[key].as_number() {
        None => Ok(None),
        Some(n) => decimal::parse_fp(&n.to_string()).map(|v| Some(i128::from(v.raw()))).map_err(|_| format!("{key} is not a number")),
    };
    Ok(Range { min: bound("minimum")?, max: bound("maximum")? })
}

fn number(node: &J) -> Result<TypeDesc, String> {
    let range = fixed_range(node)?;
    let small = node["description"].as_str().is_some_and(|d| d.starts_with("Fixed-point number, Q16.16"));
    Ok(TypeDesc::new(if small { Kind::Fixed32 { range } } else { Kind::Fixed { range } }))
}

/// The byte limit a text field states in words; the host holds the real one.
fn max_bytes(node: &J) -> usize {
    let stated = node["description"].as_str().and_then(|d| d.split("at most ").nth(1));
    stated.and_then(|rest| rest.split(' ').next()?.parse().ok()).unwrap_or(DEFAULT_TEXT_BYTES)
}

fn structure(node: &J) -> Result<TypeDesc, String> {
    let props = node["properties"].as_object().ok_or("an object without properties")?;
    let required: BTreeSet<&str> = node["required"].as_array().into_iter().flatten().filter_map(J::as_str).collect();
    let mut fields = Vec::new();
    let mut offset = 0;
    for (name, node) in props {
        let mut ty = describe(node)?;
        // A flag of a bit set may be left out of a scene, so it is not required.
        if matches!(ty.kind, Kind::Bool { .. }) && !required.contains(name.as_str()) {
            ty = TypeDesc::bit(4, 1);
        }
        let size = ty.size();
        let mut field = orr_reflect::FieldDesc::new(name, offset, ty);
        field.doc = node["description"].as_str().unwrap_or_default().to_string();
        field.unit = node["x-unit"].as_str().and_then(|u| [Unit::Radians, Unit::RadiansPerSecond].into_iter().find(|k| k.name() == u));
        field.unit_kinds = node["x-unit-kinds"].as_array().into_iter().flatten().filter_map(J::as_str).map(str::to_string).collect();
        fields.push(field);
        offset += size;
    }
    Ok(TypeDesc::structure(offset, fields))
}

fn array(node: &J) -> Result<TypeDesc, String> {
    if let Some(items) = node["prefixItems"].as_array() {
        let range = fixed_range(items.first().ok_or("an empty vector")?)?;
        return match items.len() {
            2 => Ok(TypeDesc::new(Kind::Vec2 { range })),
            3 => Ok(TypeDesc::new(Kind::Vec3 { range })),
            n => Err(format!("a vector of {n} numbers")),
        };
    }
    if node["uniqueItems"] == true {
        let names = node.pointer("/items/enum").and_then(J::as_array).ok_or("flags without names")?;
        let names = names.iter().map(text).collect::<Result<Vec<_>, _>>()?;
        if names.len() > 64 {
            return Err("more than 64 flags".to_string());
        }
        let bits: Vec<(&str, u64)> = names.iter().copied().zip((0..64).map(|i| 1 << i)).collect();
        return Ok(TypeDesc::flags(8, &bits));
    }
    let elem = describe(&node["items"])?;
    // Nested arrays multiply: a size nobody can edit would overflow the layout arithmetic.
    let count = |key: &str| node[key].as_u64().and_then(|n| usize::try_from(n).ok()).filter(|n| *n <= MAX_ELEMENTS);
    let (Some(min), Some(max)) = (count("minItems"), count("maxItems")) else { return Err("an array without a size".to_string()) };
    if elem.size().saturating_mul(max) > MAX_ARRAY_BYTES {
        return Err("an array too large to show".to_string());
    }
    Ok(if min == max { TypeDesc::array(elem, max) } else { TypeDesc::list(elem, min, max) })
}

fn tagged(variants: &[J]) -> Result<TypeDesc, String> {
    let mut out = Vec::new();
    for node in variants {
        let name = node.pointer("/properties/kind/const").and_then(J::as_str).ok_or("a variant without a kind")?;
        let props = node["properties"].as_object().ok_or("a variant without fields")?;
        let mut fields = Vec::new();
        let mut default = Vec::new();
        for (field, node) in props.iter().filter(|(field, _)| *field != "kind") {
            let ty = describe(node)?;
            default.push((field.clone(), crate::inspector::zero_value(&ty)));
            fields.push(ViewField::new(field, ty, node["description"].as_str().unwrap_or_default()));
        }
        let doc = node["description"].as_str().unwrap_or_default().to_string();
        out.push(VariantDesc { name: name.to_string(), doc, fields, default });
    }
    Ok(TypeDesc::tagged(TaggedDesc {
        size: 0,
        variants: out,
        read: |_| Value::Struct(Vec::new()),
        write: |_, _| Err("this value has no byte layout in the editor".to_string()),
    }))
}

/// The joints of a `world.query` result, added once every body they may name is in the frame. A host
/// names a body by GUID, or by handle when it has none; the frame of the editor knows neither.
#[derive(Default)]
struct Joints<'a> {
    names: BTreeMap<&'a str, Entity>,
    found: Vec<(Entity, Value, &'a J)>,
}

impl<'a> Joints<'a> {
    /// Notes the names a host gives an entity.
    fn name(&mut self, entity: &'a J, local: Entity) {
        self.names.extend(["handle", "guid"].into_iter().filter_map(|key| Some((entity[key].as_str()?, local))));
    }

    fn add_to(self, frame: &mut Frame, types: &TypeRegistry, component: &str) {
        for (local, mut joint, json) in self.found {
            let Value::Struct(fields) = &mut joint else { continue };
            for (name, value) in fields.iter_mut().filter(|(name, _)| name == "a" || name == "b") {
                let body = json[name.as_str()].as_str().and_then(|body| self.names.get(body));
                *value = Value::Entity(body.copied().unwrap_or(Entity::NONE));
            }
            let _ = types.add_component_value(frame, local, component, &joint);
        }
    }
}

/// The bodies of a `world.query` result (with values), as the 3D view draws them. Entities keep the
/// handles of the host, so picking and selection name the host's entities.
pub(crate) fn bodies_frame(query: &J, singletons: &[(String, Value)], types: &TypeRegistry) -> YardFrame {
    let mut frame = Frame::new(orr_sample::yard3d_view::component_registry());
    orr_gfx::init(&mut frame);
    for (name, value) in singletons {
        // A singleton of the user's own type has no place in this frame.
        let _ = types.set_singleton_field(&mut frame, name, "", value.clone());
    }
    let mut hosts: BTreeMap<Entity, Entity> = BTreeMap::new();
    let mut joints = Joints::default();
    for entity in query["entities"].as_array().into_iter().flatten() {
        let Some(host) = entity["handle"].as_str().and_then(orr_remote::json::parse_handle) else { continue };
        let Some(values) = entity["values"].as_object() else { continue };
        let local = frame.spawn();
        hosts.insert(local, host);
        joints.name(entity, local);
        for (name, json) in values {
            let Some(info) = types.get(name) else { continue };
            let Ok(value) = json_to_value(info.desc(), json, false) else { continue };
            if name == JOINT {
                joints.found.push((local, value, json));
                continue;
            }
            // Components of the user's own types are not in this frame and are not drawn.
            let _ = types.add_component_value(&mut frame, local, name, &value);
        }
    }
    joints.add_to(&mut frame, types, JOINT);
    let mut yard = YardFrame::extract(FrameView::of(&frame));
    let host = |local: Entity| hosts.get(&local).copied().unwrap_or(local);
    yard.items.iter_mut().for_each(|item| item.entity = host(item.entity));
    yard.poses.iter_mut().for_each(|pose| pose.0 = host(pose.0));
    yard.view_refs.iter_mut().for_each(|place| place.entity = host(place.entity));
    yard.waters.iter_mut().for_each(|water| water.entity = host(water.entity));
    yard.scatters.iter_mut().for_each(|scatter| scatter.entity = host(scatter.entity));
    if let Some(look) = &mut yard.look {
        look.lights.iter_mut().for_each(|light| light.entity = host(light.entity));
        look.joints.iter_mut().for_each(|joint| joint.entity = host(joint.entity));
    }
    if let Some((camera, unseen)) = &mut yard.camera {
        camera.entity = host(camera.entity);
        unseen.iter_mut().for_each(|e| *e = host(*e));
    }
    // Shaders and heightmaps are files of the game's project, which the editor does not read.
    yard.materials.clear();
    yard.terrains.clear();
    yard
}
