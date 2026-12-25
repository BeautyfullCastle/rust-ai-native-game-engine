//! Which entity and body pose each scene GUID has, also while the editor queries the rows again.
//!
//! Every edit makes [`Editor::yard_rows_coherent`] false until the new rows arrive, and a drag
//! keeps it false until the release. The last coherent map stays in use during that gap, but only
//! in Edit mode and only while the frame still holds the same entities.
use crate::{editor::Editor, model::Mode};
use orr_ecs::Entity;
use orr_view::{Style3, Transform3};
use std::{
    cell::RefCell,
    collections::BTreeMap,
    time::{Duration, Instant},
};

/// How long a map stays in use without a coherent answer, outside an edit gesture.
const LONGEST_HOLD: Duration = Duration::from_secs(1);

#[derive(Clone)]
pub(super) struct BoundRows {
    entities: BTreeMap<String, Entity>,
    poses: Vec<(Entity, Transform3)>,
}

impl BoundRows {
    fn queried(editor: &Editor) -> Self {
        Self {
            entities: queried_entities(editor),
            poses: editor.yard_frame().poses.clone(),
        }
    }

    pub(super) fn entity(&self, guid: &str) -> Option<Entity> {
        self.entities.get(guid).copied()
    }

    pub(super) fn pose(&self, entity: Entity) -> Option<Transform3> {
        self.poses.iter().find(|(other, _)| *other == entity).map(|(_, pose)| *pose)
    }
}

struct Held {
    rows: BoundRows,
    scene_load: u64,
    despawns_sent: u64,
    alive: u32,
    shapes: Vec<(Entity, Style3)>,
    refreshed: Instant,
}

impl Held {
    fn capture(editor: &Editor, rows: BoundRows) -> Option<Self> {
        Some(Self {
            rows,
            scene_load: editor.scene_load_epoch(),
            despawns_sent: editor.despawns_sent(),
            alive: edit_entity_count(editor)?,
            shapes: shapes(editor),
            refreshed: Instant::now(),
        })
    }

    fn still_fits(&self, editor: &Editor) -> bool {
        let same_entities = editor.down().is_none()
            && self.scene_load == editor.scene_load_epoch()
            && self.despawns_sent == editor.despawns_sent()
            && edit_entity_count(editor) == Some(self.alive)
            && self.same_handles(editor);
        // The open transaction of an own gesture keeps every other writer out, and the gesture
        // itself only patches fields.
        same_entities && (editor.in_gesture() || self.unchanged_outside_selection(editor))
    }

    fn same_handles(&self, editor: &Editor) -> bool {
        let frame = editor.yard_frame();
        self.shapes.iter().map(|(entity, _)| *entity).eq(frame.items.iter().map(|item| item.entity))
            && self.rows.poses.iter().map(|(entity, _)| *entity).eq(frame.poses.iter().map(|(entity, _)| *entity))
    }

    // A frame carries no GUIDs. A despawn and spawn in one step can reuse every handle, so the
    // looks of the entities that nobody here edits must match too.
    fn unchanged_outside_selection(&self, editor: &Editor) -> bool {
        let selected: Vec<Entity> = editor
            .selected_guids()
            .iter()
            .filter_map(|guid| self.rows.entity(&guid.to_string()))
            .collect();
        let same_shapes = self
            .shapes
            .iter()
            .zip(&editor.yard_frame().items)
            .all(|((entity, style), item)| selected.contains(entity) || *style == item.style);
        same_shapes && self.rows.entities == queried_entities(editor) && self.refreshed.elapsed() < LONGEST_HOLD
    }

    fn follow(&mut self, editor: &Editor) {
        self.rows.poses = editor.yard_frame().poses.clone();
        self.shapes = shapes(editor);
        self.refreshed = Instant::now();
    }
}

#[derive(Default)]
pub(super) struct RowHold(RefCell<Option<Held>>);

impl RowHold {
    /// The map to draw bound models with, or `None` when no map is safe to use.
    pub(super) fn rows(&self, editor: &Editor) -> Option<BoundRows> {
        let mut held = self.0.borrow_mut();
        if editor.yard_rows_coherent() {
            let rows = BoundRows::queried(editor);
            *held = Held::capture(editor, rows.clone());
            return Some(rows);
        }
        if !held.as_ref().is_some_and(|previous| previous.still_fits(editor)) {
            *held = None;
        }
        let previous = held.as_mut()?;
        if editor.in_gesture() {
            previous.follow(editor);
        }
        Some(previous.rows.clone())
    }
}

/// The entity count of an Edit frame. Play, seek and a frame not yet back from Play give `None`.
fn edit_entity_count(editor: &Editor) -> Option<u32> {
    let snapshot = editor.snapshot()?;
    (editor.mode() == Mode::Edit && snapshot.timeline().is_none()).then(|| snapshot.predicted().alive_count())
}

fn shapes(editor: &Editor) -> Vec<(Entity, Style3)> {
    editor.yard_frame().items.iter().map(|item| (item.entity, item.style)).collect()
}

fn queried_entities(editor: &Editor) -> BTreeMap<String, Entity> {
    editor
        .rows()
        .iter()
        .filter_map(|row| Some((row.guid.as_ref()?.to_string(), row.entity)))
        .collect()
}
