//! Sensors: colliders that report overlaps and never collide.
//!
//! The overlap set of the last tick is frame state, so a rollback restores it
//! and the replay reports the same enter and exit events. A game opts in with
//! [`register_sensors`]; without it the frame schema stays as it was.

use bytemuck::{Pod, Zeroable};
use orr_ecs::{ComponentRegistryBuilder, Entity, Frame, FrameList};
use orr_fp::FP;

use crate::collide::segment_box_touch;
use crate::geom::{closest_seg_seg, segment_of, Xf};
use crate::hull::{boxes_touch, touches_hull, HullSet};
use crate::types::{Shape, SHAPE_BOX, SHAPE_HULL};

/// One overlapping pair with at least one sensor.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
pub struct OverlapPair {
    /// Lower-indexed entity.
    pub a: Entity,
    /// Higher-indexed entity.
    pub b: Entity,
}

/// [`TriggerEvent::kind`] when a pair starts overlapping.
pub const TRIGGER_ENTER: u32 = 1;
/// [`TriggerEvent::kind`] when a pair stops overlapping (or one entity was
/// despawned).
pub const TRIGGER_EXIT: u32 = 2;

/// A sensor overlap started or ended.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
pub struct TriggerEvent {
    /// Lower-indexed entity of the pair.
    pub a: Entity,
    /// Higher-indexed entity of the pair.
    pub b: Entity,
    /// [`TRIGGER_ENTER`] or [`TRIGGER_EXIT`].
    pub kind: u32,
    /// Explicit padding.
    pub _pad: u32,
}

/// Singleton with the overlap set of the last tick. The step allocates the
/// list when the first overlap appears, so it needs no setup call.
#[repr(C)]
#[derive(Clone, Copy, Debug, PartialEq, Eq, Pod, Zeroable)]
pub struct PhysicsSensors {
    /// Overlap set handle, sorted by entity index.
    pub overlaps: FrameList<OverlapPair>,
}

/// Registers the overlap set. Call it after [`crate::register`] in a game
/// that uses sensors. Without it a sensor still lets everything through, but
/// reports nothing.
pub fn register_sensors(builder: &mut ComponentRegistryBuilder) {
    builder.register_singleton::<PhysicsSensors>("orr_physics3d::PhysicsSensors");
    builder.register_list::<OverlapPair>("orr_physics3d::OverlapPair");
}

/// True if the game called [`register_sensors`].
pub(crate) fn registered(frame: &Frame) -> bool {
    frame.registry().singleton_id::<PhysicsSensors>().is_some()
}

/// The pairs that overlapped in the last step, sorted by entity index. Empty
/// without [`register_sensors`].
pub fn overlaps(frame: &Frame) -> &[OverlapPair] {
    if registered(frame) {
        frame.list(frame.singleton::<PhysicsSensors>().overlaps)
    } else {
        &[]
    }
}

/// Replaces the stored overlap set. Only called when [`registered`].
pub(crate) fn store(frame: &mut Frame, new: &[OverlapPair]) {
    let mut handle = frame.singleton::<PhysicsSensors>().overlaps;
    if !frame.list_is_alive(handle) {
        if new.is_empty() {
            return;
        }
        handle = frame.alloc_list();
        frame.set_singleton(PhysicsSensors { overlaps: handle });
    }
    crate::step::store_list(frame, handle, new);
}

/// Appends the enter and exit events between two overlap sets, both sorted by
/// entity index, in pair order.
pub(crate) fn diff(old: &[OverlapPair], new: &[OverlapPair], events: &mut Vec<TriggerEvent>) {
    let key = |pair: &OverlapPair| (pair.a.index, pair.b.index);
    let event = |pair: &OverlapPair, kind| TriggerEvent { a: pair.a, b: pair.b, kind, _pad: 0 };
    let (mut old, mut new) = (old.iter().peekable(), new.iter().peekable());
    loop {
        // A reused entity index gives equal keys but different pairs: the old
        // pair ends before the new one starts.
        match (old.peek(), new.peek()) {
            (Some(left), Some(entered)) if left == entered => {
                old.next();
                new.next();
            }
            (Some(left), entered) if entered.is_none_or(|entered| key(left) <= key(entered)) => {
                events.push(event(left, TRIGGER_EXIT));
                old.next();
            }
            (_, Some(entered)) => {
                events.push(event(entered, TRIGGER_ENTER));
                new.next();
            }
            _ => return,
        }
    }
}

/// Exact overlap test, `a.kind <= b.kind`. Touching counts. A hull without
/// data in `hulls` overlaps nothing.
pub(crate) fn touch(a: &Shape, xa: &Xf, b: &Shape, xb: &Xf, hulls: Option<&HullSet>) -> bool {
    debug_assert!(a.kind <= b.kind);
    match (a.kind, b.kind) {
        (_, SHAPE_HULL) => hulls.is_some_and(|hulls| touches_hull(a, xa, b, xb, hulls)),
        (SHAPE_BOX, _) => boxes_touch(a, xa, b, xb),
        (_, SHAPE_BOX) => segment_box_touch(a, xa, b, xb),
        _ => {
            let ((p1, q1), (p2, q2)) = (segment_of(a, xa), segment_of(b, xb));
            let (s, t) = closest_seg_seg(p1, q1, p2, q2);
            let gap = p2 + (q2 - p2) * t - (p1 + (q1 - p1) * s);
            let reach: FP = a.radius + b.radius;
            gap.length_sq() <= reach * reach
        }
    }
}

#[cfg(test)]
#[path = "sensors_tests.rs"]
mod tests;
