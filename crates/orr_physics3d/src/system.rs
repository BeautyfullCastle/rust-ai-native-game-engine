//! Glue between the physics step and `orr_sim`'s system pipeline.

use core::marker::PhantomData;
use std::sync::Arc;

use orr_sim::{Game, SimContext, System};

use crate::hull::HullSet;
use crate::sensors::{self, TriggerEvent};
use crate::step::{step, Scratch};

/// A [`System`] that runs one 3D physics step per tick.
pub struct PhysicsSystem<G: Game> {
    scratch: Scratch,
    triggers: Option<fn(TriggerEvent) -> G::Event>,
    _game: PhantomData<fn(&G)>,
}

impl<G: Game> PhysicsSystem<G> {
    /// Creates the system.
    pub fn new() -> Self {
        PhysicsSystem { scratch: Scratch::new(), triggers: None, _game: PhantomData }
    }

    /// Creates the system of a game with hull colliders.
    pub fn with_hulls(hulls: Arc<HullSet>) -> Self {
        PhysicsSystem { scratch: Scratch::with_hulls(hulls), triggers: None, _game: PhantomData }
    }

    /// Same system that also emits every sensor enter and exit as a game
    /// event, converted by `map`. The game must call
    /// [`crate::register_sensors`]. The overlap set is frame state, so
    /// `orr_session` reconciles these events across rollbacks like any other.
    pub fn with_triggers(mut self, map: fn(TriggerEvent) -> G::Event) -> Self {
        self.triggers = Some(map);
        self
    }
}

impl<G: Game> Default for PhysicsSystem<G> {
    fn default() -> Self {
        Self::new()
    }
}

impl<G: Game> System<G> for PhysicsSystem<G> {
    fn name(&self) -> &'static str {
        "PhysicsSystem3d"
    }

    fn run(&mut self, ctx: &mut SimContext<G>) {
        step(ctx.frame, &mut self.scratch);
        let Some(map) = self.triggers else { return };
        assert!(sensors::registered(ctx.frame), "orr_physics3d: call register_sensors to use with_triggers");
        for &event in self.scratch.triggers() {
            ctx.emit(map(event));
        }
    }
}
