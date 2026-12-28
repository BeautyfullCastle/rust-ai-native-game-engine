//! What the handles move: the pose of an entity, or the anchors of a physics joint.

use super::pose::{component, member, vec3};
use super::{handles, Delta, Handle, Part, Pose, Shape, Tool, View};
use crate::editor::fp_of_f64;
use crate::viewport::{AnchorGrab, LENGTH_FITS};
use orr_fp::{FPVec3, FP};
use orr_gfx_view::{BodyPlace, PlacedJoint};
use orr_reflect::Value;
use orr_render::math3;

pub const JOINT: &str = "orr_physics3d::Joint";
/// Anchors this close are one point, such as the pivot of a hinge, and move together.
const SAME_SPOT: f32 = 0.01;

/// The anchors of a joint between two bodies.
#[derive(Clone, Copy, PartialEq, Debug)]
pub struct Anchors {
    /// The anchors a drag moves.
    pub grab: AnchorGrab,
    /// `anchor_a` and `anchor_b`, each in the frame of its body.
    pub local: [FPVec3; 2],
    /// The length of a rod, rope or spring that is as long as its anchors are apart: a drag keeps it
    /// so. `None` for any other length, such as that of a stretched spring, which a drag leaves alone.
    pub length: Option<FP>,
    bodies: [BodyPlace; 2],
}

impl Anchors {
    /// The anchors of a joint with these component values, placed by the bodies of `placed`.
    /// `chosen` says which one to move when they are apart.
    pub fn read(components: &[(String, Value)], placed: &PlacedJoint, chosen: AnchorGrab) -> Option<Self> {
        let joint = component(components, JOINT)?;
        let local = [vec3(member(joint, "anchor_a"))?, vec3(member(joint, "anchor_b"))?];
        let mut anchors = Self { grab: chosen, local, length: None, bodies: [placed.body_a, placed.body_b] };
        let apart = anchors.apart();
        if apart <= SAME_SPOT {
            anchors.grab = AnchorGrab::Both;
            return Some(anchors);
        }
        if chosen == AnchorGrab::Both {
            anchors.grab = AnchorGrab::A;
        }
        let has_length = matches!(member(joint, "kind"), Some(Value::Enum(kind)) if ["rod", "rope", "spring"].contains(&kind.as_str()));
        if let (true, Some(Value::Fixed(length))) = (has_length, member(joint, "length")) {
            anchors.length = Some(*length).filter(|length| (length.to_f64() as f32 - apart).abs() <= LENGTH_FITS);
        }
        Some(anchors)
    }

    /// The world positions of the two anchors.
    pub fn world(&self) -> [[f32; 3]; 2] {
        std::array::from_fn(|i| {
            let local = [self.local[i].x, self.local[i].y, self.local[i].z].map(|v| v.to_f64() as f32);
            let turned = math3::quat_rotate(self.bodies[i].rot, local);
            std::array::from_fn(|n| self.bodies[i].pos[n] + turned[n])
        })
    }

    /// How far the two anchors are from each other.
    fn apart(&self) -> f32 {
        let [a, b] = self.world();
        math3::length(math3::sub(a, b))
    }

    fn moves(&self) -> [bool; 2] {
        [self.grab != AnchorGrab::B, self.grab != AnchorGrab::A]
    }

    /// These anchors after a move in world units. An anchor or a coordinate that the move does not
    /// touch keeps its exact value.
    fn moved(&self, by: [f64; 3]) -> Self {
        let mut next = *self;
        for (i, _) in self.moves().into_iter().enumerate().filter(|(_, moves)| *moves) {
            let [x, y, z, w] = self.bodies[i].rot;
            let by = math3::quat_rotate([-x, -y, -z, w], by.map(|v| v as f32));
            let local = &mut next.local[i];
            for (value, by) in [&mut local.x, &mut local.y, &mut local.z].into_iter().zip(by) {
                if by != 0.0 {
                    *value = fp_of_f64(f64::from(by)).and_then(|by| value.checked_add(by)).unwrap_or(*value);
                }
            }
        }
        if next.local != self.local {
            next.length = self.length.map(|length| fp_of_f64(f64::from(next.apart())).unwrap_or(length));
        }
        next
    }

    /// The spots to grab: a disc on the first anchor and a square on the second, or one disc for both.
    fn spots(&self, view: &View<'_>) -> impl Iterator<Item = Handle> {
        let [a, b] = self.world().map(|at| view.project(at));
        let second = b.filter(|_| self.grab != AnchorGrab::Both).map(|at| Handle { part: Part::Spot(1), shape: Shape::Spot { at, square: true } });
        let first = a.map(|at| Handle { part: Part::Spot(0), shape: Shape::Spot { at, square: false } });
        // The first anchor comes last: it is on top and wins a tie.
        second.into_iter().chain(first)
    }
}

/// What a drag of the handles changes.
#[derive(Clone, Copy, PartialEq, Debug)]
pub enum Subject {
    Pose(Pose),
    Anchors(Anchors),
}

impl Subject {
    /// True when `tool` has a field to edit.
    pub fn supports(&self, tool: Tool) -> bool {
        match self {
            Self::Pose(pose) => pose.supports(tool),
            Self::Anchors(_) => matches!(tool, Tool::None | Tool::Move),
        }
    }

    /// Where the handles are.
    pub fn origin(&self) -> [f32; 3] {
        match self {
            Self::Pose(pose) => pose.origin(),
            Self::Anchors(anchors) => anchors.world()[usize::from(anchors.grab == AnchorGrab::B)],
        }
    }

    /// The world directions of the handles of `tool`: the world axes for anchors.
    pub fn axes(&self, tool: Tool) -> [[f32; 3]; 3] {
        match self {
            Self::Pose(pose) => pose.axes(tool),
            Self::Anchors(_) => [[1.0, 0.0, 0.0], [0.0, 1.0, 0.0], [0.0, 0.0, 1.0]],
        }
    }

    /// The handles of `tool`, in draw order.
    pub fn handles(&self, view: &View<'_>, tool: Tool) -> Vec<Handle> {
        if !self.supports(tool) {
            return Vec::new();
        }
        let per_axis = matches!(self, Self::Pose(pose) if pose.scales_per_axis());
        let mut out = handles(view, tool, self.origin(), self.axes(tool), per_axis);
        if let (Self::Anchors(anchors), Tool::Move) = (self, tool) {
            out.extend(anchors.spots(view));
        }
        out
    }

    /// This subject once `part` is pressed: the spot of an anchor chooses that anchor.
    pub fn pressed(mut self, part: Part) -> Self {
        if let (Self::Anchors(anchors), Part::Spot(n)) = (&mut self, part) {
            if anchors.grab != AnchorGrab::Both {
                anchors.grab = if n == 0 { AnchorGrab::A } else { AnchorGrab::B };
            }
        }
        self
    }

    /// This subject with `delta` applied.
    pub fn apply(&self, delta: Delta) -> Self {
        match (self, delta) {
            (Self::Pose(pose), _) => Self::Pose(pose.apply(delta)),
            (Self::Anchors(anchors), Delta::Move(by)) => Self::Anchors(anchors.moved(by)),
            (Self::Anchors(_), _) => *self,
        }
    }

    /// The `(component, path, value)` edits that turn `before` into `self`.
    pub fn writes(&self, before: &Self) -> Vec<(&'static str, &'static str, Value)> {
        match (self, before) {
            (Self::Pose(now), Self::Pose(before)) => now.writes(before),
            (Self::Anchors(now), Self::Anchors(before)) => {
                let changed = ["anchor_a", "anchor_b"].into_iter().zip(now.local.into_iter().zip(before.local)).filter(|(_, (now, before))| now != before);
                let anchors = changed.map(|(path, (now, _))| (JOINT, path, Value::Vec3(now)));
                let length = now.length.filter(|_| now.length != before.length).map(|length| (JOINT, "length", Value::Fixed(length)));
                anchors.chain(length).collect()
            }
            _ => Vec::new(),
        }
    }
}
