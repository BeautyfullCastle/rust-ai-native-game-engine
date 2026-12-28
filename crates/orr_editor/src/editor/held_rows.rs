//! Which entity, body pose and collider each scene GUID has, also while the editor queries the rows again.
//!
//! Every edit makes [`Editor::yard_rows_coherent`] false until the new rows arrive, and a drag
//! keeps it false until the release. The last coherent map stays in use during that gap, but only
//! in Edit mode and only while the frame still holds the same entities.
use super::Editor;
use crate::model::{EntityRow, Mode, Target};
use orr_ecs::Entity;
use orr_view::{RenderItem3, Transform3};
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

pub(crate) struct BoundRows<'a> {
    entities: Entities,
    #[cfg_attr(not(feature = "models"), allow(dead_code))]
    poses: Cow<'a, [(Entity, Transform3)]>,
    items: Cow<'a, [RenderItem3]>,
}

impl BoundRows<'_> {
    pub(crate) fn entity(&self, guid: &str) -> Option<Entity> {
        self.entities.get(guid).copied()
    }

    #[cfg(feature = "models")]
    pub(crate) fn pose(&self, entity: Entity) -> Option<Transform3> {
        self.poses.iter().find(|(other, _)| *other == entity).map(|(_, pose)| *pose)
    }

    pub(crate) fn item(&self, entity: Entity) -> Option<RenderItem3> {
        self.items.iter().find(|item| item.entity == entity).copied()
    }
}

/// The last coherent Edit frame. It is copied again only when the frame or the rows change.
struct Held {
    entities: Entities,
    poses: Vec<(Entity, Transform3)>,
    items: Vec<RenderItem3>,
    /// Tick and checksum of the copied frame.
    frame: (u64, u64),
    scene_load: u64,
    despawns_sent: u64,
    alive: u32,
    refreshed: Instant,
}

impl Held {
    fn capture(editor: &Editor, entities: Entities) -> Option<Self> {
        let alive = edit_entity_count(editor)?;
        let frame = frame_key(editor)?;
        Some(Self {
            entities,
            poses: editor.yard_frame().poses.clone(),
            items: editor.yard_frame().items.clone(),
            frame,
            scene_load: editor.scene_load_epoch(),
            despawns_sent: editor.despawns_sent(),
            alive,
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
        self.items.iter().map(|item| item.entity).eq(frame.items.iter().map(|item| item.entity))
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
            .items
            .iter()
            .zip(&editor.yard_frame().items)
            .all(|(held, item)| selected.contains(&held.entity) || held.style == item.style);
        same_shapes && self.entities == *queried && self.refreshed.elapsed() < LONGEST_HOLD
    }

    fn follow(&mut self, editor: &Editor) {
        if let Some(frame) = frame_key(editor).filter(|frame| *frame != self.frame) {
            self.frame = frame;
            self.poses.clone_from(&editor.yard_frame().poses);
            self.items.clone_from(&editor.yard_frame().items);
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
                let entities = entities_of(editor.rows());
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
    /// The map to draw with, or `None` when no map is safe to use.
    fn rows<'a>(&self, editor: &'a Editor) -> Option<BoundRows<'a>> {
        let mut state = self.0.borrow_mut();
        let queried = state.queried(editor);
        let current = |entities| BoundRows {
            entities,
            poses: Cow::Borrowed(editor.yard_frame().poses.as_slice()),
            items: Cow::Borrowed(editor.yard_frame().items.as_slice()),
        };
        if editor.yard_rows_coherent() {
            state.remember(editor, &queried);
            return Some(current(queried));
        }
        if !state.held.as_ref().is_some_and(|held| held.still_fits(editor, &queried)) {
            state.held = None;
        }
        let held = state.held.as_mut()?;
        if editor.in_gesture() {
            held.follow(editor);
            return Some(current(held.entities.clone()));
        }
        Some(BoundRows { entities: held.entities.clone(), poses: Cow::Owned(held.poses.clone()), items: Cow::Owned(held.items.clone()) })
    }
}

impl Editor {
    pub(crate) fn bound_rows(&self) -> Option<BoundRows<'_>> {
        self.row_hold.rows(self)
    }

    /// The rows to draw bound models with: those of a previewed proposal in 3D, else [`Editor::bound_rows`].
    #[cfg(feature = "models")]
    pub(crate) fn shown_rows(&self) -> Option<BoundRows<'_>> {
        let Some((preview, yard)) = self.staged().and_then(|p| Some((p, p.yard.as_ref()?))) else { return self.bound_rows() };
        Some(BoundRows {
            entities: entities_of(&preview.rows),
            poses: Cow::Borrowed(yard.poses.as_slice()),
            items: Cow::Borrowed(yard.items.as_slice()),
        })
    }

    /// The collider of the selected entity, as the 3D viewport outlines it.
    pub fn selected_item(&self) -> Option<RenderItem3> {
        // Read with nothing selected too, so that a map is held before the first edit.
        let rows = self.bound_rows()?;
        let entity = match self.selection()? {
            Target::Guid(guid) => rows.entity(&guid.to_string())?,
            // A bare handle can be reused, so only current rows may name it.
            Target::Entity(entity) => self.yard_rows_coherent().then_some(*entity)?,
        };
        rows.item(entity)
    }

    /// The selected entity for light markers, which the hold cannot check: current rows or an own gesture.
    pub(crate) fn marked_entity(&self) -> Option<Entity> {
        if self.yard_rows_coherent() {
            return self.entity_of(self.selection()?);
        }
        if !self.in_gesture() {
            return None;
        }
        let Target::Guid(guid) = self.selection()? else { return None };
        self.bound_rows()?.entity(&guid.to_string())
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

fn entities_of(rows: &[EntityRow]) -> Entities {
    Rc::new(
        rows.iter()
            .filter_map(|row| Some((row.guid.as_ref()?.to_string(), row.entity)))
            .collect(),
    )
}
