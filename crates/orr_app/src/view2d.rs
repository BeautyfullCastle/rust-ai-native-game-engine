//! What a game tells the default 2D renderer: which entities to draw and how, what
//! lies behind them, and where the camera looks.

use std::rc::Rc;

use crate::camera_delay::CameraDelay;
use crate::shake::shaken;
use crate::tiles::{add_tiles, Tile, TileLook};
use crate::trail::{Trail, Trails};
use orr_bridge::FrameView;
use orr_ecs::Entity;
use orr_render::{extract_items, Camera, RenderList};
use orr_sim::{TileChange, TileMap};
use orr_view::{Extracted, Extractor, Picture, RenderItem, Shape, Style, Transform2, Vec2, ViewWorld};

/// The game's 2D look. The [`Extractor`] part reads drawable entities out of a sim
/// frame (shape, color, and how the entity is smoothed between ticks).
/// The methods below add the rest of the picture. All of them only read the frame.
pub trait View2D: Extractor {
    /// Where the camera looks in the newest predicted frame.
    fn camera(&self, frame: FrameView<'_>) -> Camera;

    /// The camera of one picture. `drawn` holds its entities at their smoothed places, so a camera
    /// that follows one moves as smoothly as it does. A place out of `frame` moves only once per tick,
    /// and the followed entity would shake on the screen. By default [`View2D::camera`].
    ///
    /// ```
    /// # use orr_app::{Camera, Entity, Extracted, Extractor, FrameView, RenderItem, View2D};
    /// # struct Look { hero: Entity }
    /// # impl Extractor for Look { fn extract(&self, _: FrameView<'_>, _: &mut Vec<Extracted>) {} }
    /// # impl View2D for Look {
    /// # fn camera(&self, _: FrameView<'_>) -> Camera { Camera::new([0.0, 0.0], 5.0) }
    /// fn follow_camera(&self, frame: FrameView<'_>, drawn: &[RenderItem]) -> Camera {
    ///     match drawn.iter().find(|item| item.entity == self.hero) {
    ///         Some(hero) => Camera::new([hero.transform.pos.x, hero.transform.pos.y], 5.0),
    ///         None => self.camera(frame), // the hero is gone
    ///     }
    /// }
    /// # }
    /// ```
    fn follow_camera(&self, frame: FrameView<'_>, drawn: &[RenderItem]) -> Camera {
        let _ = drawn;
        self.camera(frame)
    }

    /// The part of the world that the picture stays inside: `[[left, bottom], [right, top]]`. The camera of
    /// [`View2D::follow_camera`] is moved so that nothing outside shows, whatever the shape of the window.
    /// Where the window shows more than the whole part, the part is in the middle. The zoom never changes.
    /// `f32::INFINITY` leaves a side open. By default `None`: the camera goes anywhere.
    ///
    /// ```
    /// # use orr_app::{Camera, Extracted, Extractor, FrameView, View2D};
    /// # struct Look;
    /// # impl Extractor for Look { fn extract(&self, _: FrameView<'_>, _: &mut Vec<Extracted>) {} }
    /// # impl View2D for Look {
    /// # fn camera(&self, _: FrameView<'_>) -> Camera { Camera::new([0.0, 0.0], 5.0) }
    /// fn camera_bounds(&self, _frame: FrameView<'_>) -> Option<[[f32; 2]; 2]> {
    ///     Some([[-20.0, -10.0], [20.0, 10.0]]) // a level 40 wide and 20 high
    /// }
    /// # }
    /// ```
    fn camera_bounds(&self, frame: FrameView<'_>) -> Option<[[f32; 2]; 2]> {
        let _ = frame;
        None
    }

    /// How many seconds late the camera comes after the place that [`View2D::follow_camera`] gives: it starts softly when
    /// the followed entity does, and comes to rest after it. 0.1 to 0.3 is usual. Only the place is late, the zoom
    /// is not. The camera jumps to its place at the start, after a restart and after a load. It stays inside
    /// [`View2D::camera_bounds`]. By default 0: the camera is never late.
    ///
    /// ```
    /// # use orr_app::{Camera, Extracted, Extractor, FrameView, View2D};
    /// # struct Look;
    /// # impl Extractor for Look { fn extract(&self, _: FrameView<'_>, _: &mut Vec<Extracted>) {} }
    /// # impl View2D for Look {
    /// # fn camera(&self, _: FrameView<'_>) -> Camera { Camera::new([0.0, 0.0], 5.0) }
    /// fn camera_delay(&self, _frame: FrameView<'_>) -> f32 {
    ///     0.15
    /// }
    /// # }
    /// ```
    fn camera_delay(&self, frame: FrameView<'_>) -> f32 {
        let _ = frame;
        0.0
    }

    /// What lies in front where entities overlap: an entity with a higher number is drawn over one with a lower number.
    /// Equal numbers keep the order of the entity ids, and so does everything by default (0). `item` is at its
    /// smoothed place. `frame` may not hold its entity any more. NaN counts as 0. Called once per entity and picture.
    ///
    /// ```
    /// # use orr_app::{Camera, Entity, Extracted, Extractor, FrameView, RenderItem, View2D};
    /// # struct Look { hero: Entity }
    /// # impl Extractor for Look { fn extract(&self, _: FrameView<'_>, _: &mut Vec<Extracted>) {} }
    /// # impl View2D for Look {
    /// # fn camera(&self, _: FrameView<'_>) -> Camera { Camera::new([0.0, 0.0], 5.0) }
    /// fn draw_order(&self, _frame: FrameView<'_>, item: &RenderItem) -> f32 {
    ///     if item.entity == self.hero { 1.0 } else { 0.0 } // the hero is never hidden
    /// }
    /// # }
    /// ```
    ///
    /// In a game seen from above, `-item.transform.pos.y` puts what is lower on the screen in front.
    fn draw_order(&self, frame: FrameView<'_>, item: &RenderItem) -> f32 {
        let _ = (frame, item);
        0.0
    }

    /// The dots that the entity of `item` leaves behind (see [`Trail`]). `None` stops them, and the ones that are out
    /// vanish in their time. They lie under every entity with the same [`View2D::draw_order`], and over those with a
    /// lower one. Called once per entity and picture while the game runs. By default no entity has a trail.
    ///
    /// ```
    /// # use orr_app::{Camera, Entity, Extracted, Extractor, FrameView, RenderItem, Trail, View2D};
    /// # struct Look { rocket: Entity }
    /// # impl Extractor for Look { fn extract(&self, _: FrameView<'_>, _: &mut Vec<Extracted>) {} }
    /// # impl View2D for Look {
    /// # fn camera(&self, _: FrameView<'_>) -> Camera { Camera::new([0.0, 0.0], 5.0) }
    /// fn trail(&self, _frame: FrameView<'_>, item: &RenderItem) -> Option<Trail> {
    ///     (item.entity == self.rocket).then(|| Trail::new([1.0, 0.6, 0.2]).from([-0.5, 0.0, 0.0]))
    /// }
    /// # }
    /// ```
    fn trail(&self, frame: FrameView<'_>, item: &RenderItem) -> Option<Trail> {
        let _ = (frame, item);
        None
    }

    /// Items drawn below every extracted entity (floor, background). None by default.
    fn backdrop(&self, frame: FrameView<'_>, out: &mut Vec<RenderItem>) {
        let _ = (frame, out);
    }

    /// The level drawn with letters that lies over the backdrop and below every entity (see [`TileMap`]). Give the rules
    /// the same one. Tiles that they changed with [`TileMap::set`] are drawn changed. [`View2D::tile`] says how its letters
    /// look. By default there is none.
    ///
    /// ```
    /// # use orr_app::{Camera, Extracted, Extractor, FrameView, Picture, Tile, TileLook, View2D};
    /// # use orr_sim::{TileMap, FP};
    /// # struct Look;
    /// # impl Extractor for Look { fn extract(&self, _: FrameView<'_>, _: &mut Vec<Extracted>) {} }
    /// const CAVE: TileMap = TileMap::new(&["####", "#..#", "####"], FP::ONE);
    ///
    /// # impl View2D for Look {
    /// # fn camera(&self, _: FrameView<'_>) -> Camera { Camera::new([0.0, 0.0], 5.0) }
    /// fn tile_map(&self, _frame: FrameView<'_>) -> Option<TileMap> {
    ///     Some(CAVE) // or `LEVELS[frame.level() as usize]`
    /// }
    ///
    /// fn tile(&self, _frame: FrameView<'_>, tile: Tile) -> Option<TileLook> {
    ///     match tile.letter {
    ///         '#' => Some(TileLook::picture(Picture::new("tileset").cell(8, 4, 5))),
    ///         '.' => Some(TileLook::color([0.2, 0.2, 0.25, 1.0])),
    ///         _ => None, // the backdrop shows
    ///     }
    /// }
    /// # }
    /// ```
    fn tile_map(&self, frame: FrameView<'_>) -> Option<TileMap> {
        let _ = frame;
        None
    }

    /// How one tile of [`View2D::tile_map`] looks. `None` leaves it out. Called once per picture for every tile on the screen.
    fn tile(&self, frame: FrameView<'_>, tile: Tile) -> Option<TileLook> {
        let _ = (frame, tile);
        None
    }
}

/// A filled rectangle that belongs to no entity, for [`View2D::backdrop`].
pub fn solid_quad(center: [f32; 2], half_size: [f32; 2], color: [f32; 4]) -> RenderItem {
    RenderItem {
        entity: Entity::NONE,
        transform: Transform2::new(Vec2::new(center[0], center[1]), 0.0),
        style: Style { shape: Shape::Quad, size: half_size[0], half_y: half_size[1], color },
    }
}

/// An image in a rectangle that belongs to no entity, for [`View2D::backdrop`]: one large picture, or with
/// [`Picture::tile`] a ground of equal tiles. The height `0.0` keeps the proportions of the image.
///
/// ```
/// use orr_app::{picture_quad, Picture};
///
/// // A field of 40 x 20 units with tiles 1 unit wide.
/// let grass = picture_quad([0.0, 0.0], [20.0, 10.0], Picture::new("grass").tile(1.0));
/// # let _ = grass;
/// ```
pub fn picture_quad(center: [f32; 2], half_size: [f32; 2], picture: Picture) -> RenderItem {
    let mut item = solid_quad(center, half_size, [1.0; 4]);
    item.style.shape = Shape::Picture(picture);
    item
}

/// The view shared by the extracting world and the draw-list builder.
#[derive(Clone)]
pub(crate) struct SharedView(pub Rc<dyn View2D>);

impl Extractor for SharedView {
    fn extract(&self, frame: FrameView<'_>, out: &mut Vec<Extracted>) {
        self.0.extract(frame, out);
    }
}

/// `camera` moved so that a picture of `screen` pixels shows nothing outside `bounds` (see [`View2D::camera_bounds`]).
fn keep_inside(mut camera: Camera, [min, max]: [[f32; 2]; 2], screen: (u32, u32)) -> Camera {
    let per_unit = camera.pixels_per_unit(screen.0, screen.1);
    for (axis, pixels) in [screen.0, screen.1].into_iter().enumerate() {
        let shown = pixels as f32 * 0.5 / per_unit; // from the middle of the picture to its edge
        let (low, high) = (min[axis] + shown, max[axis] - shown);
        if low <= high {
            camera.center[axis] = camera.center[axis].clamp(low, high);
        } else if low > high {
            camera.center[axis] = (min[axis] + max[axis]) * 0.5;
        } // else a bound is not a number: leave the camera alone
    }
    camera
}

/// An integer that sorts like `order`. Both zeros and NaN are 0.
fn order_key(order: f32) -> i32 {
    if order.is_nan() || order == 0.0 {
        return 0;
    }
    let size = order.abs().to_bits() as i32;
    if order < 0.0 { -size } else { size }
}

/// Where the dots of `trail` come out of `item`.
fn outlet(trail: &Trail, item: &RenderItem) -> [f32; 3] {
    let (sin, cos) = item.transform.rot.sin_cos();
    let [x, y, _] = trail.from;
    [item.transform.pos.x + x * cos - y * sin, item.transform.pos.y + x * sin + y * cos, 0.0]
}

/// Adds the entities, whose order is in `keys`, and the dots of the trails, each one under the entities of its order.
fn add_entities(items: &[RenderItem], keys: &[i32], trails: &Trails, list: &mut RenderList) {
    let mut from = 0;
    for (order, dot) in trails.dots() {
        let to = from + keys[from..].partition_point(|key| *key < order);
        if to > from {
            extract_items(&items[from..to], list);
            from = to;
        }
        list.circle([dot.pos[0], dot.pos[1]], dot.radius, dot.color);
    }
    extract_items(&items[from..], list);
}

/// Fills `list` with the backdrop, then the tiles, then every entity of `world` and their trails, and returns the camera for a picture of `screen` pixels.
/// `shake`: how far the picture will be away from that camera.
#[allow(clippy::too_many_arguments)] // the parts of `Display2`, borrowed one by one
pub(crate) fn fill_draw_list(
    view: &SharedView,
    world: &ViewWorld<SharedView>,
    frame: FrameView<'_>,
    items: &mut Vec<RenderItem>,
    list: &mut RenderList,
    screen: (u32, u32),
    delay: &mut CameraDelay<2>,
    trails: &mut Trails,
    shake: [f32; 2],
) -> Camera {
    items.clear();
    view.0.backdrop(frame, items);
    let backdrop = items.len();
    world.render_items(items);
    let mut entities: Vec<(i32, RenderItem)> = items.drain(backdrop..).map(|item| (order_key(view.0.draw_order(frame, &item)), item)).collect();
    entities.sort_by_key(|(key, _)| *key); // stable
    if trails.begin() {
        for (key, item) in &entities {
            if let Some(trail) = view.0.trail(frame, item) {
                trails.leave(item.entity, &trail, outlet(&trail, item), true, *key);
            }
        }
        trails.end();
    }
    let keys: Vec<i32> = entities.iter().map(|(key, _)| *key).collect();
    items.extend(entities.into_iter().map(|(_, item)| item));
    let bounds = view.0.camera_bounds(frame);
    let inside = |camera| bounds.map_or(camera, |bounds| keep_inside(camera, bounds, screen));
    // The goal is inside too, else the camera would wait at the edge while the goal comes back from behind it.
    let goal = inside(view.0.follow_camera(frame, &items[backdrop..]));
    let late = Camera { center: delay.follow(goal.center, view.0.camera_delay(frame)), ..goal };
    let camera = inside(late); // the window or the bounds may have changed since the last picture
    delay.moved_to(camera.center);
    list.clear();
    extract_items(&items[..backdrop], list);
    if let Some(map) = view.0.tile_map(frame) {
        let (camera, look) = (shaken(camera, shake), |tile: Tile| view.0.tile(frame, tile));
        if frame.registers::<TileChange>() && frame.count::<TileChange>() > 0 {
            add_tiles(&frame.tiles(&map), camera, screen, look, list);
        } else {
            add_tiles(&map, camera, screen, look, list);
        }
    }
    add_entities(&items[backdrop..], &keys, trails, list);
    camera
}

#[cfg(test)]
mod tests {
    use super::*;
    use orr_ecs::{ComponentRegistryBuilder, Frame};
    use orr_render::list::{SHAPE_CIRCLE, SHAPE_QUAD};
    use orr_view::{InterpMode, ViewConfig};

    const SCREEN: (u32, u32) = (960, 540);

    struct Look;

    impl Extractor for Look {
        fn extract(&self, _frame: FrameView<'_>, _out: &mut Vec<Extracted>) {}
    }

    impl View2D for Look {
        fn camera(&self, frame: FrameView<'_>) -> Camera {
            Camera::new([frame.tick() as f32, 2.0], 5.0)
        }

        fn backdrop(&self, _frame: FrameView<'_>, out: &mut Vec<RenderItem>) {
            out.push(solid_quad([0.0, 1.0], [4.0, 1.0], [0.1, 0.1, 0.1, 1.0]));
        }
    }

    fn circle_at(x: f32) -> Extracted {
        Extracted {
            entity: Entity::NONE,
            transform: Transform2::new(Vec2::new(x, 0.0), 0.0),
            mode: InterpMode::None,
            style: Style { shape: Shape::Circle, size: 0.5, half_y: 0.0, color: [1.0, 0.0, 0.0, 1.0] },
        }
    }

    #[test]
    fn the_backdrop_is_drawn_first_then_the_entities_and_the_camera_comes_from_the_frame() {
        let view = SharedView(Rc::new(Look));
        let mut world = ViewWorld::new(view.clone(), ViewConfig::default());
        world.push_predicted(1, &[], &[circle_at(3.0)], false);
        world.advance(0.0);
        let frame = Frame::new(ComponentRegistryBuilder::new().build());
        let (mut items, mut list) = (Vec::new(), RenderList::new());

        let camera = fill_draw_list(&view, &world, FrameView::of(&frame), &mut items, &mut list, SCREEN, &mut CameraDelay::default(), &mut Trails::default(), [0.0; 2]);

        let kinds: Vec<u32> = list.shapes.iter().map(|s| s.shape).collect();
        assert_eq!(kinds, [SHAPE_QUAD, SHAPE_CIRCLE]);
        assert_eq!(list.shapes[1].center, [3.0, 0.0]);
        assert_eq!(camera, Camera::new([0.0, 2.0], 5.0));
    }

    struct Follow;

    impl Extractor for Follow {
        fn extract(&self, _frame: FrameView<'_>, _out: &mut Vec<Extracted>) {}
    }

    impl View2D for Follow {
        fn camera(&self, _frame: FrameView<'_>) -> Camera {
            Camera::new([0.0, 0.0], 5.0)
        }

        fn follow_camera(&self, _frame: FrameView<'_>, drawn: &[RenderItem]) -> Camera {
            assert_eq!(drawn.len(), 1, "the backdrop is not an entity");
            Camera::new([drawn[0].transform.pos.x, drawn[0].transform.pos.y], 5.0)
        }

        fn backdrop(&self, _frame: FrameView<'_>, out: &mut Vec<RenderItem>) {
            out.push(solid_quad([0.0, 1.0], [4.0, 1.0], [0.1, 0.1, 0.1, 1.0]));
        }
    }

    #[test]
    fn a_following_camera_stays_on_its_entity_between_two_ticks() {
        let view = SharedView(Rc::new(Follow));
        let mut world = ViewWorld::new(view.clone(), ViewConfig::default());
        let at = |x: f32| [Extracted { mode: InterpMode::Prediction, ..circle_at(x) }];
        world.push_predicted(1, &[], &at(3.0), false);
        world.push_predicted(2, &at(3.0), &at(4.0), false);
        let frame = Frame::new(ComponentRegistryBuilder::new().build());
        let (mut items, mut list) = (Vec::new(), RenderList::new());
        for alpha in [0.25, 0.5, 0.75] {
            world.advance(0.25 / 60.0); // a quarter of a tick
            let camera = fill_draw_list(&view, &world, FrameView::of(&frame), &mut items, &mut list, SCREEN, &mut CameraDelay::default(), &mut Trails::default(), [0.0; 2]);
            assert_eq!(camera.center, list.shapes[1].center);
            assert!((camera.center[0] - (3.0 + alpha)).abs() < 1e-5, "{camera:?} at {alpha}");
        }
    }

    #[test]
    fn order_keys_sort_like_the_numbers() {
        let sorted = [f32::NEG_INFINITY, -2.0, -1.5, -1e-40, 0.0, 1e-40, 0.5, 3.0, f32::INFINITY];
        assert!(sorted.windows(2).all(|w| order_key(w[0]) < order_key(w[1])));
        assert_eq!([-0.0, f32::NAN, -f32::NAN].map(order_key), [0; 3]);
    }

    /// Draws what is lower on the screen in front.
    struct FromAbove;

    impl Extractor for FromAbove {
        fn extract(&self, _frame: FrameView<'_>, _out: &mut Vec<Extracted>) {}
    }

    impl View2D for FromAbove {
        fn camera(&self, _frame: FrameView<'_>) -> Camera {
            Camera::new([0.0, 0.0], 5.0)
        }

        fn draw_order(&self, _frame: FrameView<'_>, item: &RenderItem) -> f32 {
            -item.transform.pos.y
        }

        fn backdrop(&self, _frame: FrameView<'_>, out: &mut Vec<RenderItem>) {
            out.push(solid_quad([0.0, -9.0], [4.0, 1.0], [0.1, 0.1, 0.1, 1.0]));
        }
    }

    #[test]
    fn the_draw_order_moves_shapes_and_pictures_but_never_the_backdrop() {
        let mut frame = Frame::new(ComponentRegistryBuilder::new().build());
        let entities = [0; 4].map(|_| frame.spawn());
        let item = |i: usize, x: f32, y: f32, shape| {
            let base = circle_at(x);
            Extracted { entity: entities[i], transform: Transform2::new(Vec2::new(x, y), 0.0), style: Style { shape, ..base.style }, ..base }
        };
        let hero = Shape::Picture(orr_view::Picture::new("hero"));
        // Entity 1 is the picture. Entities 0 and 3 are at the same height.
        let all = [item(0, 0.0, 1.0, Shape::Circle), item(1, 1.0, 2.0, hero), item(2, 2.0, 5.0, Shape::Circle), item(3, 3.0, 1.0, Shape::Circle)];
        let (mut items, mut list) = (Vec::new(), RenderList::new());
        let mut order = |view: SharedView| {
            let mut world = ViewWorld::new(view.clone(), ViewConfig::default());
            world.push_predicted(1, &[], &all, false);
            world.advance(0.0);
            fill_draw_list(&view, &world, FrameView::of(&frame), &mut items, &mut list, SCREEN, &mut CameraDelay::default(), &mut Trails::default(), [0.0; 2]);
            (list.shapes.iter().map(|s| s.center).collect::<Vec<_>>(), list.pictures[0].above)
        };
        let (ground, by_id) = ([0.0, -9.0], [[0.0, 1.0], [2.0, 5.0], [3.0, 1.0]]);
        assert_eq!(order(SharedView(Rc::new(FromAbove))), (vec![ground, by_id[1], by_id[0], by_id[2]], 2));
        assert_eq!(order(SharedView(Rc::new(Look))).1, 2, "the backdrop and entity 0 are below the picture");
        assert_eq!(list.shapes[1..].iter().map(|s| s.center).collect::<Vec<_>>(), by_id, "without an order the ids decide");
    }

    /// Entity 1 lies in front of the others and leaves a trail of its color.
    struct Smoking;

    impl Extractor for Smoking {
        fn extract(&self, _frame: FrameView<'_>, _out: &mut Vec<Extracted>) {}
    }

    impl View2D for Smoking {
        fn camera(&self, _frame: FrameView<'_>) -> Camera {
            Camera::new([0.0, 0.0], 5.0)
        }

        fn backdrop(&self, _frame: FrameView<'_>, out: &mut Vec<RenderItem>) {
            out.push(solid_quad([0.0, -9.0], [4.0, 1.0], [0.1, 0.1, 0.1, 1.0]));
        }

        fn draw_order(&self, _frame: FrameView<'_>, item: &RenderItem) -> f32 {
            if item.entity.index == 1 { 2.0 } else { item.transform.pos.x }
        }

        fn trail(&self, _frame: FrameView<'_>, item: &RenderItem) -> Option<Trail> {
            (item.entity.index == 1).then(|| Trail::new([0.0, 1.0, 0.0]).from([-1.0, 0.0, 0.0]).rate(60.0).speed(0.0))
        }
    }

    #[test]
    fn a_trail_comes_out_of_the_turned_entity_and_lies_right_under_its_order() {
        let view = SharedView(Rc::new(Smoking));
        let frame = Frame::new(ComponentRegistryBuilder::new().build());
        let item = |index: u32, x: f32, rot: f32| {
            let transform = Transform2::new(Vec2::new(x, 0.0), rot);
            Extracted { entity: Entity { index, version: 1 }, transform, ..circle_at(x) }
        };
        let all = [item(0, 3.0, 0.0), item(1, 0.0, std::f32::consts::FRAC_PI_2), item(2, 1.0, 0.0)];
        let mut world = ViewWorld::new(view.clone(), ViewConfig::default());
        world.push_predicted(1, &[], &all, false);
        world.advance(0.0);
        let mut trails = Trails::default();
        trails.seconds = 1.5 / 60.0;
        let (mut items, mut list) = (Vec::new(), RenderList::new());
        fill_draw_list(&view, &world, FrameView::of(&frame), &mut items, &mut list, SCREEN, &mut CameraDelay::default(), &mut trails, [0.0; 2]);

        let centers: Vec<[f32; 2]> = list.shapes.iter().map(|s| s.center).collect();
        assert_eq!(centers.len(), 5, "{centers:?}");
        assert_eq!([centers[0], centers[1]], [[0.0, -9.0], [1.0, 0.0]], "the ground and what is lower than the trail");
        assert!(centers[2][0].abs() < 1e-6 && (centers[2][1] + 1.0).abs() < 1e-6, "below the entity that points up: {centers:?}");
        assert_eq!([centers[3], centers[4]], [[0.0, 0.0], [3.0, 0.0]]);
        assert_eq!(items.len(), 4, "a dot is not an entity");
    }

    #[test]
    fn a_tiled_ground_reaches_the_draw_list() {
        let grass = Picture::new("grass").tile(1.0);
        let mut list = RenderList::new();
        extract_items(&[picture_quad([1.0, 2.0], [20.0, 10.0], grass)], &mut list);
        let [drawn] = list.pictures[..] else { panic!("{:?}", list.pictures) };
        assert_eq!((drawn.picture, drawn.center, drawn.half_size, drawn.color), (grass, [1.0, 2.0], [20.0, 10.0], [1.0; 4]));
    }

    struct Cave;

    impl Extractor for Cave {
        fn extract(&self, _frame: FrameView<'_>, _out: &mut Vec<Extracted>) {}
    }

    impl View2D for Cave {
        fn camera(&self, _frame: FrameView<'_>) -> Camera {
            Camera::new([0.0, 0.0], 5.0)
        }

        fn backdrop(&self, _frame: FrameView<'_>, out: &mut Vec<RenderItem>) {
            out.push(solid_quad([0.0, 1.0], [4.0, 1.0], [0.1, 0.1, 0.1, 1.0]));
        }

        fn tile_map(&self, _frame: FrameView<'_>) -> Option<TileMap> {
            Some(TileMap::new(&["#."], orr_sim::FP::ONE))
        }

        fn tile(&self, _frame: FrameView<'_>, tile: Tile) -> Option<TileLook> {
            (tile.letter == '#').then(|| TileLook::color([0.0, 0.0, 1.0, 1.0]))
        }
    }

    #[test]
    fn tiles_lie_over_the_backdrop_and_below_the_entities() {
        let view = SharedView(Rc::new(Cave));
        let mut world = ViewWorld::new(view.clone(), ViewConfig::default());
        world.push_predicted(1, &[], &[circle_at(3.0)], false);
        world.advance(0.0);
        let frame = Frame::new(ComponentRegistryBuilder::new().build());
        let (mut items, mut list) = (Vec::new(), RenderList::new());
        let mut fill = |shake| {
            fill_draw_list(&view, &world, FrameView::of(&frame), &mut items, &mut list, SCREEN, &mut CameraDelay::default(), &mut Trails::default(), shake);
            list.shapes.iter().map(|s| s.center).collect::<Vec<_>>()
        };
        assert_eq!(fill([0.0; 2]), [[0.0, 1.0], [-0.5, 0.0], [3.0, 0.0]]);
        assert_eq!(fill([100.0, 0.0]).len(), 2, "the shaken picture does not show the tile");
    }

    #[test]
    fn a_tile_that_the_rules_changed_is_drawn_changed() {
        let view = SharedView(Rc::new(Cave));
        let world = ViewWorld::new(view.clone(), ViewConfig::default());
        let mut builder = ComponentRegistryBuilder::new();
        orr_sim::register_tile_changes(&mut builder);
        let mut frame = Frame::new(builder.build());
        let tiles = |frame: &Frame| {
            let (mut items, mut list) = (Vec::new(), RenderList::new());
            fill_draw_list(&view, &world, FrameView::of(frame), &mut items, &mut list, SCREEN, &mut CameraDelay::default(), &mut Trails::default(), [0.0; 2]);
            list.shapes[1..].iter().map(|s| s.center).collect::<Vec<_>>() // the first is the backdrop
        };
        let map = Cave.tile_map(FrameView::of(&frame)).unwrap();
        assert_eq!(tiles(&frame), [[-0.5, 0.0]]);
        map.set(&mut frame, 1, 0, '#');
        assert_eq!(tiles(&frame), [[-0.5, 0.0], [0.5, 0.0]]);
        map.set(&mut frame, 0, 0, '.');
        assert_eq!(tiles(&frame), [[0.5, 0.0]]);
    }

    /// The left, bottom, right and top edge of what `camera` shows.
    fn edges(camera: Camera, screen: (u32, u32)) -> [f32; 4] {
        let [left, top] = camera.screen_to_world([0.0, 0.0], screen);
        let [right, bottom] = camera.screen_to_world([screen.0 as f32, screen.1 as f32], screen);
        [left, bottom, right, top]
    }

    #[test]
    fn a_kept_camera_shows_nothing_outside_the_level_in_any_window() {
        let level = [[-20.0, -15.0], [20.0, 15.0]];
        for screen in [(960, 540), (540, 960), (600, 600), (1920, 800)] {
            for center in [[-50.0, -50.0], [50.0, 50.0], [-19.0, 14.0], [3.0, -2.0]] {
                let camera = keep_inside(Camera::new(center, 5.0), level, screen);
                let [left, bottom, right, top] = edges(camera, screen);
                assert!(left > -20.001 && bottom > -15.001 && right < 20.001 && top < 15.001, "{camera:?} in {screen:?}");
                assert_eq!(camera.half_extent, 5.0);
            }
            let free = Camera::new([3.0, -2.0], 5.0);
            assert_eq!(keep_inside(free, level, screen), free, "nothing outside shows, so the camera stays");
        }
        // At the corner the picture ends exactly where the level does.
        let corner = edges(keep_inside(Camera::new([50.0, 50.0], 5.0), level, SCREEN), SCREEN);
        assert!((corner[2] - 20.0).abs() < 1e-3 && (corner[3] - 15.0).abs() < 1e-3, "{corner:?}");
    }

    #[test]
    fn a_level_smaller_than_the_window_is_in_the_middle_and_an_open_side_has_no_end() {
        // 960 x 540 shows 17.8 x 10 units: the level is too narrow, but high enough to follow.
        let camera = keep_inside(Camera::new([9.0, 9.0], 5.0), [[0.0, 0.0], [6.0, 12.0]], SCREEN);
        assert_eq!(camera.center, [3.0, 7.0]);

        let endless = [[0.0, f32::NEG_INFINITY], [f32::INFINITY, f32::INFINITY]];
        let camera = keep_inside(Camera::new([500.0, -70.0], 5.0), endless, SCREEN);
        assert_eq!(camera.center, [500.0, -70.0]);
        let camera = keep_inside(Camera::new([-3.0, 1.0], 5.0), endless, SCREEN);
        assert!(edges(camera, SCREEN)[0].abs() < 1e-3, "{camera:?}");

        let free = Camera::new([1.0, 2.0], 5.0);
        assert_eq!(keep_inside(free, [[f32::NAN; 2], [1.0; 2]], SCREEN), free);
        assert!(keep_inside(free, [[0.0; 2], [6.0; 2]], (0, 0)).center[0].is_finite(), "a minimized window");
    }

    struct Bounded;

    impl Extractor for Bounded {
        fn extract(&self, _frame: FrameView<'_>, _out: &mut Vec<Extracted>) {}
    }

    impl View2D for Bounded {
        fn camera(&self, _frame: FrameView<'_>) -> Camera {
            Camera::new([0.0, 0.0], 5.0)
        }

        fn follow_camera(&self, _frame: FrameView<'_>, drawn: &[RenderItem]) -> Camera {
            Camera::new([drawn[0].transform.pos.x, drawn[0].transform.pos.y], 5.0)
        }

        fn camera_bounds(&self, _frame: FrameView<'_>) -> Option<[[f32; 2]; 2]> {
            Some([[-20.0, -10.0], [20.0, 10.0]])
        }
    }

    #[test]
    fn the_bounds_of_the_view_stop_the_following_camera() {
        let view = SharedView(Rc::new(Bounded));
        let mut world = ViewWorld::new(view.clone(), ViewConfig::default());
        world.push_predicted(1, &[], &[circle_at(19.0)], false);
        world.advance(0.0);
        let frame = Frame::new(ComponentRegistryBuilder::new().build());
        let (mut items, mut list) = (Vec::new(), RenderList::new());
        let mut right_edge = |screen| edges(fill_draw_list(&view, &world, FrameView::of(&frame), &mut items, &mut list, screen, &mut CameraDelay::default(), &mut Trails::default(), [0.0; 2]), screen)[2];
        for screen in [SCREEN, (540, 960)] {
            assert!((right_edge(screen) - 20.0).abs() < 1e-3, "{screen:?}");
        }
    }

    struct Late(Bounded);

    impl Extractor for Late {
        fn extract(&self, _frame: FrameView<'_>, _out: &mut Vec<Extracted>) {}
    }

    impl View2D for Late {
        fn camera(&self, frame: FrameView<'_>) -> Camera {
            self.0.camera(frame)
        }

        fn follow_camera(&self, frame: FrameView<'_>, drawn: &[RenderItem]) -> Camera {
            self.0.follow_camera(frame, drawn)
        }

        fn camera_bounds(&self, frame: FrameView<'_>) -> Option<[[f32; 2]; 2]> {
            self.0.camera_bounds(frame)
        }

        fn camera_delay(&self, _frame: FrameView<'_>) -> f32 {
            0.2
        }
    }

    #[test]
    fn a_late_camera_stays_in_the_level_and_leaves_its_edge_at_once() {
        let view = SharedView(Rc::new(Late(Bounded)));
        let frame = Frame::new(ComponentRegistryBuilder::new().build());
        let (mut items, mut list) = (Vec::new(), RenderList::new());
        let mut delay = CameraDelay::default();
        delay.seconds = 1.0 / 60.0;
        let mut picture = |x: f32, screen| {
            let mut world = ViewWorld::new(view.clone(), ViewConfig::default());
            world.push_predicted(1, &[], &[circle_at(x)], false);
            world.advance(0.0);
            let camera = fill_draw_list(&view, &world, FrameView::of(&frame), &mut items, &mut list, screen, &mut delay, &mut Trails::default(), [0.0; 2]);
            let [left, _, right, _] = edges(camera, screen);
            assert!(left > -20.001 && right < 20.001, "{camera:?}");
            camera.center[0]
        };
        assert_eq!(picture(0.0, SCREEN), 0.0);
        let first = picture(19.0, SCREEN);
        assert!(first > 0.0 && first < 2.0, "{first}");
        for _ in 0..120 {
            picture(19.0, SCREEN);
        }
        let edge = picture(19.0, SCREEN); // 20 - 8.89
        assert!((edge - 11.111).abs() < 1e-2, "{edge}");
        // A wider window shows more: the camera must step back at once.
        assert!((picture(19.0, (1080, 540)) - 10.0).abs() < 1e-3);
        // The goal was held at the edge, so the camera turns back with the entity.
        let back = picture(9.0, (1080, 540));
        assert!(back < 10.0 - 0.01, "{back}");
    }

    #[test]
    fn a_second_fill_replaces_the_first() {
        let view = SharedView(Rc::new(Look));
        let world = ViewWorld::new(view.clone(), ViewConfig::default());
        let frame = Frame::new(ComponentRegistryBuilder::new().build());
        let (mut items, mut list) = (Vec::new(), RenderList::new());
        for _ in 0..3 {
            fill_draw_list(&view, &world, FrameView::of(&frame), &mut items, &mut list, SCREEN, &mut CameraDelay::default(), &mut Trails::default(), [0.0; 2]);
        }
        assert_eq!(list.shapes.len(), 1);
    }
}
