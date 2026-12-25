//! Which entity and body pose each scene GUID has, also while the editor queries the rows again.
//!
//! Every edit makes [`Editor::yard_rows_coherent`] false until the new rows arrive, and a drag
//! keeps it false until the release. The last coherent map stays in use during that gap, but only
//! in Edit mode and only while the frame still holds the same entities.
use crate::{editor::Editor, model::Mode};
use orr_ecs::Entity;
use orr_view::{Style3, Transform3};
use std::{
    borrow::Cow,
    cell::RefCell,
    collections::BTreeMap,
    rc::Rc,
    time::{Duration, Instant},
};

/// How long a map stays in use without a coherent answer, outside an edit gesture.
const LONGEST_HOLD: Duration = Duration::from_secs(1);

type Entities = Rc<BTreeMap<String, Entity>>;

pub(super) struct BoundRows<'a> {
    entities: Entities,
    poses: Cow<'a, [(Entity, Transform3)]>,
}

impl BoundRows<'_> {
    pub(super) fn entity(&self, guid: &str) -> Option<Entity> {
        self.entities.get(guid).copied()
    }

    pub(super) fn pose(&self, entity: Entity) -> Option<Transform3> {
        self.poses.iter().find(|(other, _)| *other == entity).map(|(_, pose)| *pose)
    }
}

/// The last coherent Edit frame. It is copied again only when the frame or the rows change.
struct Held {
    entities: Entities,
    poses: Vec<(Entity, Transform3)>,
    shapes: Vec<(Entity, Style3)>,
    /// Tick and checksum of the copied frame.
    frame: (u64, u64),
    scene_load: u64,
    despawns_sent: u64,
    alive: u32,
    refreshed: Instant,
}

impl Held {
    fn capture(editor: &Editor, entities: Entities) -> Option<Self> {
        Some(Self {
            entities,
            poses: editor.yard_frame().poses.clone(),
            shapes: shapes(editor),
            frame: frame_key(editor)?,
            scene_load: editor.scene_load_epoch(),
            despawns_sent: editor.despawns_sent(),
            alive: edit_entity_count(editor)?,
            refreshed: Instant::now(),
        })
    }

    fn holds(&self, editor: &Editor, entities: &Entities) -> bool {
        Rc::ptr_eq(&self.entities, entities)
            && frame_key(editor) == Some(self.frame)
            && self.scene_load == editor.scene_load_epoch()
            && self.despawns_sent == editor.despawns_sent()
            && edit_entity_count(editor) == Some(self.alive)
    }

    fn still_fits(&self, editor: &Editor, queried: &Entities) -> bool {
        let same_entities = editor.down().is_none()
            && self.scene_load == editor.scene_load_epoch()
            && self.despawns_sent == editor.despawns_sent()
            && edit_entity_count(editor) == Some(self.alive)
            && self.same_handles(editor);
        // The open transaction of an own gesture keeps every other writer out, and the gesture
        // itself only patches fields.
        same_entities && (editor.in_gesture() || self.unchanged_outside_selection(editor, queried))
    }

    fn same_handles(&self, editor: &Editor) -> bool {
        let frame = editor.yard_frame();
        self.shapes.iter().map(|(entity, _)| *entity).eq(frame.items.iter().map(|item| item.entity))
            && self.poses.iter().map(|(entity, _)| *entity).eq(frame.poses.iter().map(|(entity, _)| *entity))
    }

    // A frame carries no GUIDs. A despawn and spawn in one step can reuse every handle, so the
    // looks of the entities that nobody here edits must match too.
    fn unchanged_outside_selection(&self, editor: &Editor, queried: &Entities) -> bool {
        let selected: Vec<Entity> = editor
            .selected_guids()
            .iter()
            .filter_map(|guid| self.entities.get(&guid.to_string()).copied())
            .collect();
        let same_shapes = self
            .shapes
            .iter()
            .zip(&editor.yard_frame().items)
            .all(|((entity, style), item)| selected.contains(entity) || *style == item.style);
        same_shapes && self.entities == *queried && self.refreshed.elapsed() < LONGEST_HOLD
    }

    fn follow(&mut self, editor: &Editor) {
        if let Some(frame) = frame_key(editor).filter(|frame| *frame != self.frame) {
            self.frame = frame;
            self.poses.clone_from(&editor.yard_frame().poses);
            self.shapes = shapes(editor);
        }
        self.refreshed = Instant::now();
    }
}

#[derive(Default)]
struct State {
    /// The map of the queried rows, with the scene load and rows version it was built from.
    queried: Option<((u64, u64), Entities)>,
    held: Option<Held>,
}

impl State {
    fn queried(&mut self, editor: &Editor) -> Entities {
        let key = (editor.scene_load_epoch(), editor.rows_version());
        match &self.queried {
            Some((built, entities)) if *built == key => entities.clone(),
            _ => {
                let entities = queried_entities(editor);
                self.queried = Some((key, entities.clone()));
                entities
            }
        }
    }

    fn remember(&mut self, editor: &Editor, entities: &Entities) {
        match &mut self.held {
            Some(held) if held.holds(editor, entities) => held.refreshed = Instant::now(),
            _ => self.held = Held::capture(editor, entities.clone()),
        }
    }
}

#[derive(Default)]
pub(super) struct RowHold(RefCell<State>);

impl RowHold {
    /// The map to draw bound models with, or `None` when no map is safe to use.
    pub(super) fn rows<'a>(&self, editor: &'a Editor) -> Option<BoundRows<'a>> {
        let mut state = self.0.borrow_mut();
        let queried = state.queried(editor);
        let current = Cow::Borrowed(editor.yard_frame().poses.as_slice());
        if editor.yard_rows_coherent() {
            state.remember(editor, &queried);
            return Some(BoundRows { entities: queried, poses: current });
        }
        if !state.held.as_ref().is_some_and(|held| held.still_fits(editor, &queried)) {
            state.held = None;
        }
        let held = state.held.as_mut()?;
        if editor.in_gesture() {
            held.follow(editor);
            return Some(BoundRows { entities: held.entities.clone(), poses: current });
        }
        Some(BoundRows { entities: held.entities.clone(), poses: Cow::Owned(held.poses.clone()) })
    }
}

/// The entity count of an Edit frame. Play, seek and a frame not yet back from Play give `None`.
fn edit_entity_count(editor: &Editor) -> Option<u32> {
    let snapshot = editor.snapshot()?;
    (editor.mode() == Mode::Edit && snapshot.timeline().is_none()).then(|| snapshot.predicted().alive_count())
}

fn frame_key(editor: &Editor) -> Option<(u64, u64)> {
    Some((editor.snapshot()?.tick(), editor.checksum()))
}

fn shapes(editor: &Editor) -> Vec<(Entity, Style3)> {
    editor.yard_frame().items.iter().map(|item| (item.entity, item.style)).collect()
}

fn queried_entities(editor: &Editor) -> Entities {
    Rc::new(
        editor
            .rows()
            .iter()
            .filter_map(|row| Some((row.guid.as_ref()?.to_string(), row.entity)))
            .collect(),
    )
}
