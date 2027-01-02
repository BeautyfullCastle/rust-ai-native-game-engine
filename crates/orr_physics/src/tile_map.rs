//! Static bodies for the walls of a [`TileMap`].

use crate::{spawn_body, Body, Collider, Shape};
use orr_ecs::{Entity, Frame};
use orr_fp::{fp, FPVec2, FP};
use orr_sim::{TileLetters, TileMap};

/// How far the end of a box stays behind a wall that another box makes, so that only one of them touches a body there.
/// More than `PhysicsConfig::contact_margin` and the depth a resting or pushed body sinks in.
const SETBACK: FP = fp!(0.05);

/// A box of whole tiles: columns `left..right` and rows `top..bottom`. The `set_back_*` ends are [`SETBACK`] shorter.
#[derive(Clone, Copy, PartialEq, Eq, Debug)]
struct Block {
    left: u32,
    right: u32,
    top: u32,
    bottom: u32,
    set_back_left: bool,
    set_back_right: bool,
    set_back_top: bool,
    set_back_bottom: bool,
}

/// Spawns static bodies for the `solid` tiles of `map`, so that bodies, rays and characters meet the walls that the view
/// draws. Call it from `Game::setup` after [`init`](crate::init). `collider` makes the collider of each box from its
/// shape: [`Collider::new`], or a closure that also sets friction and layers.
///
/// The tiles become few large boxes, without seams that a body sliding along a floor or a wall would catch on. At some
/// outer corners of the walls a square of 0.05 (at most a quarter of a tile) is missing.
///
/// The bodies do not follow the map. A game that changes levels, or a tile with [`TileMap::set`], despawns the returned
/// entities and calls this again, with [`TileMap::now`] for changed tiles. Bodies that sleep on a wall do not notice
/// that it is gone: call [`wake_all`](crate::wake_all) after that.
///
/// # Panics
/// When tiles are smaller than 1/8, or the map is wider or higher than 2000.
///
/// ```
/// use orr_ecs::{ComponentRegistryBuilder, Frame};
/// use orr_physics::{raycast, spawn_tile_map, Collider, PhysicsConfig, QueryFilter};
/// use orr_sim::{fp, FPVec2, TileMap, FP};
///
/// const ROOM: TileMap = TileMap::new(&[
///     "#####",
///     "#...#",
///     "#####",
/// ], FP::ONE);
///
/// let mut builder = ComponentRegistryBuilder::new();
/// orr_physics::register(&mut builder);
/// let mut frame = Frame::new(builder.build());
/// orr_physics::init(&mut frame, PhysicsConfig::default());
/// spawn_tile_map(&mut frame, &ROOM, |tile| tile == '#', Collider::new);
///
/// // From the middle of the room it is 1.5 to the wall on the right.
/// let hit = raycast(&mut frame, FPVec2::ZERO, FPVec2::new(FP::ONE, FP::ZERO), fp!(10), QueryFilter::default());
/// assert_eq!(hit.unwrap().point.x, fp!(1.5));
/// ```
pub fn spawn_tile_map<L: TileLetters>(frame: &mut Frame, map: &TileMap<L>, solid: impl Fn(char) -> bool, collider: impl Fn(Shape) -> Collider) -> Vec<Entity> {
    let size = map.tile_size();
    assert!(size >= FP::ONE / 8, "the tiles of a map with bodies are at least 1/8 wide");
    let longest = map.columns().max(map.rows()) as i32;
    assert!(size.mul_int(longest) <= fp!(2000), "a tile map with bodies is at most 2000 wide and high");
    let set_back = |yes: bool| if yes { SETBACK.min(size / 4) } else { FP::ZERO };
    let (map_left, map_top) = map.top_left();
    let bodies = blocks(map, solid).into_iter().map(|block| {
        let left = map_left + size.mul_int(block.left as i32) + set_back(block.set_back_left);
        let right = map_left + size.mul_int(block.right as i32) - set_back(block.set_back_right);
        let top = map_top - size.mul_int(block.top as i32) - set_back(block.set_back_top);
        let bottom = map_top - size.mul_int(block.bottom as i32) + set_back(block.set_back_bottom);
        let middle = FPVec2::new((left + right) / 2, (top + bottom) / 2);
        let shape = Shape::box_shape((right - left) / 2, (top - bottom) / 2);
        spawn_body(frame, Body::new_static(middle, FP::ZERO), collider(shape))
    });
    bodies.collect()
}

/// Boxes that together cover the solid tiles.
///
/// Where the faces of two boxes meet in one straight line, a body that slides along it sinks into the first box a little
/// and then hits the end of the second. So every straight piece of wall has to be the face of a single box. Boxes made
/// of whole runs of tiles in a row do that for all floors and ceilings. A side wall along several of them gets one more
/// box, and they end behind it: a whole tile, or [`SETBACK`] where their floor or ceiling reaches the corner.
fn blocks<L: TileLetters>(map: &TileMap<L>, solid: impl Fn(char) -> bool) -> Vec<Block> {
    let (columns, rows) = (map.columns(), map.rows());
    let mut tiles = Vec::with_capacity((columns * rows) as usize);
    tiles.extend((0..rows).flat_map(|row| (0..columns).map(move |column| (column, row))).map(|(column, row)| map.tile(column, row).is_some_and(&solid)));
    let solid = |column: i64, row: i64| {
        (0..i64::from(columns)).contains(&column) && (0..i64::from(rows)).contains(&row) && tiles[(row * i64::from(columns) + column) as usize]
    };

    // The runs of each row, together with the same runs of the rows below.
    let mut blocks: Vec<Block> = Vec::new();
    let mut above: Vec<usize> = Vec::new();
    for row in 0..rows {
        let mut here = Vec::new();
        let mut column = 0;
        while column < columns {
            let left = column;
            while column < columns && solid(column.into(), row.into()) {
                column += 1;
            }
            if left == column {
                column += 1;
                continue;
            }
            let same = above.binary_search_by_key(&left, |&block| blocks[block].left).ok().map(|index| above[index]);
            match same.filter(|&block| blocks[block].right == column) {
                Some(block) => {
                    blocks[block].bottom = row + 1;
                    here.push(block);
                }
                None => {
                    here.push(blocks.len());
                    blocks.push(Block {
                        left,
                        right: column,
                        top: row,
                        bottom: row + 1,
                        set_back_left: false,
                        set_back_right: false,
                        set_back_top: false,
                        set_back_bottom: false,
                    });
                }
            }
        }
        above = here;
    }

    // The side walls along more than one of them.
    let mut walls: Vec<Block> = Vec::new();
    for right_side in [false, true] {
        // By column and then by row.
        let mut order: Vec<usize> = (0..blocks.len()).collect();
        let column = |block: &Block| if right_side { block.right - 1 } else { block.left };
        order.sort_unstable_by_key(|&block| (column(&blocks[block]), blocks[block].top));
        let mut rest = order.as_slice();
        while let Some(&first) = rest.first() {
            let wall = column(&blocks[first]);
            let mut count = 1;
            while count < rest.len() && column(&blocks[rest[count]]) == wall && blocks[rest[count]].top == blocks[rest[count - 1]].bottom {
                count += 1;
            }
            let (along, after) = rest.split_at(count);
            rest = after;
            if count == 1 {
                continue;
            }
            let (top, bottom) = (blocks[first].top, blocks[along[count - 1]].bottom);
            // Not in a corner of the room: there the tiles go on.
            let (corner_above, corner_below) = (!solid(wall.into(), i64::from(top) - 1), !solid(wall.into(), bottom.into()));
            for (index, &block) in along.iter().enumerate() {
                let corner = (index == 0 && corner_above) || (index == count - 1 && corner_below);
                let block = &mut blocks[block];
                match (corner, right_side) {
                    // Its floor or ceiling reaches the corner.
                    (true, true) => block.set_back_right = true,
                    (true, false) => block.set_back_left = true,
                    // The whole tile belongs to the wall.
                    (false, true) => block.right -= 1,
                    (false, false) => block.left += 1,
                }
            }
            walls.push(Block {
                left: wall,
                right: wall + 1,
                top,
                bottom,
                set_back_left: false,
                set_back_right: false,
                set_back_top: corner_above,
                set_back_bottom: corner_below,
            });
        }
    }
    // A wall one tile thick is the same box from both sides.
    walls.sort_unstable_by_key(|wall| (wall.left, wall.top, wall.bottom));
    walls.dedup();
    blocks.retain(|block| block.left < block.right);
    blocks.append(&mut walls);
    blocks
}
