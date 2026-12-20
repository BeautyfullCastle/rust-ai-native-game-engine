//! `generic-v1` prefab links in `orr.scene/2`: any registry, strict structure.
#![cfg(all(feature = "scene", feature = "linked-prefabs"))]

use std::collections::{BTreeMap, BTreeSet};

use bytemuck::{Pod, Zeroable};
use orr_fp::FP;
use orr_reflect::{Guid, LinkProfile, PrefabLink, Reflect, Scene, TypeRegistry};

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Reflect)]
struct Thing {
    weight: FP,
}

fn reg() -> TypeRegistry {
    let mut reg = TypeRegistry::new();
    reg.register_component::<Thing>("Thing");
    reg
}

fn baseline() -> String {
    Scene::parse("schema: orr.scene/1\nentities:\n  e_00000001:\n    name: A\n    Thing: { weight: 1 }\n  e_00000002:\n    Thing: { weight: 2 }\n", &reg()).unwrap().to_yaml()
}

fn link(text: &str, source: &str, targets: [u32; 2]) -> PrefabLink {
    PrefabLink {
        profile: LinkProfile::GenericV1,
        source: source.into(),
        digest: PrefabLink::canonical_digest(text),
        baseline: text.into(),
        guids: BTreeMap::from([(Guid::from_u32(1), Guid::from_u32(targets[0])), (Guid::from_u32(2), Guid::from_u32(targets[1]))]),
        ordinals: BTreeMap::new(),
        position_overrides: BTreeSet::new(),
    }
}

fn scene() -> Scene {
    let text = baseline();
    let mut scene = Scene::default();
    for (id, weight) in [(10, "1"), (11, "2"), (20, "1"), (21, "9")] {
        let doc = format!("schema: orr.scene/1\nentities:\n  e_{id:08x}:\n    Thing: {{ weight: {weight} }}\n");
        scene.entities.extend(Scene::parse(&doc, &reg()).unwrap().entities);
    }
    scene.entities.get_mut(&Guid::from_u32(10)).unwrap().name = Some("A".into());
    scene.entities.get_mut(&Guid::from_u32(20)).unwrap().name = Some("A".into());
    scene.prefab_links.insert(Guid::from_u32(10), link(&text, "boxes.prefab.yaml", [10, 11]));
    scene.prefab_links.insert(Guid::from_u32(20), link(&text, "boxes.prefab.yaml", [20, 21]));
    scene
}

#[test]
fn a_generic_scene_round_trips_on_any_registry_and_overrides_are_not_stored() {
    let scene = scene();
    scene.validate_prefab_links(&reg()).unwrap();
    let yaml = scene.to_yaml();
    assert!(yaml.starts_with("schema: orr.scene/2\n"));
    assert_eq!(yaml.matches("profile: generic-v1").count(), 2);
    assert!(!yaml.contains("ordinals") && !yaml.contains("position_overrides"));
    let parsed = Scene::parse(&yaml, &reg()).unwrap();
    assert_eq!(parsed, scene);
    assert_eq!(parsed.to_yaml(), yaml);
    // The live value that differs from the baseline (weight 9) loads without complaint.
    assert!(yaml.contains("weight: 9"));
}

#[test]
fn a_scene_without_generic_links_still_gets_the_legacy_version_diagnostic() {
    let error = Scene::parse("schema: orr.scene/2\nentities: {}\n", &reg()).unwrap_err();
    assert!(error.first().message.contains("unsupported schema 'orr.scene/2'"));
}

fn reject(scene: &Scene) {
    assert!(scene.validate_prefab_links(&reg()).is_err());
    assert!(Scene::parse(&scene.to_yaml(), &reg()).is_err());
}

#[test]
fn structural_damage_is_rejected() {
    let mut s = scene();
    s.prefab_links.get_mut(&Guid::from_u32(10)).unwrap().digest = "0".repeat(64);
    reject(&s);

    let mut s = scene();
    s.prefab_links.get_mut(&Guid::from_u32(10)).unwrap().guids.remove(&Guid::from_u32(2));
    reject(&s);

    let mut s = scene();
    s.prefab_links.get_mut(&Guid::from_u32(20)).unwrap().guids.insert(Guid::from_u32(2), Guid::from_u32(11));
    reject(&s);

    let mut s = scene();
    let l = s.prefab_links.get_mut(&Guid::from_u32(10)).unwrap();
    l.baseline = l.baseline.replace("weight: 1", "weight: 1.0 ");
    l.digest = PrefabLink::canonical_digest(&l.baseline);
    reject(&s);

    let mut s = scene();
    s.prefab_links.get_mut(&Guid::from_u32(10)).unwrap().ordinals.insert(Guid::from_u32(1), 0);
    // The writer never emits ordinals for a generic link, so only the in-memory check can see them.
    assert!(s.validate_prefab_links(&reg()).is_err());

    let mut s = scene();
    s.prefab_links.get_mut(&Guid::from_u32(10)).unwrap().source = "../escape.prefab.yaml".into();
    reject(&s);

    // The key must be one of the instance's own entities.
    let mut s = scene();
    let l = s.prefab_links.remove(&Guid::from_u32(10)).unwrap();
    s.prefab_links.insert(Guid::from_u32(20), l);
    reject(&s);
}

#[test]
fn profiles_cannot_be_mixed() {
    let mut s = scene();
    s.prefab_links.get_mut(&Guid::from_u32(10)).unwrap().profile = LinkProfile::CollectActorsV1;
    assert!(s.validate_prefab_links(&reg()).is_err());
}

#[test]
fn a_deleted_member_is_not_a_structural_error() {
    let mut s = scene();
    s.entities.remove(&Guid::from_u32(11));
    s.validate_prefab_links(&reg()).unwrap();
    assert_eq!(Scene::parse(&s.to_yaml(), &reg()).unwrap(), s);
}

#[test]
fn generic_scenes_may_exceed_the_collect_size_limit_but_not_four_mebibytes() {
    let mut s = scene();
    for n in 100..2100u32 {
        let doc = format!("schema: orr.scene/1\nentities:\n  e_{n:08x}:\n    name: filler_with_a_long_enough_name_to_grow_the_file\n    Thing: {{ weight: 1 }}\n");
        s.entities.extend(Scene::parse(&doc, &reg()).unwrap().entities);
    }
    let yaml = s.to_yaml();
    assert!(yaml.len() > 64 * 1024 && yaml.len() < 4 * 1024 * 1024);
    assert_eq!(Scene::parse(&yaml, &reg()).unwrap(), s);
    let huge = format!("{yaml}{}", "#".repeat(4 * 1024 * 1024));
    assert!(Scene::parse(&huge, &reg()).is_err());
}

#[test]
fn oversized_generic_baselines_report_the_generic_limit() {
    let yaml = scene().to_yaml();
    let filler = "x".repeat(2 * 1024 * 1024);
    let at = yaml.find("    baseline: \"").unwrap() + "    baseline: \"".len();
    let huge = format!("{}{filler}{}", &yaml[..at], &yaml[at..]);
    let error = Scene::parse(&huge, &reg()).unwrap_err();
    assert!(error.first().message.contains("exceed 2 MiB"), "{}", error.first().message);
}

/// The exported schema describes `generic-v1` links for any registry, while
/// the plain `json_schema()` (and its golden file) stays scene/1 only.
#[test]
fn prefab_json_schema_describes_generic_links_for_any_registry() {
    use serde_json::{json, Value};
    assert!(reg().json_schema().find("prefabs").is_none(), "plain schema is unchanged");
    let text = reg().prefab_json_schema();
    assert_eq!(text, reg().prefab_json_schema(), "deterministic");
    let schema: Value = serde_json::from_str(&text).unwrap();
    assert_eq!(schema["properties"]["schema"], json!({"enum": ["orr.scene/1", "orr.scene/2"]}));
    assert_eq!(schema["then"], json!({"properties": {"prefabs": false}}));
    assert_eq!(schema["else"], json!({"required": ["prefabs"]}));
    assert!(schema["$defs"]["Thing"].is_object());
    let prefabs = &schema["properties"]["prefabs"];
    assert!(prefabs.get("anyOf").is_none(), "no Actor profile, so generic only");
    assert_eq!(prefabs["maxProperties"], 1024);
    let link = &prefabs["additionalProperties"];
    assert_eq!(link["properties"]["profile"], json!({"const": "generic-v1"}));
    assert_eq!(link["required"], json!(["profile", "source", "digest", "baseline", "guids"]));
    assert_eq!(link["additionalProperties"], false);
    assert_eq!(link["properties"]["guids"]["maxProperties"], 256);
    assert_eq!(link["properties"]["baseline"]["maxLength"], 2 * 1024 * 1024);
    let description = schema["description"].as_str().unwrap();
    assert!(description.contains("generic-v1") && description.contains("no filesystem access"));

    // Every link the writer emits fits the closed shape (keys, required, limits).
    for (root, l) in &scene().prefab_links {
        let fields = json!({
            "profile": "generic-v1", "source": l.source, "digest": l.digest, "baseline": l.baseline,
            "guids": l.guids.iter().map(|(k, v)| (k.to_string(), json!(v.to_string()))).collect::<serde_json::Map<_, _>>(),
        });
        let properties = link["properties"].as_object().unwrap();
        for key in fields.as_object().unwrap().keys() {
            assert!(properties.contains_key(key), "{root}: {key} is not described");
        }
        for key in link["required"].as_array().unwrap() {
            assert!(fields.get(key.as_str().unwrap()).is_some());
        }
        assert_eq!(l.digest.len(), 64);
        assert!(l.source.len() <= 240 && l.baseline.len() <= 2 * 1024 * 1024);
    }
}
