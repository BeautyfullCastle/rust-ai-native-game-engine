//! Bodies on the walls of a tile map: nothing leaks, and nothing catches where the boxes of the walls meet.
use orr_ecs::{ComponentRegistryBuilder, Entity, Frame};
use orr_fp::{fp, FPVec2, FrameRng, FP};
use orr_physics::{init, is_asleep, register, spawn_body, spawn_tile_map, step, wake_all, Body, Collider, PhysicsConfig, Scratch, Shape};
use orr_sim::TileMap;

fn solid(tile: char) -> bool {
    tile == '#'
}

fn new_frame() -> Frame {
    let mut builder = ComponentRegistryBuilder::new();
    register(&mut builder);
    let mut frame = Frame::new(builder.build());
    init(&mut frame, PhysicsConfig::default());
    frame
}

fn with_map(map: &TileMap) -> (Frame, Vec<Entity>) {
    let mut frame = new_frame();
    let walls = spawn_tile_map(&mut frame, map, solid, |shape| Collider::new(shape).with_friction(FP::ZERO));
    (frame, walls)
}

fn shapes() -> [(&'static str, Shape, FP, FP); 3] {
    [
        ("box", Shape::box_shape(fp!(0.4), fp!(0.4)), fp!(0.4), fp!(0.4)),
        ("circle", Shape::circle(fp!(0.4)), fp!(0.4), fp!(0.4)),
        ("capsule", Shape::capsule(fp!(0.2), fp!(0.3)), fp!(0.3), fp!(0.5)),
    ]
}

/// A hero that does not turn.
fn hero(frame: &mut Frame, shape: Shape, at: FPVec2) -> Entity {
    let body = Body::new_dynamic(at, &shape, FP::ONE).with_fixed_rotation();
    spawn_body(frame, body, Collider::new(shape).with_friction(FP::ZERO))
}

/// A floor and a ceiling over pillars, steps and holes, and walls that other rows of tiles end at.
const SEAMS: TileMap = TileMap::new(
    &[
        "################",
        "#..............#",
        "#..............#",
        "#..............#",
        "#########.######",
        "###.#.##...#####",
        "#####.#..#..####",
        "##.#.###....#.##",
        "######.......###",
        "#.####......####",
        "#####........#.#",
        "################",
    ],
    FP::ONE,
);

#[test]
fn a_body_runs_over_the_floor_without_catching() {
    for (name, shape, _, half_y) in shapes() {
        for speed in [fp!(1), fp!(5), fp!(12)] {
            let (mut frame, _) = with_map(&SEAMS);
            // The floor is the fifth line, its surface at y = 2. Stop before the hole.
            let e = hero(&mut frame, shape, FPVec2::new(fp!(-6), fp!(2) + half_y));
            let (mut scratch, mut events) = (Scratch::new(), Vec::new());
            while frame.get::<Body>(e).unwrap().pos.x < fp!(0) {
                frame.get_mut::<Body>(e).unwrap().vel.x = speed;
                step(&mut frame, &mut scratch, &mut events);
                let body = frame.get::<Body>(e).unwrap();
                assert!((body.vel.x - speed).abs() < fp!(0.001), "{name} at {speed} caught at {:?}", body.pos);
                assert!((body.pos.y - half_y - fp!(2)).abs() < fp!(0.05), "{name} at {speed} left the floor at {:?}", body.pos);
            }
        }
    }
}

/// Pushed against a wall and moving along it, as a hero that holds the key toward the wall while falling or jumping.
#[test]
fn a_body_pressed_against_a_wall_falls_and_rises_without_catching() {
    const WALL: TileMap = TileMap::new(
        &["..#....", ".##....", "..#....", "###....", "..#....", "#.#....", ".##....", "..#....", "####...", "..#....", ".##....", "..#...."],
        FP::ONE,
    );
    // The same wall from the other side.
    const MIRROR: TileMap = TileMap::new(
        &["....#..", "....##.", "....#..", "....###", "....#..", "....#.#", "....##.", "....#..", "...####", "....#..", "....##.", "....#.."],
        FP::ONE,
    );
    for (map, side) in [(WALL, -1), (MIRROR, 1)] {
        for (name, shape, half_x, _) in shapes() {
            for speed in [fp!(-9), fp!(-3), fp!(3), fp!(9)] {
                let (mut frame, _) = with_map(&map);
                // The long face is at x = -0.5 (or 0.5), and a ledge in the ninth line sticks out of it from y = -3 to -2.
                let (from, to) = if speed < FP::ZERO { (fp!(5), fp!(-1.4)) } else { (fp!(-1.4), fp!(5)) };
                let e = hero(&mut frame, shape, FPVec2::new((fp!(-0.5) + half_x).mul_int(-side), from));
                let (mut scratch, mut events) = (Scratch::new(), Vec::new());
                loop {
                    let y = frame.get::<Body>(e).unwrap().pos.y;
                    if (speed < FP::ZERO && y < to) || (speed > FP::ZERO && y > to) {
                        break;
                    }
                    let body = frame.get_mut::<Body>(e).unwrap();
                    body.vel = FPVec2::new(fp!(6).mul_int(side), speed);
                    step(&mut frame, &mut scratch, &mut events);
                    let moved = frame.get::<Body>(e).unwrap().pos.y - y;
                    let free = (speed - fp!(10) / 60) / 60;
                    assert!((moved - free).abs() < fp!(0.002), "{name} at {speed} moved {moved} instead of {free} at y = {y}");
                }
            }
        }
    }
}

/// A map of random tiles, closed all around.
fn random_map(rng: &mut FrameRng, size: FP) -> TileMap {
    let (columns, rows) = (rng.range_i32(4, 24), rng.range_i32(4, 24));
    let percent = rng.range_i32(5, 70);
    let lines = (0..rows).map(|row| {
        let letters = (0..columns).map(|column| {
            let edge = row == 0 || column == 0 || row == rows - 1 || column == columns - 1;
            if edge || rng.range_i32(0, 100) < percent { '#' } else { '.' }
        });
        &*letters.collect::<String>().leak()
    });
    TileMap::new(lines.collect::<Vec<_>>().leak(), size).with_top_left(fp!(-7.3), fp!(11.9))
}

/// Left, right, bottom and top of the box of a wall.
fn sides(frame: &Frame, wall: Entity) -> [FP; 4] {
    let (at, shape) = (frame.get::<Body>(wall).unwrap().pos, frame.get::<Collider>(wall).unwrap().shape);
    let (low, high) = (shape.verts[0], shape.verts[2]);
    [at.x + low.x, at.x + high.x, at.y + low.y, at.y + high.y]
}

#[test]
fn the_bodies_cover_the_solid_tiles_and_nothing_else() {
    let mut rng = FrameRng::new(5);
    let near = fp!(0.0001);
    for round in 0..300 {
        let size = [fp!(0.125), fp!(0.7), fp!(1), fp!(3)][round % 4];
        let map = random_map(&mut rng, size);
        let (frame, walls) = with_map(&map);
        let boxes: Vec<_> = walls.iter().map(|wall| sides(&frame, *wall)).collect();
        // Every box lies on solid tiles only.
        for [left, right, bottom, top] in &boxes {
            let middle = ((*left + *right) / 2, (*bottom + *top) / 2);
            let half = ((*right - *left) / 2 - near, (*top - *bottom) / 2 - near);
            assert!(!map.overlaps(middle, half, |tile| !solid(tile)), "{map:?}");
        }
        // The missing corners are at most 0.05 and a quarter of a tile wide.
        let corner = fp!(0.0501).min(size / 4 + near);
        let inside = |x: FP, y: FP| boxes.iter().any(|[left, right, bottom, top]| *left <= x && x <= *right && *bottom <= y && y <= *top);
        for (x, y) in map.find('#') {
            let (edge, end) = (size / 2 - near, size / 2 - corner);
            for (dx, dy) in [(FP::ZERO, FP::ZERO), (edge, end), (edge, FP::ZERO), (end, edge), (FP::ZERO, edge)] {
                for (sx, sy) in [(1, 1), (1, -1), (-1, 1), (-1, -1)] {
                    assert!(inside(x + dx.mul_int(sx), y + dy.mul_int(sy)), "a hole in the tile at {x}, {y} of {map:?}");
                }
            }
        }
    }
}

#[test]
fn a_plain_room_is_few_bodies() {
    const ROOM: TileMap = TileMap::new(&["######", "#....#", "#.##.#", "#.##.#", "#....#", "######"], FP::ONE);
    // The four walls and the pillar.
    assert_eq!(with_map(&ROOM).1.len(), 5);
    const BLOCK: TileMap = TileMap::new(&["###", "###"], FP::ONE);
    let (frame, walls) = with_map(&BLOCK);
    assert_eq!(walls.len(), 1);
    assert_eq!(sides(&frame, walls[0]), [fp!(-1.5), fp!(1.5), fp!(-1), fp!(1)]);
    const EMPTY: TileMap = TileMap::new(&["..."], FP::ONE);
    assert!(with_map(&EMPTY).1.is_empty());
}

#[test]
fn bodies_stay_in_a_closed_cave() {
    let mut rng = FrameRng::new(11);
    for _ in 0..30 {
        let map = random_map(&mut rng, FP::ONE);
        let (mut frame, _) = with_map(&map);
        let mut bodies = Vec::new();
        for (x, y) in map.find('.').step_by(2) {
            let shape = match bodies.len() % 3 {
                0 => Shape::circle(fp!(0.3)),
                1 => Shape::box_shape(fp!(0.3), fp!(0.3)),
                _ => Shape::capsule(fp!(0.15), fp!(0.2)),
            };
            let speed = FPVec2::new(FP::from_int(rng.range_i32(-12, 13)), FP::from_int(rng.range_i32(-12, 13)));
            let body = Body::new_dynamic(FPVec2::new(x, y), &shape, FP::ONE).with_velocity(speed);
            bodies.push(spawn_body(&mut frame, body, Collider::new(shape).with_restitution(FP::HALF)));
        }
        let (mut scratch, mut events) = (Scratch::new(), Vec::new());
        for _ in 0..400 {
            step(&mut frame, &mut scratch, &mut events);
        }
        for body in bodies {
            let at = frame.get::<Body>(body).unwrap().pos;
            assert_eq!(map.tile_at(at.x, at.y), Some('.'), "a body went into a wall at {at:?} of {map:?}");
        }
    }
}

/// A long fall ends deep in the floor for one tick. The boxes below it must not push the body to the side then.
#[test]
fn a_hero_that_lands_from_high_up_keeps_running() {
    const LEDGE: TileMap = TileMap::new(
        &["..........", "..........", "..........", "..........", "..........", "##########", "..#..##..#", "..#..##.##"],
        FP::ONE,
    );
    for (name, shape, _, half_y) in shapes() {
        for start in 0..60 {
            for fall in [fp!(-6), fp!(-12), fp!(-20)] {
                let (mut frame, _) = with_map(&LEDGE);
                let at = FPVec2::new(fp!(-4) + FP::from_ratio(start, 10), fp!(1) + half_y);
                let e = hero(&mut frame, shape, at);
                frame.get_mut::<Body>(e).unwrap().vel = FPVec2::new(fp!(4), fall);
                let (mut scratch, mut events) = (Scratch::new(), Vec::new());
                for _ in 0..25 {
                    step(&mut frame, &mut scratch, &mut events);
                }
                let body = frame.get::<Body>(e).unwrap();
                assert!((body.vel.x - fp!(4)).abs() < fp!(0.01), "{name} from {start} at {fall}: {:?} at {:?}", body.vel, body.pos);
                assert!((body.pos.y - half_y - fp!(-1)).abs() < fp!(0.05), "{name} from {start} at {fall} is at {:?}", body.pos);
            }
        }
    }
}

/// In the tick a fast body hits a wall it is deep in it. The boxes behind must not stop its fall then.
#[test]
fn a_body_that_hits_a_wall_hard_keeps_falling() {
    const WALL: TileMap = TileMap::new(
        &["..#....", ".##....", "..#....", "###....", "..#....", "#.#....", ".##....", "..#....", "..#....", "..#....", ".##....", "..#...."],
        FP::ONE,
    );
    for (name, shape, _, _) in shapes() {
        for start in 0..400 {
            let (mut frame, _) = with_map(&WALL);
            let e = hero(&mut frame, shape, FPVec2::new(fp!(1) + FP::from_ratio(start % 7, 20), fp!(5) - FP::from_ratio(start, 100)));
            frame.get_mut::<Body>(e).unwrap().vel = FPVec2::new(fp!(-12), fp!(-9));
            let (mut scratch, mut events) = (Scratch::new(), Vec::new());
            for _ in 0..14 {
                step(&mut frame, &mut scratch, &mut events);
            }
            let body = frame.get::<Body>(e).unwrap();
            assert!(body.vel.y < fp!(-9), "{name} from {start} caught at {:?}", body.pos);
        }
    }
}

#[test]
fn a_box_that_sleeps_on_a_floor_falls_when_a_tile_breaks() {
    const PIT: TileMap = TileMap::new(&["#...#", "#####", "#...#", "#####"], FP::ONE);
    let mut builder = ComponentRegistryBuilder::new();
    register(&mut builder);
    orr_sim::register_tile_changes(&mut builder);
    let mut frame = Frame::new(builder.build());
    init(&mut frame, PhysicsConfig::default());
    let mut walls = spawn_tile_map(&mut frame, &PIT, solid, Collider::new);
    let shape = Shape::box_shape(fp!(0.4), fp!(0.4));
    let on_floor = spawn_body(&mut frame, Body::new_dynamic(FPVec2::new(FP::ZERO, fp!(1.5)), &shape, FP::ONE), Collider::new(shape));
    let mut scratch = Scratch::default();
    for _ in 0..240 {
        step(&mut frame, &mut scratch, &mut Vec::new());
    }
    assert!(is_asleep(&frame, on_floor));
    assert!((frame.get::<Body>(on_floor).unwrap().pos.y - fp!(1.4)).abs() < fp!(0.05));

    assert_eq!(PIT.set(&mut frame, 2, 1, '.'), Some('#'));
    for wall in walls.drain(..) {
        frame.despawn(wall);
    }
    let now = PIT.now(&frame);
    spawn_tile_map(&mut frame, &now, solid, Collider::new);
    wake_all(&mut frame);
    for _ in 0..240 {
        step(&mut frame, &mut scratch, &mut Vec::new());
    }
    assert!((frame.get::<Body>(on_floor).unwrap().pos.y - fp!(-0.6)).abs() < fp!(0.05), "on the lower floor: {:?}", frame.get::<Body>(on_floor).unwrap().pos);
}
