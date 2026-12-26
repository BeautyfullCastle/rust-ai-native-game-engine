//! `orr_physics3d`: deterministic 3D rigid body physics on `orr_fp::FP`.
//!
//! It mirrors what the 2D `orr_physics` crate proved: every piece of state
//! is a Pod component or a `FrameList` in the `Frame`, all arithmetic is
//! fixed point (Q48.16), every ordering is by entity index, and a step is
//! a pure function of the frame. Snapshot, rollback, checksum and
//! `Frame::to_bytes` cover the whole physics state; [`Scratch`] only holds
//! per-tick temporaries that are rebuilt from the frame.
//!
//! # State layout (all in the `Frame`)
//!
//! - [`Body`] and [`Collider`]: Pod components, one pair per physical
//!   entity. A body holds position, orientation quaternion, linear and
//!   angular velocity, inverse mass, the principal inverse inertia
//!   (body frame), damping and the sleep state.
//! - [`PhysicsState`]: singleton with the [`PhysicsConfig`] and the
//!   `FrameList<ContactCache>` handle.
//! - `FrameList<ContactCache>`: warm-starting impulses, sorted by
//!   `(entity index a, entity index b, feature id)`.
//!
//! # Shapes
//!
//! [`Shape::sphere`], [`Shape::capsule`] (axis is the local y axis),
//! [`Shape::cuboid`] (an OBB) and convex hulls ([`HullSet::shape`]). Spheres
//! and capsules are segments grown by a radius. All ten pairs are supported.
//!
//! A [`Hull`] is built from points ([`Hull::from_points`]) and lives in an
//! immutable [`HullSet`] outside the frame; the shape holds its index. Hand
//! the set to [`PhysicsSystem::with_hulls`] or [`Scratch::with_hulls`], and
//! put [`HullSet::content_hash`] into the session's `build_id`. Without the
//! set, or with an index not in it, a hull collider gets no contacts and no
//! query hits. [`Hull::from_file_bytes`] loads a hull that `orr hull` made from a
//! model. See `docs/physics3d-convex-hull.md`.
//!
//! # Pipeline (one [`step`])
//!
//! 1. Gather bodies in ascending entity index order, classify them
//!    (dynamic, asleep, moving) and apply the wake rules that need no
//!    contacts.
//! 2. Broad phase: sort and sweep on the axis with the largest spread of
//!    box centers; the pair list is sorted by `(lo, hi)` index. A pair
//!    needs one dynamic body and one body that moves this tick, so pairs
//!    of sleeping, static and idle bodies cost nothing.
//! 3. Narrow phase, up to 4 contact points per pair, with speculative
//!    contacts up to `contact_margin` of separation:
//!    - segment/segment: closest points with exact 128-bit dot products;
//!      two near-parallel capsules get two clipped points.
//!    - segment/box: exact distance from the segment end points and the 12
//!      box edges when apart; a SAT over the box faces and the
//!      segment-edge cross axes when the segment reaches into the box. A
//!      face-aligned normal clips the segment to the face (two points) so
//!      a capsule lies flat.
//!    - segment/hull: closest points over the faces and edges when apart, a
//!      SAT over the face normals and segment-edge axes when inside.
//!    - box/hull and hull/hull: SAT over the face normals and the edge pairs
//!      that bound the Minkowski difference, then the same clipping and
//!      four point reduction as box/box.
//!    - box/box: SAT over 15 axes (faces preferred over edges by a fixed
//!      tolerance), reference/incident face clipping with at most 8
//!      vertices reduced to 4 (deepest, farthest, two largest areas), or
//!      one point from the closest points of two edges.
//!
//!    A contact between a moving body and a sleeping one wakes the
//!    sleeper's island, and steps 2 and 3 run again (at most 3 times).
//! 4. Dynamics, in `PhysicsConfig::substeps` substeps of `dt / substeps`
//!    (default 8) with `velocity_iterations` sequential impulse sweeps
//!    each (default 1). Contacts are found once per tick; the lever arms
//!    and effective masses are prepared once. Every substep adds gravity,
//!    recomputes each point's separation from the motion of the two bodies
//!    so far, warm starts with the accumulated impulses, runs the sweep
//!    (friction along two tangents, then normal; the sweep direction
//!    alternates) and moves the bodies by the substep. Penetration is
//!    corrected with Baumgarte and slop, approach of separated points is
//!    limited to the gap (speculative contacts). A substep with a
//!    correction then relaxes those contacts after the move, so the
//!    correction speed does not stay in the velocity. A hit between two dynamic
//!    bodies that rest on something (closing faster than 1, until the overlap
//!    is gone) also holds each body of that chain once, support first, so the
//!    body between two contacts is not thrown back up. Restitution is applied
//!    once, after the last substep: a point that needed an impulse and closed
//!    faster than the threshold at the start of the tick leaves at
//!    `restitution` times that speed. A static contact instead derives the
//!    speed at the surface from the height left at the start of the tick.
//!    The static contacts of one pair are solved together: friction at every
//!    point, then normal sweeps until they agree (at most 8), so a box that
//!    lands flat neither spins nor slides.
//!    Substeps instead of iterations is what keeps a stack up: 8 x 1 holds
//!    a 20 box stack, 1 x 8 does not hold 12.
//! 5. Sleep timers and islands (union-find over contacts between dynamic
//!    bodies), then write back the positions and orientations of the
//!    moving bodies and store the contact cache. When no body moves the
//!    step returns right after step 1.
//!
//! Contact points carry feature ids (clip vertex or edge, reference face)
//! that stay the same while the same features touch, so the cache keeps
//! warm starting through a resting stack. Tangent impulses are cached as
//! world vectors and projected onto the new tangent basis.
//!
//! # Queries
//!
//! [`raycast`] supports spheres, capsules and boxes. [`sphere_cast`] sweeps a
//! sphere along a direction and returns the first hit; it is exact (a ray
//! against the Minkowski sum of the target and the sphere), not iterated.
//! Both skip hulls; [`raycast_with_hulls`] and [`sphere_cast_with_hulls`]
//! take the [`HullSet`] and include them.
//!
//! Queries skip sensors unless [`QueryFilter::include_sensors`] is set.
//!
//! # Sensors
//!
//! A collider made with [`Collider::sensor`] lets everything through and
//! reports what overlaps it: a pickup, a zone, a door trigger. The game calls
//! [`register_sensors`] next to [`register`]. [`overlaps`] is the current
//! list; [`Scratch::triggers`] has the enter and exit events of the last step,
//! and [`PhysicsSystem::with_triggers`] emits them as game events. The rules
//! are those of the 2D crate:
//!
//! - A pair needs one sensor and matching layers and masks. Its bodies may be
//!   of any kind, asleep or static, so a zone also reports the floor it
//!   touches: leave the floor's layer out of the zone's `mask`.
//! - Touching counts. Hulls need the [`HullSet`], as for contacts.
//! - A step tests the poses it starts with, so an overlap shows one tick after
//!   the motion that made it. A body that jumps over a sensor within one tick
//!   is not seen.
//! - A despawned entity, or a removed component, ends its overlaps.
//! - A sensor never wakes a body or carries one. Changing a solid collider to
//!   a sensor does not wake what rests on it: call [`wake`].
//! - External static geometry ([`step_with_static_contacts`]) is not sensed.
//! - Scene files, the inspector and ERP see the `sensor` flag only in a game that
//!   also calls [`register_sensors_reflect`].
//!
//! # Sleeping
//!
//! Same rules as the 2D crate: a dynamic body is *still* when its linear
//! and angular speed are below the config limits; a group of touching
//! dynamic bodies sleeps when all of them have been still for
//! `sleep_ticks`. A sleeping body is skipped by the solver but still
//! collides. Waking: contact with a moving body, [`apply_impulse`],
//! [`set_velocity`], [`wake`], a non-zero velocity written into the body,
//! or despawn of a supporting body.
//!
//! # Numeric ranges (Q48.16)
//!
//! `FP` operators multiply through `i128`; the solver rows multiply in
//! `i64`, rounded to nearest (checked in debug builds; flooring there
//! feeds energy into a resting stack). Keep these limits:
//!
//! - body positions `|x|, |y|, |z| <= 30_000` units,
//! - shape sizes `0.05 ..= 1_000`; mass between `0.01` and `10_000`
//!   (inverse mass above `~0.0005` keeps most of its bits),
//! - speeds `<= max_linear_speed` (default 500 units/s) and angular speed
//!   `<= max_angular_speed` per axis,
//! - no continuous collision detection: a body faster than
//!   `shape size * 60` units/s can tunnel through thin shapes (queries do
//!   not tunnel).
//!
//! Precision is 1/65536 unit, which sets the floor on slow rotation: the
//! orientation is a Q16 quaternion, so a body rotating slower than about
//! `0.002` rad/s does not turn at all (below the sleep speed anyway).
//!
//! # Not included yet
//!
//! Continuous collision detection, gyroscopic torque (angular velocity is
//! integrated as a world-frame vector, which is stable but not exact for spinning non-spherical
//! bodies), a circular friction cone (each tangent is clamped on its
//! own), shape casts of boxes and capsules.
#![deny(clippy::disallowed_types)]
#![deny(clippy::float_arithmetic)]
#![warn(missing_docs)]
#![allow(clippy::needless_range_loop)]

mod collide;
mod checked_solver;
mod fastmath;
mod geom;
mod hull;
mod joints;
mod query;
mod reflection;
mod segment_contacts;
mod sensors;
mod sleep;
mod solver;
mod squeeze;
mod step;
mod static_contacts;
mod system;
#[cfg(test)]
mod manifold_tests;
mod types;

pub use joints::{add_joint, register_joints, Joint, JOINT_BALL, JOINT_HINGE, JOINT_LIMIT, JOINT_MOTOR, JOINT_PRISMATIC, JOINT_ROD, JOINT_ROPE, JOINT_SPRING};
pub use hull::{
    Hull, HullError, HullFileError, HullSet, MAX_HULL_COORDINATE, MAX_HULL_FACES, MAX_HULL_FACE_VERTICES, MAX_HULL_INPUT_POINTS,
    MAX_HULL_VERTICES, MIN_HULL_THICKNESS,
};
pub use query::{raycast, raycast_with_hulls, sphere_cast, sphere_cast_with_hulls, QueryFilter, RayHit};
pub use reflection::{register_joints_reflect, register_reflect, register_reflect_with_hulls, register_sensors_reflect, HullCatalog};
pub use segment_contacts::{segment_contacts, SegmentContact, SegmentContacts};
pub use sensors::{overlaps, register_sensors, OverlapPair, PhysicsSensors, TriggerEvent, TRIGGER_ENTER, TRIGGER_EXIT};
pub use sleep::{apply_impulse, is_asleep, set_velocity, wake, wake_all};
pub use step::{step, step_probed, Phase, Scratch, StepStats};
pub use static_contacts::{validate_static_sleeping_support, validate_static_sleeping_support_with_hulls, step_with_static_contacts, StaticContact, StaticContactBody, StaticContactError, StaticContactObject};
pub use system::PhysicsSystem;
pub use types::{
    Body, Collider, ContactCache, MassData, PhysicsConfig, PhysicsState, Shape, BODY_DYNAMIC, BODY_KINEMATIC, BODY_STATIC, COLLIDER_SENSOR,
    SHAPE_BOX, SHAPE_CAPSULE, SHAPE_HULL, SHAPE_SPHERE, SLEEP_FLAG,
};

use orr_ecs::{ComponentRegistryBuilder, Entity, Frame};

/// Registers every physics type. Call from `Game::register`.
pub fn register(builder: &mut ComponentRegistryBuilder) {
    builder.register_component::<Body>("orr_physics3d::Body");
    builder.register_component::<Collider>("orr_physics3d::Collider");
    builder.register_singleton::<PhysicsState>("orr_physics3d::PhysicsState");
    builder.register_list::<ContactCache>("orr_physics3d::ContactCache");
}

/// Allocates the persistent list and stores `config`. Call once from
/// `Game::setup`, before the first [`step`].
pub fn init(frame: &mut Frame, config: PhysicsConfig) {
    let contacts = frame.alloc_list::<ContactCache>();
    frame.set_singleton(PhysicsState { config, contacts });
}

/// Spawns an entity with a body and a collider.
pub fn spawn_body(frame: &mut Frame, body: Body, collider: Collider) -> Entity {
    let e = frame.spawn();
    frame.add(e, body);
    frame.add(e, collider);
    e
}
