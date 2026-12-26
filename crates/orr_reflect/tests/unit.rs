//! Units of fields: the derive attribute, the conditional form and the schema.

use bytemuck::{Pod, Zeroable};
use orr_fp::{FPVec3, FP};
use orr_reflect::{FieldDesc, Reflect, TypeDesc, TypeRegistry, Unit, Value};

#[repr(C)]
#[derive(Clone, Copy, Pod, Zeroable, Reflect)]
struct Spinner {
    #[reflect(range = "-4..=4", unit = "rad")]
    angle: FP,
    #[reflect(unit = "rad/s")]
    turn: FPVec3,
    length: FP,
}

#[test]
fn the_attribute_reaches_the_descriptor() {
    let desc = Spinner::describe();
    let orr_reflect::Kind::Struct { fields, .. } = &desc.kind else { panic!("a struct") };
    let units: Vec<_> = fields.iter().map(|f| f.unit).collect();
    assert_eq!(units, [Some(Unit::Radians), Some(Unit::RadiansPerSecond), None]);
}

#[test]
fn a_conditional_unit_follows_the_kind_of_its_siblings() {
    let field = FieldDesc::new("lower", 0, TypeDesc::fixed()).with_unit_for(Unit::Radians, &["pin", "ball"]);
    let kind = |k: &str| [("kind".to_string(), Value::Enum(k.into()))];
    assert_eq!(field.unit_in(&kind("pin")), Some(Unit::Radians));
    assert_eq!(field.unit_in(&kind("ball")), Some(Unit::Radians));
    assert_eq!(field.unit_in(&kind("rod")), None);
    assert_eq!(field.unit_in(&[]), None);
}

#[test]
#[should_panic(expected = "a unit needs a fixed-point field")]
fn a_unit_on_an_integer_is_refused() {
    let _ = FieldDesc::new("count", 0, TypeDesc::int(orr_reflect::IntKind::U32)).with_unit(Unit::Radians);
}

#[test]
fn the_schema_states_the_unit_and_stays_in_it() {
    let mut types = TypeRegistry::new();
    types.register_component::<Spinner>("Spinner");
    let schema: serde_json::Value = serde_json::from_str(&types.type_json_schema("Spinner").unwrap()).unwrap();
    let properties = &schema["properties"];
    assert_eq!(properties["angle"]["x-unit"], "rad");
    assert_eq!(properties["angle"]["minimum"], -4);
    assert_eq!(properties["turn"]["x-unit"], "rad/s");
    assert!(properties["length"].get("x-unit").is_none());
    assert!(properties["angle"].get("x-unit-kinds").is_none());
}
