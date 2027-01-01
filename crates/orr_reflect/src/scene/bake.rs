//! Scene to `Frame` ("bake") and back ("unbake").
//!
//! # Bake
//!
//! 1. Entities are created in ascending GUID order (byte order of the text),
//!    so the same scene always gives the same entity indices and versions.
//! 2. For each entity, components are added in ascending name order. Every
//!    component starts from the default bytes of its type. The scene fields
//!    then overwrite the visible fields, and fields hidden from reflection
//!    keep their defaults. Component stores therefore fill in entity order.
//! 3. Entity references (GUID text) become `Entity` handles.
//! 4. Singletons are written over the current singleton value of the frame,
//!    in ascending name order.
//! 5. Then the init hook of every registered singleton runs, whether the
//!    scene had a value for it or not (for example to allocate `FrameList`s).
//!
//! Bake into a fresh frame. Entities that already exist are not touched.
//!
//! # The GUID map
//!
//! The link between GUIDs and entities is the returned [`SceneIndex`]. It is a
//! side table that the loader (or the editor) owns. It is **not** part of the
//! `Frame`: the `Frame` stays small and identical on every peer, and games
//! that never load scene files need nothing. The index uses `BTreeMap`s, so
//! iterating it is deterministic. To save a play-mode state back to a
//! scene, pass the index to [`unbake`](super::Scene::unbake).
//!
//! # Unbake
//!
//! Every live entity is written, including ones without components. Entities
//! that the index does not know (spawned while playing) get a GUID made from
//! their index and version, moved to the next free value on a clash. That
//! makes a saved scene the same for the same frame. A reference to an entity
//! that no longer exists is written as `null`. Fields hidden from reflection
//! (sleep state of a body, `FrameList` handles) are not saved, so a baked scene
//! starts them from their defaults.

use std::collections::{btree_map::Entry, BTreeMap, BTreeSet};
use std::sync::Arc;

use orr_ecs::level::{Level, LevelBytes};
use orr_ecs::{ComponentRegistry, Entity, Frame, SingletonId};

use super::decode::map_entities;
use super::{Guid, Scene, SceneEntity};
use crate::desc::TypeDesc;
use crate::registry::{TypeKind, TypeRegistry};
use crate::value::{ReflectError, Value};

/// GUID to entity and back, plus entity names. See the module docs.
#[derive(Clone, Debug, Default, PartialEq, Eq)]
pub struct SceneIndex {
    by_guid: BTreeMap<Guid, Entity>,
    by_entity: BTreeMap<Entity, Guid>,
    names: BTreeMap<Guid, String>,
}

impl SceneIndex {
    /// The entity of a GUID.
    pub fn entity(&self, guid: &Guid) -> Option<Entity> {
        self.by_guid.get(guid).copied()
    }
    /// The GUID of an entity.
    pub fn guid(&self, e: Entity) -> Option<&Guid> {
        self.by_entity.get(&e)
    }
    /// The display name of an entity.
    pub fn name(&self, guid: &Guid) -> Option<&str> {
        self.names.get(guid).map(String::as_str)
    }
    /// Sets or clears the display name of an entity.
    pub fn set_name(&mut self, guid: &Guid, name: Option<String>) {
        match name {
            Some(n) => self.names.insert(guid.clone(), n),
            None => self.names.remove(guid),
        };
    }
    /// Adds a link (for an entity created after the bake).
    pub fn insert(&mut self, guid: Guid, e: Entity) {
        self.by_entity.insert(e, guid.clone());
        self.by_guid.insert(guid, e);
    }
    /// All links in GUID order.
    pub fn iter(&self) -> impl Iterator<Item = (&Guid, Entity)> {
        self.by_guid.iter().map(|(g, e)| (g, *e))
    }
    /// Number of linked entities.
    pub fn len(&self) -> usize {
        self.by_guid.len()
    }
    /// True if nothing is linked.
    pub fn is_empty(&self) -> bool {
        self.by_guid.is_empty()
    }
}

/// Why baking or unbaking failed.
#[derive(Clone, Debug, PartialEq, Eq)]
pub enum BakeError {
    /// Linked prefab metadata does not agree with the flattened scene.
    #[cfg(feature = "linked-prefabs")]
    InvalidPrefabLinks(String),
    /// The scene or registry names a type the `Frame` does not have.
    NotInFrame(String),
    /// The scene names a type the registry does not know.
    UnknownType(String),
    /// A value could not be written (the scene was not validated by `parse`).
    Value {
        /// Where.
        at: String,
        /// Why.
        error: ReflectError,
    },
    /// An entity reference names a GUID that is not in the scene.
    MissingEntity(String),
    /// A prefab holds an entity reference. A prefab is a recipe: it cannot point at a scene entity.
    PrefabReference(String),
    /// A value in the frame cannot be written to a file.
    Unsaveable {
        /// Where.
        at: String,
        /// Why.
        error: ReflectError,
    },
}

impl std::fmt::Display for BakeError {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        match self {
            #[cfg(feature = "linked-prefabs")]
            BakeError::InvalidPrefabLinks(why) => write!(f, "invalid prefab links: {why}"),
            BakeError::NotInFrame(n) => write!(f, "type '{n}' is not registered in the frame"),
            BakeError::UnknownType(n) => write!(f, "unknown type '{n}'"),
            BakeError::Value { at, error } => write!(f, "{at}: {error}"),
            BakeError::MissingEntity(g) => write!(f, "reference to missing entity '{g}'"),
            BakeError::PrefabReference(at) => write!(f, "{at}: a prefab cannot refer to an entity"),
            BakeError::Unsaveable { at, error } => write!(f, "cannot save {at}: {error}"),
        }
    }
}

impl std::error::Error for BakeError {}

pub(super) fn bake(scene: &Scene, reg: &TypeRegistry, frame: &mut Frame) -> Result<SceneIndex, BakeError> {
    #[cfg(feature = "linked-prefabs")]
    scene.validate_prefab_links(reg).map_err(BakeError::InvalidPrefabLinks)?;
    // Check every type first, so a failure leaves the frame untouched.
    for (name, _) in &scene.singletons {
        let t = reg.get(name).filter(|t| t.kind() == TypeKind::Singleton).ok_or_else(|| BakeError::UnknownType(name.clone()))?;
        if !reg.in_frame(t, frame) {
            return Err(BakeError::NotInFrame(name.clone()));
        }
    }
    for ent in scene.entities.values() {
        for (name, _) in &ent.components {
            let t = reg.get(name).filter(|t| t.kind() == TypeKind::Component).ok_or_else(|| BakeError::UnknownType(name.clone()))?;
            if !reg.in_frame(t, frame) {
                return Err(BakeError::NotInFrame(name.clone()));
            }
        }
    }
    for g in scene.entities.values().flat_map(|e| e.components.iter()).flat_map(|(_, v)| entity_refs(v)) {
        if !scene.entities.contains_key(&Guid(g.clone())) {
            return Err(BakeError::MissingEntity(g));
        }
    }
    // Preserve component error priority and check singletons before frame mutation.
    for g in scene.singletons.iter().flat_map(|(_, v)| entity_refs(v)) {
        if !scene.entities.contains_key(&Guid(g.clone())) {
            return Err(BakeError::MissingEntity(g));
        }
    }

    let mut index = SceneIndex::default();
    for (guid, ent) in &scene.entities {
        let e = frame.spawn();
        index.insert(guid.clone(), e);
        if let Some(n) = &ent.name {
            index.set_name(guid, Some(n.clone()));
        }
    }

    for (guid, ent) in &scene.entities {
        let e = index.by_guid[guid];
        for (name, value) in &ent.components {
            let t = reg.get(name).expect("checked above");
            let resolved = resolve(value, &index);
            let mut bytes = t.default_bytes();
            t.desc().write(&mut bytes, &resolved).map_err(|error| BakeError::Value { at: format!("{guid}.{name}"), error })?;
            reg.insert_bytes(t, frame, e, &bytes);
        }
    }

    let mut present: BTreeSet<&str> = BTreeSet::new();
    for (name, value) in &scene.singletons {
        let t = reg.get(name).expect("checked above");
        let resolved = resolve(value, &index);
        let bytes = reg.singleton_bytes_mut_of(t, frame);
        t.desc().write(bytes, &resolved).map_err(|error| BakeError::Value { at: format!("singleton {name}"), error })?;
        present.insert(name.as_str());
    }
    for t in reg.singletons() {
        if !reg.in_frame(t, frame) {
            continue;
        }
        if let Some(hook) = t.init_hook() {
            hook(frame, present.contains(t.name()));
        }
    }
    Ok(index)
}

/// One prefab per entity of the scene, in GUID order (the first is `PrefabId(0)`). The bytes of
/// each component are made like in a bake: the default bytes of the type, then the scene fields.
pub(super) fn bake_prefabs(scene: &Scene, reg: &TypeRegistry, registry: &orr_ecs::ComponentRegistry) -> Result<Vec<orr_ecs::Prefab>, BakeError> {
    let mut out = Vec::new();
    for (guid, ent) in &scene.entities {
        let mut prefab = orr_ecs::Prefab::new();
        for (name, value) in &ent.components {
            let t = reg.get(name).filter(|t| t.kind() == TypeKind::Component).ok_or_else(|| BakeError::UnknownType(name.clone()))?;
            let at = format!("{guid}.{name}");
            if !entity_refs(value).is_empty() {
                return Err(BakeError::PrefabReference(at));
            }
            let id = orr_ecs::prefab::component_id_by_name(registry, name).ok_or_else(|| BakeError::NotInFrame(name.clone()))?;
            // Only null references are left here, and they become `Entity::NONE`.
            let resolved = resolve(value, &SceneIndex::default());
            let mut bytes = t.default_bytes();
            t.desc().write(&mut bytes, &resolved).map_err(|error| BakeError::Value { at: at.clone(), error })?;
            prefab = prefab
                .with_bytes(registry, id, &bytes)
                .map_err(|e| BakeError::Value { at, error: ReflectError::Invalid(e.to_string()) })?;
        }
        out.push(prefab);
    }
    Ok(out)
}

/// The scene as a level that rules can enter. The values are those of a bake: the default bytes of the type, then the
/// scene fields; of a singleton only the scene fields. Init hooks of singletons do not run when a level is entered.
pub(super) fn bake_level(scene: &Scene, reg: &TypeRegistry, registry: &Arc<ComponentRegistry>) -> Result<Level, BakeError> {
    // Finds everything that is wrong with the scene.
    bake(scene, reg, &mut Frame::new(registry.clone()))?;
    let places: BTreeMap<&str, u32> = scene.entities.keys().map(Guid::as_str).zip(0..).collect();
    // Writes the value with `version` in every reference to an entity, and its place in the level as the index.
    let write = |desc: &TypeDesc, start: &[u8], value: &Value, version: u32, at: &str| {
        let mut bytes = start.to_vec();
        let resolved = map_entities(value, &mut |guid| match guid {
            None => Entity::NONE,
            Some(guid) => Entity { index: places[guid], version },
        });
        desc.write(&mut bytes, &resolved).map_err(|error| BakeError::Value { at: at.to_string(), error })?;
        Ok::<_, BakeError>(bytes)
    };
    // The references are where the two versions show.
    let level_bytes = |desc: &TypeDesc, start: &[u8], value: &Value, at: &str| {
        let bytes = write(desc, start, value, 0, at)?;
        let other = write(desc, start, value, u32::MAX, at)?;
        let word = |at: usize| u32::from_ne_bytes(bytes[at..at + 4].try_into().expect("four bytes"));
        let versions = (4..bytes.len()).step_by(4).filter(|&at| bytes[at..(at + 4).min(bytes.len())] != other[at..(at + 4).min(bytes.len())]);
        let refs = versions.map(|at| (at as u32 - 4, word(at - 4))).collect();
        Ok::<_, BakeError>(LevelBytes { bytes, refs })
    };
    let missing = |name: &str| BakeError::NotInFrame(name.to_string());

    let mut level = Level::default();
    for (guid, ent) in &scene.entities {
        let mut components = Vec::new();
        for (name, value) in &ent.components {
            let t = reg.get(name).ok_or_else(|| missing(name))?;
            let id = orr_ecs::prefab::component_id_by_name(registry, name).ok_or_else(|| missing(name))?;
            components.push((id, level_bytes(t.desc(), &t.default_bytes(), value, &format!("{guid}.{name}"))?));
        }
        level.entities.push(components);
    }
    for (name, value) in &scene.singletons {
        let t = reg.get(name).ok_or_else(|| missing(name))?;
        let id = (0..registry.singleton_count()).map(SingletonId).find(|id| registry.singleton_name(*id) == name.as_str()).ok_or_else(|| missing(name))?;
        let at = format!("singleton {name}");
        let size = registry.singleton_size(id) as usize;
        let value_bytes = level_bytes(t.desc(), &vec![0; size], value, &at)?;
        // The bits that a write sets, whatever was there before.
        let over_ones = write(t.desc(), &vec![0xff; size], value, 0, &at)?;
        let mask = value_bytes.bytes.iter().zip(over_ones).map(|(zeros, ones)| !(zeros ^ ones)).collect();
        level.singletons.push((id, value_bytes, mask));
    }
    Ok(level)
}

fn resolve(v: &Value, index: &SceneIndex) -> Value {
    map_entities(v, &mut |g| match g {
        None => Entity::NONE,
        Some(g) => index.by_guid.get(&Guid(g.to_string())).copied().unwrap_or(Entity::NONE),
    })
}

fn entity_refs(v: &Value) -> Vec<String> {
    let mut out = Vec::new();
    fn walk(v: &Value, out: &mut Vec<String>) {
        match v {
            Value::EntityGuid(Some(g)) => out.push(g.clone()),
            Value::Array(items) => items.iter().for_each(|x| walk(x, out)),
            Value::Struct(f) | Value::Variant(_, f) => f.iter().for_each(|(_, x)| walk(x, out)),
            _ => {}
        }
    }
    walk(v, &mut out);
    out
}

/// A GUID for an entity the index does not know: a mix of index and version.
fn generated_guid(e: Entity, used: &BTreeSet<Guid>) -> Guid {
    let mut x = (u64::from(e.index) << 32) | u64::from(e.version);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    x ^= x >> 31;
    let mut n = (x & 0xffff_ffff) as u32;
    loop {
        let g = Guid::from_u32(n);
        if !used.contains(&g) {
            return g;
        }
        n = n.wrapping_add(1);
    }
}

pub(super) fn unbake(reg: &TypeRegistry, frame: &Frame, index: Option<&SceneIndex>) -> Result<Scene, BakeError> {
    let live: Vec<Entity> = frame.entities().collect();
    let mut used: BTreeSet<Guid> = BTreeSet::new();
    let mut map: BTreeMap<Entity, Guid> = BTreeMap::new();
    if let Some(ix) = index {
        for &e in &live {
            if let Some(g) = ix.guid(e) {
                used.insert(g.clone());
                map.insert(e, g.clone());
            }
        }
    }
    for &e in &live {
        if let Entry::Vacant(slot) = map.entry(e) {
            let g = generated_guid(e, &used);
            used.insert(g.clone());
            slot.insert(g);
        }
    }

    let to_guid = |v: &Value| -> Value { to_guid_refs(v, &map) };
    let mut scene = Scene::default();
    for t in reg.singletons() {
        if !reg.in_frame(t, frame) {
            continue;
        }
        let Some(bytes) = reg.singleton_bytes_of(t, frame) else { continue };
        let v = t.desc().read(bytes);
        t.desc().check(&v, false).map_err(|error| BakeError::Unsaveable { at: format!("singleton {}", t.name()), error })?;
        scene.singletons.push((t.name().to_string(), to_guid(&v)));
    }
    for &e in &live {
        let guid = map[&e].clone();
        let mut ent = SceneEntity { name: index.and_then(|ix| ix.name(&guid)).map(str::to_string), components: Vec::new() };
        for t in reg.components() {
            let Some(bytes) = reg.bytes_of(t, frame, e) else { continue };
            let v = t.desc().read(bytes);
            t.desc().check(&v, false).map_err(|error| BakeError::Unsaveable { at: format!("{guid}.{}", t.name()), error })?;
            ent.components.push((t.name().to_string(), to_guid(&v)));
        }
        scene.entities.insert(guid, ent);
    }
    Ok(scene)
}

fn to_guid_refs(v: &Value, map: &BTreeMap<Entity, Guid>) -> Value {
    match v {
        Value::Entity(e) => Value::EntityGuid(map.get(e).map(|g| g.as_str().to_string())),
        Value::Array(items) => Value::Array(items.iter().map(|x| to_guid_refs(x, map)).collect()),
        Value::Struct(f) => Value::Struct(f.iter().map(|(n, x)| (n.clone(), to_guid_refs(x, map))).collect()),
        Value::Variant(name, f) => Value::Variant(name.clone(), f.iter().map(|(n, x)| (n.clone(), to_guid_refs(x, map))).collect()),
        other => other.clone(),
    }
}
