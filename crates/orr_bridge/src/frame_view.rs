use orr_ecs::{Component, Entity, Frame, FrameList};

/// A read-only window onto one sim [`Frame`].
///
/// The view layer may query components but has no way to change them: this
/// type wraps a shared reference and exposes only `&self` methods. The
/// underlying frame is also kept behind an `Arc` inside [`crate::Snapshot`],
/// so it cannot be reached mutably even by cloning the snapshot.
///
/// ```compile_fail
/// use orr_bridge::FrameView;
/// fn mutate(view: FrameView<'_>, e: orr_ecs::Entity) {
///     // There is no `get_mut`, `add`, `spawn` or `frame_mut` on `FrameView`.
///     let _ = view.get_mut::<u32>(e);
/// }
/// ```
#[derive(Clone, Copy)]
pub struct FrameView<'a> {
    frame: &'a Frame,
}

impl<'a> FrameView<'a> {
    pub(crate) fn new(frame: &'a Frame) -> Self {
        Self { frame }
    }

    /// A read-only window onto a frame that does not come from a snapshot:
    /// a host that holds a `Frame` itself and runs view-side code on it
    /// (the view stream of `orr_viewstream`, an editor viewport). It grants
    /// exactly what a snapshot's view does: reads only.
    pub fn of(frame: &'a Frame) -> Self {
        Self { frame }
    }

    /// The sim tick this frame is the state of.
    pub fn tick(&self) -> u64 {
        self.frame.tick()
    }

    /// Whether `e` is alive. A stale handle (same index, older version) is not.
    pub fn exists(&self, e: Entity) -> bool {
        self.frame.exists(e)
    }

    pub fn alive_count(&self) -> u32 {
        self.frame.alive_count()
    }

    /// Whether the game of this frame registered the component type `T`.
    /// View code that serves several games asks before it reads an optional type.
    pub fn registers<T: Component>(&self) -> bool {
        self.frame.registry().component_id::<T>().is_some()
    }

    /// `e`'s component `T`, if it has one. Panics if `T` is not registered.
    pub fn get<T: Component>(&self, e: Entity) -> Option<&'a T> {
        self.frame.get::<T>(e)
    }

    pub fn has<T: Component>(&self, e: Entity) -> bool {
        self.frame.has::<T>(e)
    }

    pub fn count<T: Component>(&self) -> u32 {
        self.frame.count::<T>()
    }

    /// Every `T`, in the deterministic dense order of the sim: the owning
    /// entities and the values, as parallel slices.
    pub fn dense<T: Component>(&self) -> (&'a [Entity], &'a [T]) {
        self.frame.dense::<T>()
    }

    /// Iterates `(entity, &T)` for every entity that has `T`.
    pub fn iter<T: Component>(&self) -> impl Iterator<Item = (Entity, &'a T)> {
        let (entities, data) = self.frame.dense::<T>();
        entities.iter().copied().zip(data.iter())
    }

    /// A singleton value. Panics if `T` is not a registered singleton.
    pub fn singleton<T: Component>(&self) -> &'a T {
        self.frame.singleton::<T>()
    }

    /// A read-only optional singleton, including across differing game profiles.
    pub fn try_singleton<T: Component>(&self) -> Option<&'a T> {
        self.frame.registry().singleton_id::<T>()?;
        Some(self.frame.singleton::<T>())
    }

    /// Immutable values in a frame-owned list. This grants no allocation or mutation.
    pub fn list<T: Component>(&self, list: FrameList<T>) -> &'a [T] {
        self.frame.list(list)
    }

    /// The number of the level that is played, the first is 0 (see [`orr_ecs::level`]).
    pub fn level(&self) -> u32 {
        orr_ecs::level::current(self.frame)
    }

    /// How many levels the game has, 0 for a game that does not register levels.
    pub fn level_count(&self) -> u32 {
        orr_ecs::level::count(self.frame)
    }

    /// `map` with the tiles that the rules changed (see [`orr_sim::TileMap::now`]). `View2D::tile_map` of `orr_app` does
    /// this by itself. It copies all letters of the map.
    pub fn tiles(&self, map: &orr_sim::TileMap) -> orr_sim::TileMap<orr_sim::ChangedTiles> {
        map.now(self.frame)
    }

    /// The frame checksum (xxh3), for tests and desync diagnostics.
    pub fn checksum(&self) -> u64 {
        self.frame.checksum()
    }

    /// The frame as bytes (`Frame::to_bytes`: tick, components, singletons, lists and the frame
    /// checksum), for a save file. Reading it changes nothing.
    pub fn to_bytes(&self) -> Vec<u8> {
        self.frame.to_bytes()
    }
}

#[cfg(test)]
mod tests {
    use super::*;
    #[test]
    fn optional_singleton_handles_present_absent_and_component_only_types() {
        let mut registry = orr_ecs::ComponentRegistryBuilder::new();
        registry.register_singleton::<u32>("present");
        registry.register_component::<u64>("component_only");
        let mut frame = Frame::new(registry.build());
        frame.set_singleton(17_u32);
        let before = frame.to_bytes();
        let view = FrameView::of(&frame);
        assert_eq!(view.try_singleton::<u32>(), Some(&17));
        assert_eq!(view.try_singleton::<u64>(), None);
        assert_eq!(view.try_singleton::<i32>(), None);
        assert_eq!(frame.to_bytes(), before);
    }
    #[test]
    fn frame_list_view_reads_without_changing_authority() {
        let mut registry = orr_ecs::ComponentRegistryBuilder::new();
        registry.register_list::<u32>("values");
        let mut frame = Frame::new(registry.build());
        let list = frame.alloc_list::<u32>();
        frame.list_push(list, 17);
        let before = frame.to_bytes();
        assert_eq!(FrameView::of(&frame).list(list), &[17]);
        assert_eq!(frame.to_bytes(), before);
    }
}
