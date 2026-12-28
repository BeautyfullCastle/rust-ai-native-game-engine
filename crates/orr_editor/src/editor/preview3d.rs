//! The staged scene of a previewed proposal in the 3D viewport, of a hosted game with bodies or of the 3D yards.

use std::collections::BTreeMap;

use orr_ecs::Entity;
use orr_gfx_view::PlacedJoint;
use orr_reflect::Guid;
use orr_render::RenderList3D;
use orr_view::{Quat, RenderItem3, Shape3, Style3, Transform3, Vec3};

use super::Editor;
use crate::model::{EntityRow, Target};
use crate::viewport::{joint_marks, preview_marks, PREVIEW_ADDED, PREVIEW_CHANGED, PREVIEW_GHOST};
use crate::viewport3d::YardFrame;

/// The most entities one proposal marks: a mark can take a hundred lines.
const MARK_LIMIT: usize = 512;
/// Half the size of the box around an entity without a shape, such as a light.
const POINT_HALF: f32 = 0.35;
const SELECTED: [f32; 4] = [1.0, 0.85, 0.2, 1.0];

/// An outline the viewport draws over the staged scene.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Mark3d {
    /// The shape to outline.
    pub item: RenderItem3,
    /// From the old place to the new one, on the old place of an entity that moved.
    pub way: Option<([f32; 3], [f32; 3])>,
    /// Line color.
    pub color: [f32; 4],
}

/// Where a frame draws its entities, by GUID.
struct Places<'a> {
    yard: &'a YardFrame,
    entities: BTreeMap<&'a Guid, Entity>,
    items: BTreeMap<Entity, &'a RenderItem3>,
}

impl<'a> Places<'a> {
    fn new(yard: &'a YardFrame, rows: &'a [EntityRow]) -> Self {
        Self {
            yard,
            entities: rows.iter().filter_map(|row| Some((row.guid.as_ref()?, row.entity))).collect(),
            items: yard.items.iter().map(|item| (item.entity, item)).collect(),
        }
    }

    /// The shape of an entity, or a box around a body or light without one.
    fn of(&self, guid: &Guid) -> Option<RenderItem3> {
        let entity = *self.entities.get(guid)?;
        if let Some(item) = self.items.get(&entity) {
            return Some(**item);
        }
        let pose = self.yard.poses.iter().find(|(other, _)| *other == entity).map(|(_, pose)| *pose);
        let transform = pose.or_else(|| {
            let light = self.yard.look.as_ref()?.lights.iter().find(|light| light.entity == entity)?;
            let [x, y, z] = light.light.position;
            Some(Transform3::new(Vec3::new(x, y, z), Quat::IDENTITY))
        })?;
        Some(RenderItem3 { entity, transform, style: Style3::new(Shape3::Box { half: [POINT_HALF; 3] }, [1.0; 3]) })
    }
}

impl Editor {
    /// The staged scene of the previewed proposal in 3D, once it has arrived.
    pub fn staged_yard(&self) -> Option<&YardFrame> {
        self.staged()?.yard.as_ref()
    }

    /// What the 3D viewport draws: the staged scene of a previewed proposal, else the scene itself.
    pub fn shown_yard_frame(&self) -> &YardFrame {
        self.staged_yard().unwrap_or(&self.yard_frame)
    }

    /// The outlines that say what the previewed proposal changes, in the colors of the 2D view.
    pub fn preview_marks3d(&self) -> Vec<Mark3d> {
        let Some((preview, staged)) = self.staged().and_then(|p| Some((p, p.yard.as_ref()?))) else { return Vec::new() };
        let (staged, base) = (Places::new(staged, &preview.rows), Places::new(&self.yard_frame, &self.rows));
        let (new, old) = (|guid: &Guid| staged.of(guid), |guid: &Guid| base.of(guid));
        let mark = |item, color| Mark3d { item, way: None, color };
        let mut marks = Vec::new();
        if let Some(detail) = self.details.get(&preview.id) {
            let (changed, added, removed) = preview_marks(&detail.summary);
            for guid in changed.iter().take(MARK_LIMIT) {
                let (new, old) = (new(guid), old(guid));
                marks.extend(new.map(|item| mark(item, PREVIEW_CHANGED)));
                // An entity that lost its body has only its old place.
                let Some(old) = old.filter(|old| new.is_none_or(|new| new.transform != old.transform || new.style.shape != old.style.shape)) else { continue };
                let way = new.map(|new| (old.transform.pos.to_array(), new.transform.pos.to_array())).filter(|(from, to)| from != to);
                marks.push(Mark3d { item: old, way, color: PREVIEW_GHOST });
            }
            marks.extend(added.iter().take(MARK_LIMIT).filter_map(new).map(|item| mark(item, PREVIEW_ADDED)));
            marks.extend(removed.iter().take(MARK_LIMIT).filter_map(old).map(|item| mark(item, PREVIEW_GHOST)));
        }
        if let Some(Target::Guid(guid)) = &self.selection {
            // The outline of a change says more than the one of the selection.
            let selected = new(guid).filter(|item| marks.iter().all(|mark| mark.item.entity != item.entity || mark.color == PREVIEW_GHOST));
            marks.extend(selected.map(|item| mark(item, SELECTED)));
        }
        marks
    }

    /// Draws the joints of the previewed proposal at their staged places, with the marks of the 2D
    /// view: changed, added, and a ghost at the old place or of a joint that is gone.
    pub fn draw_preview_joints(&self, list: &mut RenderList3D) {
        fn joints(yard: &YardFrame) -> &[PlacedJoint] {
            yard.look.as_ref().map_or(&[], |look| &look.joints)
        }
        let Some((preview, staged)) = self.staged().and_then(|p| Some((p, p.yard.as_ref()?))) else { return };
        let (changed, added, removed) = self.details.get(&preview.id).map(|detail| preview_marks(&detail.summary)).unwrap_or_default();
        let selected = match &self.selection {
            Some(Target::Guid(guid)) => preview.rows.iter().find(|row| row.guid.as_ref() == Some(guid)).map(|row| row.entity),
            _ => None,
        };
        let place = |joint: &PlacedJoint| (joint.entity, (joint.anchor_a, joint.anchor_b, joint.axis));
        for mark in joint_marks((joints(staged), &preview.rows), (joints(&self.yard_frame), &self.rows), [&changed, &added, &removed], selected, place) {
            mark.joint.draw(list, mark.width, mark.color, mark.axis_color);
        }
    }
}
