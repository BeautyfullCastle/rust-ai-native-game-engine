//! JSON Schema (draft 2020-12) from the type registry.
//!
//! Layout of a scene schema: the root describes the file, `$defs` holds the
//! shared number and entity-reference types, one entry per registered type
//! (under its registry name), and the shape of one entity.

use super::json::Json;
use super::SCENE_SCHEMA;
use crate::decimal;
use crate::desc::{FieldDesc, Kind, Range, TypeDesc};
use crate::registry::{TypeKind, TypeRegistry};
use orr_fp::FP;

const DRAFT: &str = "https://json-schema.org/draft/2020-12/schema";
const GUID_PATTERN: &str = "^e_[0-9a-f]{8,32}$";

const FIXED_NOTE: &str = "Fixed-point number, Q48.16 (1/65536 steps). Write a plain decimal such as 12, -0.5 or 3.25: no exponent, no '+', no quotes. The loader reads it with integer arithmetic (never as a float) and rounds to the nearest 1/65536, so 0.1 is stored as 0.1000061. Files are written with the shortest decimal that reads back to exactly the same value.";
const FIXED32_NOTE: &str = "Fixed-point number, Q16.16 (1/65536 steps, range -32768 to 32767.99998). Same text rules as the 64-bit fixed-point number: a plain decimal, rounded to the nearest 1/65536.";

fn fixed_bound(raw: i128) -> Json {
    Json::Num(decimal::fp_to_decimal(FP::from_raw(raw as i64)))
}

fn fixed_schema(range: &Range, reference: &str, note: &str) -> Json {
    if range.is_open() {
        return Json::obj(vec![("$ref", Json::str(reference))]);
    }
    let mut j = Json::obj(vec![("type", Json::str("number")), ("description", Json::str(note))]);
    if let Some(m) = range.min {
        j = j.with("minimum", fixed_bound(m));
    }
    if let Some(m) = range.max {
        j = j.with("maximum", fixed_bound(m));
    }
    j
}

fn with_doc(j: Json, doc: &str) -> Json {
    if doc.is_empty() {
        j
    } else {
        j.with("description", Json::str(doc))
    }
}

fn field_schema(field: &FieldDesc) -> Json {
    let mut j = with_doc(desc_schema(&field.ty), &field.doc);
    if let Some(unit) = field.unit {
        j = j.with("x-unit", Json::str(unit.name()));
        if !field.unit_kinds.is_empty() {
            j = j.with("x-unit-kinds", Json::Arr(field.unit_kinds.iter().map(|k| Json::str(k)).collect()));
        }
    }
    j
}

fn desc_schema(desc: &TypeDesc) -> Json {
    let j = match &desc.kind {
        Kind::Bool { .. } => Json::obj(vec![("type", Json::str("boolean"))]),
        Kind::Int { int, range, asset } => {
            let lo = range.min.map_or(int.min(), |m| m.max(int.min()));
            let hi = range.max.map_or(int.max(), |m| m.min(int.max()));
            let j = Json::obj(vec![("type", Json::str("integer")), ("minimum", Json::num(lo)), ("maximum", Json::num(hi))]);
            match asset {
                Some(kind) => j.with("description", Json::str(&format!("Id of a {kind} asset (.{}): the 64 bit hash of its path; 0 for none", crate::desc::asset_extensions(kind).join(", .")))),
                None => j,
            }
        }
        Kind::Fixed { range } => fixed_schema(range, "#/$defs/orr.Fixed", FIXED_NOTE),
        Kind::Fixed32 { range } => fixed_schema(range, "#/$defs/orr.Fixed32", FIXED32_NOTE),
        Kind::Vec2 { range } => vec_schema(range, 2),
        Kind::Vec3 { range } => vec_schema(range, 3),
        Kind::Entity => Json::obj(vec![("$ref", Json::str("#/$defs/orr.EntityRef"))]),
        Kind::Enum { variants, .. } => {
            Json::obj(vec![("enum", Json::Arr(variants.iter().map(|(n, _)| Json::str(n)).collect()))])
        }
        // JSON Schema counts characters; the limit is in UTF-8 bytes, so it is stated in words.
        Kind::Text { len, asset: None } => Json::obj(vec![("type", Json::str("string")), ("description", Json::str(&format!("UTF-8 text of at most {len} bytes, without control characters")))]),
        Kind::Text { len, asset: Some(kind) } => Json::obj(vec![
            ("type", Json::str("string")),
            ("description", Json::str(&format!("Path of a {kind} asset (.{}) relative to the scene's folder, at most {len} bytes; empty for none", crate::desc::asset_extensions(kind).join(", ."))))
        ]),
        Kind::Flags { bits, .. } => Json::obj(vec![
            ("type", Json::str("array")),
            ("items", Json::obj(vec![("enum", Json::Arr(bits.iter().map(|(n, _)| Json::str(n)).collect()))])),
            ("uniqueItems", Json::Bool(true)),
        ]),
        Kind::Array { elem, len } => Json::obj(vec![
            ("type", Json::str("array")),
            ("items", desc_schema(elem)),
            ("minItems", Json::num(len)),
            ("maxItems", Json::num(len)),
        ]),
        Kind::List { elem, min, max } => Json::obj(vec![
            ("type", Json::str("array")),
            ("items", desc_schema(elem)),
            ("minItems", Json::num(min)),
            ("maxItems", Json::num(max)),
        ]),
        Kind::Struct { fields, .. } => {
            let props = fields.iter().map(|f| (f.name.clone(), field_schema(f))).collect();
            Json::obj(vec![
                ("type", Json::str("object")),
                ("properties", Json::Obj(props)),
                ("required", Json::Arr(fields.iter().filter(|f| !f.ty.is_bit()).map(|f| Json::str(&f.name)).collect())),
                ("additionalProperties", Json::Bool(false)),
            ])
        }
        Kind::Tagged(t) => {
            let variants = t
                .variants
                .iter()
                .map(|v| {
                    let mut props = vec![("kind".to_string(), Json::obj(vec![("const", Json::str(&v.name))]))];
                    props.extend(v.fields.iter().map(|f| (f.name.clone(), with_doc(desc_schema(&f.ty), &f.doc))));
                    let mut required = vec![Json::str("kind")];
                    required.extend(v.fields.iter().map(|f| Json::str(&f.name)));
                    with_doc(
                        Json::obj(vec![
                            ("type", Json::str("object")),
                            ("properties", Json::Obj(props)),
                            ("required", Json::Arr(required)),
                            ("additionalProperties", Json::Bool(false)),
                        ]),
                        &v.doc,
                    )
                })
                .collect();
            Json::obj(vec![("oneOf", Json::Arr(variants))])
        }
    };
    j
}

fn vec_schema(range: &Range, n: usize) -> Json {
    let item = fixed_schema(range, "#/$defs/orr.Fixed", FIXED_NOTE);
    Json::obj(vec![
        ("type", Json::str("array")),
        ("prefixItems", Json::Arr((0..n).map(|_| item.clone()).collect())),
        ("items", Json::Bool(false)),
        ("minItems", Json::num(n)),
        ("maxItems", Json::num(n)),
    ])
}

fn shared_defs() -> Vec<(String, Json)> {
    vec![
        (
            "orr.Fixed".to_string(),
            Json::obj(vec![("type", Json::str("number")), ("description", Json::str(FIXED_NOTE))]),
        ),
        (
            "orr.Fixed32".to_string(),
            Json::obj(vec![
                ("type", Json::str("number")),
                ("minimum", Json::num(-32768)),
                ("maximum", Json::Num("32767.99998".to_string())),
                ("description", Json::str(FIXED32_NOTE)),
            ]),
        ),
        (
            "orr.EntityRef".to_string(),
            Json::obj(vec![
                ("type", Json::Arr(vec![Json::str("string"), Json::str("null")])),
                ("pattern", Json::str(GUID_PATTERN)),
                ("description", Json::str("GUID of another entity of the scene (e_ and 8 to 32 lowercase hex digits), or null for no entity.")),
            ]),
        ),
    ]
}

pub(super) fn scene_schema(reg: &TypeRegistry) -> Json {
    let mut defs = shared_defs();
    for t in reg.types() {
        defs.push((t.name().to_string(), with_doc(desc_schema(t.desc()), t.doc())));
    }
    let mut entity_props: Vec<(String, Json)> = vec![(
        "name".to_string(),
        Json::obj(vec![("type", Json::str("string")), ("minLength", Json::num(1)), ("description", Json::str("Display name (editor only)."))]),
    )];
    for t in reg.components() {
        entity_props.push((t.name().to_string(), Json::obj(vec![("$ref", Json::Str(format!("#/$defs/{}", t.name())))])));
    }
    defs.push((
        "orr.SceneEntity".to_string(),
        Json::obj(vec![
            ("type", Json::str("object")),
            ("properties", Json::Obj(entity_props)),
            ("additionalProperties", Json::Bool(false)),
        ]),
    ));

    let mut props: Vec<(String, Json)> = vec![("schema".to_string(), Json::obj(vec![("const", Json::str(SCENE_SCHEMA))]))];
    let singles: Vec<(String, Json)> = reg
        .types()
        .filter(|t| t.kind() == TypeKind::Singleton)
        .map(|t| (t.name().to_string(), Json::obj(vec![("$ref", Json::Str(format!("#/$defs/{}", t.name())))])))
        .collect();
    if !singles.is_empty() {
        props.push((
            "singletons".to_string(),
            Json::obj(vec![
                ("type", Json::str("object")),
                ("description", Json::str("One value per singleton type of the frame.")),
                ("properties", Json::Obj(singles)),
                ("additionalProperties", Json::Bool(false)),
            ]),
        ));
    }
    props.push((
        "entities".to_string(),
        Json::obj(vec![
            ("type", Json::str("object")),
            ("description", Json::str("Entities by stable GUID. Keys are sorted on save.")),
            ("propertyNames", Json::obj(vec![("pattern", Json::str(GUID_PATTERN))])),
            ("additionalProperties", Json::obj(vec![("$ref", Json::str("#/$defs/orr.SceneEntity"))])),
        ]),
    ));

    Json::obj(vec![
        ("$schema", Json::str(DRAFT)),
        ("title", Json::Str(format!("Orrery scene ({SCENE_SCHEMA})"))),
        ("description", Json::str("Strict YAML scene file. No anchors, aliases or tags. Types come from this schema, not from the YAML text.")),
        ("type", Json::str("object")),
        ("properties", Json::Obj(props)),
        ("required", Json::Arr(vec![Json::str("schema"), Json::str("entities")])),
        ("additionalProperties", Json::Bool(false)),
        ("$defs", Json::Obj(defs)),
    ])
}

#[cfg(feature = "linked-prefabs")]
fn guid_json() -> Json {
    Json::obj(vec![("type", Json::str("string")), ("pattern", Json::str(GUID_PATTERN))])
}

#[cfg(feature = "linked-prefabs")]
fn guid_map(max: u32, values: Json) -> Json {
    Json::obj(vec![
        ("type", Json::str("object")),
        ("minProperties", Json::num(1)),
        ("maxProperties", Json::num(max)),
        ("propertyNames", guid_json()),
        ("additionalProperties", values),
    ])
}

#[cfg(feature = "linked-prefabs")]
fn source_json() -> Json {
    Json::obj(vec![
        ("type", Json::str("string")),
        ("minLength", Json::num(1)),
        ("maxLength", Json::num(240)),
        ("pattern", Json::str("^[A-Za-z0-9_.-]+(/[A-Za-z0-9_.-]+)*$")),
    ])
}

#[cfg(feature = "linked-prefabs")]
fn digest_json() -> Json {
    Json::obj(vec![("type", Json::str("string")), ("pattern", Json::str("^[0-9a-f]{64}$"))])
}

/// One `collect-actors-v1` link: fixed Actor topology, ordinals and position overrides.
#[cfg(feature = "linked-prefabs")]
fn collect_link() -> Json {
    Json::obj(vec![
        ("type", Json::str("object")),
        ("properties", Json::obj(vec![
            ("profile", Json::obj(vec![("const", Json::str("collect-actors-v1"))])),
            ("source", source_json()),
            ("digest", digest_json()),
            ("baseline", Json::obj(vec![("type", Json::str("string")), ("maxLength", Json::num(32768))])),
            ("guids", guid_map(8, guid_json())),
            ("ordinals", guid_map(8, Json::obj(vec![
                ("type", Json::str("integer")),
                ("minimum", Json::num(0)),
                ("maximum", Json::num(u32::MAX)),
            ]))),
            ("position_overrides", Json::obj(vec![
                ("type", Json::str("array")),
                ("items", guid_json()),
                ("maxItems", Json::num(8)),
                ("uniqueItems", Json::Bool(true)),
            ])),
        ])),
        ("required", Json::Arr(["profile", "source", "digest", "baseline", "guids", "ordinals", "position_overrides"].iter().map(|s| Json::str(s)).collect())),
        ("additionalProperties", Json::Bool(false)),
    ])
}

/// One `generic-v1` link: any registered components. Overrides are not stored;
/// they are the leaf differences between the live entities and `baseline`.
#[cfg(feature = "linked-prefabs")]
fn generic_link() -> Json {
    Json::obj(vec![
        ("type", Json::str("object")),
        ("description", Json::str("Generic prefab instance link. The key is one of the instance's live entities. Instance entities are stored flattened under `entities`; overrides are computed, not stored.")),
        ("properties", Json::obj(vec![
            ("profile", Json::obj(vec![("const", Json::str("generic-v1"))])),
            ("source", source_json().with("description", Json::str("Prefab file label (for example motor.prefab.yaml). Inert: the loader never opens it."))),
            ("digest", digest_json().with("description", Json::str("Lowercase SHA-256 of the exact baseline text."))),
            ("baseline", Json::obj(vec![
                ("type", Json::str("string")),
                ("maxLength", Json::num(2 * 1024 * 1024)),
                ("description", Json::str("Canonical, comment-free, entity-only orr.scene/1 prefab fragment (1 to 256 entities) as last synchronized. Write it as a quoted string.")),
            ])),
            ("guids", guid_map(256, guid_json()).with("description", Json::str("Prefab local entity ID -> live scene entity ID (complete and injective). A mapped live entity may be missing: the instance deleted that member."))),
        ])),
        ("required", Json::Arr(["profile", "source", "digest", "baseline", "guids"].iter().map(|s| Json::str(s)).collect())),
        ("additionalProperties", Json::Bool(false)),
    ])
}

/// The scene schema with an `orr.scene/2` `prefabs:` map whose values follow `links`.
#[cfg(feature = "linked-prefabs")]
fn with_prefabs(reg: &TypeRegistry, prefabs: Json, description: &str) -> Json {
    let mut root = scene_schema(reg);
    if let Json::Obj(fields) = &mut root {
        if let Some((_, Json::Obj(props))) = fields.iter_mut().find(|(key, _)| key == "properties") {
            if let Some((_, version)) = props.iter_mut().find(|(key, _)| key == "schema") {
                *version = Json::obj(vec![("enum", Json::Arr(vec![Json::str(SCENE_SCHEMA), Json::str("orr.scene/2")]))]);
            }
            props.push(("prefabs".into(), prefabs));
        }
    }
    root.with("title", Json::str("Orrery scene (orr.scene/1 or orr.scene/2)"))
        .with("description", Json::str(description))
        .with("if", Json::obj(vec![("properties", Json::obj(vec![("schema", Json::obj(vec![("const", Json::str(SCENE_SCHEMA))]))]))]))
        .with("then", Json::obj(vec![("properties", Json::obj(vec![("prefabs", Json::Bool(false))]))]))
        .with("else", Json::obj(vec![("required", Json::Arr(vec![Json::str("prefabs")]))]))
}

#[cfg(feature = "linked-prefabs")]
const COLLECT_DESCRIPTION: &str = "Strict YAML scene file. No anchors, aliases or tags. Schema 2 is the optional collect-actors-v1 linked-prefab format. The loader additionally enforces the 64 KiB scene and aggregate 32 KiB baseline byte limits, quoted canonical comment-free entity-only scene/1 baselines, SHA-256 agreement, exact Actor profile, complete injective and disjoint GUID mappings, ordinal and override key relationships, root ownership, and flattened-value agreement. Source labels are inert: no filesystem access occurs; normalization and reserved device-name restrictions are checked by the loader. These semantic checks are not expressible by this JSON Schema.";

/// Optional closed metadata shape. Cross-document facts remain loader checks.
#[cfg(feature = "linked-prefabs")]
pub(super) fn linked_scene_schema(reg: &TypeRegistry) -> Json {
    with_prefabs(reg, guid_map(8, collect_link()), COLLECT_DESCRIPTION)
}

/// Every link profile the loader accepts for this registry: `generic-v1`
/// always, plus `collect-actors-v1` when the registry has the Actor profile.
/// One scene uses one profile (expressed with `anyOf` over whole maps).
#[cfg(feature = "linked-prefabs")]
pub(super) fn prefab_scene_schema(reg: &TypeRegistry, collect: bool) -> Json {
    let generic = guid_map(1024, generic_link());
    let (prefabs, profiles) = if collect {
        (Json::obj(vec![("anyOf", Json::Arr(vec![guid_map(8, collect_link()), generic]))]), "collect-actors-v1 or generic-v1")
    } else {
        (generic, "generic-v1")
    };
    let description = format!("Strict YAML scene file. No anchors, aliases or tags. Schema 2 adds prefab instance links under `prefabs` ({profiles}); a scene uses one link profile. generic-v1 limits: 4 MiB scene, 1024 links, 256 entities per prefab, aggregate 2 MiB baselines. The loader additionally enforces quoted canonical comment-free entity-only scene/1 baselines, SHA-256 agreement, complete injective and disjoint GUID mappings, that the link key is one of its mapped entities, and the profile-specific limits. Source labels are inert: no filesystem access occurs. These semantic checks are not expressible by this JSON Schema.");
    with_prefabs(reg, prefabs, &description)
}

pub(super) fn type_schema(reg: &TypeRegistry, name: &str) -> Option<Json> {
    let t = reg.get(name)?;
    let body = with_doc(desc_schema(t.desc()), t.doc());
    let mut fields = vec![
        ("$schema".to_string(), Json::str(DRAFT)),
        ("title".to_string(), Json::str(name)),
    ];
    if let Json::Obj(inner) = body {
        fields.extend(inner);
    }
    fields.push(("$defs".to_string(), Json::Obj(shared_defs())));
    Some(Json::Obj(fields))
}
