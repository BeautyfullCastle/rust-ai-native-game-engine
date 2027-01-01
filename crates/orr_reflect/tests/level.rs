//! `Scene::bake_level`: a level that the rules enter is what a bake of its file makes.

mod common;

use common::*;
use orr_ecs::level::{self, LevelError};
use orr_ecs::{ComponentRegistry, ComponentRegistryBuilder, Entity, Frame};
use orr_reflect::{BakeError, Scene, TypeRegistry};
use std::sync::Arc;

fn registry() -> Arc<ComponentRegistry> {
    let mut builder = ComponentRegistryBuilder::new();
    builder.register_component::<Transform>("Transform");
    builder.register_component::<Health>("Health");
    builder.register_component::<Follow>("Follow");
    builder.register_component::<Blob>("Blob");
    builder.register_singleton::<Stats>("Stats");
    level::register(&mut builder);
    builder.build()
}

fn scene(text: &str) -> Scene {
    Scene::parse(text, &types()).unwrap_or_else(|e| panic!("scene should parse:\n{e}"))
}

#[test]
fn a_level_makes_the_entities_of_a_bake() {
    let (registry, types, scene) = (registry(), types(), scene(SAMPLE));
    let mut baked = Frame::new(registry.clone());
    scene.bake(&types, &mut baked).unwrap();

    let mut entered = Frame::new(registry.clone());
    entered.singleton_mut::<Stats>().pad = 7;
    level::install(&mut entered, &[scene.bake_level(&types, &registry).unwrap()]).unwrap();
    assert!(level::enter(&mut entered, 0));

    let entities: Vec<Entity> = baked.entities().collect();
    assert_eq!(entered.entities().collect::<Vec<_>>(), entities);
    assert_eq!(entered.dense::<Transform>(), baked.dense::<Transform>());
    assert_eq!(entered.dense::<Health>(), baked.dense::<Health>());
    assert_eq!(entered.dense::<Blob>(), baked.dense::<Blob>());
    assert_eq!(entered.dense::<Follow>(), baked.dense::<Follow>(), "with the references between the entities");
    assert_eq!(entered.get::<Follow>(entities[0]).unwrap().target, entities[1]);
    assert_eq!(entered.get::<Follow>(entities[1]).unwrap().target, Entity::NONE);
    let stats = *baked.singleton::<Stats>();
    assert_eq!(*entered.singleton::<Stats>(), Stats { pad: 7, ..stats }, "a field that no file can set keeps its value");

    // Entered again, the entities are new ones, and so are the references.
    assert!(level::enter(&mut entered, 0));
    let (owners, follows) = entered.dense::<Follow>();
    assert!(!entered.exists(entities[0]) && !entered.exists(entities[1]));
    assert_eq!(follows[0].target, owners[1]);
}

#[test]
fn a_type_that_the_game_lacks_is_an_error() {
    assert!(matches!(scene(SAMPLE).bake_level(&types(), &ComponentRegistryBuilder::new().build()), Err(BakeError::NotInFrame(_))));
    assert!(matches!(scene(SAMPLE).bake_level(&TypeRegistry::new(), &registry()), Err(BakeError::UnknownType(_))));
    let level = scene(SAMPLE).bake_level(&types(), &ecs_registry()).unwrap();
    assert_eq!(level::install(&mut frame(), &[level]), Err(LevelError::NotRegistered));
}
