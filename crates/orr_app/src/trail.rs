//! Dots that an entity leaves behind as it goes: smoke, sparks, dust, the way of a shot.
//!
//! Like the bursts they are only in the picture. The dots come out at even times and on the line between two
//! pictures, so a trail is as dense at 30 pictures per second as at 144.

use std::collections::BTreeMap;

use orr_ecs::Entity;

use crate::effects::{unit, Dot, MAX_SECONDS};

/// The most dots of one trail in a second.
const MAX_RATE: f32 = 500.0;
/// The most dots of all trails at a time. The oldest ones go first.
const MAX_LIVE_DOTS: usize = 2048;

/// Small dots that come out of an entity all the time, get smaller and vanish. For [`crate::View2D::trail`] and
/// [`crate::View3D::trail`].
///
/// The numbers are in the units of the world and in seconds:
///
/// ```
/// use orr_app::Trail;
///
/// let shot = Trail::new([1.0, 0.8, 0.3]).rate(90.0).size(0.08).speed(0.0).seconds(0.25); // a thin line
/// let smoke = Trail::new([0.5, 0.5, 0.5])
///     .from([-0.6, 0.0, 0.0]) // out of the back of a ship that points to the right
///     .size(0.15)
///     .push([0.0, 1.0, 0.0])
///     .seconds(1.2);
/// # let _ = (shot, smoke);
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Trail {
    color: [f32; 3],
    pub(crate) from: [f32; 3],
    rate: f32,
    size: f32,
    speed: f32,
    seconds: f32,
    push: [f32; 3],
    gravity: f32,
    top_speed: f32,
}

impl Trail {
    /// `color` is red, green and blue.
    pub fn new(color: [f32; 3]) -> Self {
        Self { color, from: [0.0; 3], rate: 30.0, size: 0.1, speed: 0.3, seconds: 0.6, push: [0.0; 3], gravity: 0.0, top_speed: 100.0 }
    }

    /// Where on the entity the dots come out: a step from its middle that turns with it. The middle without this call.
    /// A 2D game ignores the third number, here and in [`Trail::push`].
    pub fn from(mut self, step: [f32; 3]) -> Self {
        self.from = step;
        self
    }

    /// How many dots come out in a second, at most 500. 30 without this call.
    pub fn rate(mut self, dots: f32) -> Self {
        self.rate = dots.clamp(0.0, MAX_RATE);
        self
    }

    /// The radius of a dot at the start. 0.1 without this call.
    pub fn size(mut self, radius: f32) -> Self {
        self.size = radius;
        self
    }

    /// How fast the fastest dots drift away from the way of the entity, in units per second. The others are up to three
    /// times slower. 0.3 without this call; with 0 the dots stay where they came out.
    pub fn speed(mut self, speed: f32) -> Self {
        self.speed = speed;
        self
    }

    /// How long a dot lasts, at most 10. 0.6 without this call.
    pub fn seconds(mut self, seconds: f32) -> Self {
        self.seconds = seconds.clamp(0.0, MAX_SECONDS);
        self
    }

    /// A speed that all dots get on top of their own. It does not turn with the entity: `[0.0, 1.0, 0.0]` is always up.
    pub fn push(mut self, velocity: [f32; 3]) -> Self {
        self.push = velocity;
        self
    }

    /// How fast the dots fall (down is -y), in units per second in a second. They do not fall without this call.
    pub fn gravity(mut self, gravity: f32) -> Self {
        self.gravity = gravity;
        self
    }

    /// An entity that moves faster than this, in units per second, has jumped to another place, and no dots lie on the
    /// way. 100 without this call: raise it for something that really is so fast.
    pub fn top_speed(mut self, speed: f32) -> Self {
        self.top_speed = speed;
        self
    }

    fn shows(&self) -> bool {
        let numbers = [self.rate, self.size, self.speed, self.seconds, self.gravity];
        let finite = numbers.iter().chain(&self.color).chain(&self.from).chain(&self.push).all(|n| n.is_finite());
        finite && self.rate > 0.0 && self.size > 0.0 && self.seconds > 0.0
    }
}

/// An entity with a trail, as the last picture showed it.
#[derive(Debug)]
struct Source {
    /// Where its dots came out.
    at: [f32; 3],
    /// The part of the next dot that is done, `0..1`.
    part: f32,
    /// The trail was asked for in the picture that is being made.
    seen: bool,
}

#[derive(Debug)]
struct Live {
    dot: Dot,
    velocity: [f32; 3],
    gravity: f32,
    seconds: f32,
    age: f32,
    /// What it is drawn under in 2D (see [`Trails::leave`]).
    order: i32,
}

impl Live {
    fn now(&self) -> Dot {
        let mut pos: [f32; 3] = std::array::from_fn(|axis| self.dot.pos[axis] + self.velocity[axis] * self.age);
        pos[1] -= 0.5 * self.gravity * self.age * self.age;
        let left = 1.0 - self.age / self.seconds;
        let [r, g, b, _] = self.dot.color;
        Dot { pos, radius: self.dot.radius * left, color: [r, g, b, left.sqrt()] }
    }
}

/// The trails of all entities, between two pictures.
#[derive(Debug, Default)]
pub(crate) struct Trails {
    /// How far the next picture is after the last one. 0 while the game stands still.
    pub seconds: f32,
    sources: BTreeMap<Entity, Source>,
    /// The oldest first, apart from the ages inside one picture.
    live: Vec<Live>,
    /// How many dots there were: each one drifts in its own way.
    started: u32,
}

impl Trails {
    /// A jump of the timeline: no dot of the old one stays.
    pub fn reset(&mut self) {
        self.sources.clear();
        self.live.clear();
    }

    /// Makes the dots older for the next picture. `false` while the game stands still: then no trail is asked for.
    pub fn begin(&mut self) -> bool {
        if self.seconds.is_nan() || self.seconds <= 0.0 {
            return false;
        }
        for live in &mut self.live {
            live.age += self.seconds;
        }
        self.live.retain(|live| live.age < live.seconds);
        true
    }

    /// The dots that `entity` left since the last picture. `at` is where they come out now. `flat`: they stay in the
    /// plane. `order` comes back from [`Trails::dots`].
    pub fn leave(&mut self, entity: Entity, trail: &Trail, at: [f32; 3], flat: bool, order: i32) {
        if !trail.shows() || !at.iter().all(|n| n.is_finite()) {
            return;
        }
        let source = self.sources.entry(entity).or_insert(Source { at, part: 0.0, seen: false });
        if std::mem::replace(&mut source.seen, true) {
            return; // the entity is drawn in two pieces
        }
        let before = std::mem::replace(&mut source.at, at);
        let way = (0..3).map(|axis| (at[axis] - before[axis]).powi(2)).sum::<f32>().sqrt();
        if way > trail.top_speed * self.seconds {
            return;
        }
        let all = source.part + trail.rate * self.seconds;
        let count = all.floor();
        source.part = all - count;
        // After a long stop of the window the first ones are over already.
        let over = (count - trail.rate * trail.seconds).ceil().max(0.0) as u32;
        for number in over..count as u32 {
            let age = (all - 1.0 - number as f32) / trail.rate;
            let back = (age / self.seconds).clamp(0.0, 1.0);
            let pos = std::array::from_fn(|axis| at[axis] + (before[axis] - at[axis]) * back);
            let random = |which: u32| unit(self.started, which);
            let angle = random(0) * std::f32::consts::TAU;
            let z = if flat { 0.0 } else { random(1) * 2.0 - 1.0 };
            let around = (1.0 - z * z).sqrt();
            let speed = trail.speed * (1.0 + 2.0 * random(2)) / 3.0;
            let direction = [angle.cos() * around, angle.sin() * around, z];
            let velocity = std::array::from_fn(|axis| direction[axis] * speed + trail.push[axis]);
            self.started = self.started.wrapping_add(1);
            if age < trail.seconds {
                let dot = Dot { pos, radius: trail.size, color: [trail.color[0], trail.color[1], trail.color[2], 1.0] };
                self.live.push(Live { dot, velocity, gravity: trail.gravity, seconds: trail.seconds, age, order });
            }
        }
    }

    /// All trails of the picture are asked for: the entities without one are forgotten. Their dots stay until they vanish.
    pub fn end(&mut self) {
        self.sources.retain(|_, source| std::mem::take(&mut source.seen));
        let over = self.live.len().saturating_sub(MAX_LIVE_DOTS);
        self.live.drain(..over);
    }

    /// The dots of the picture with their order, the lowest first and the oldest first among equal ones.
    pub fn dots(&self) -> Vec<(i32, Dot)> {
        let mut dots: Vec<(i32, Dot)> = self.live.iter().map(|live| (live.order, live.now())).collect();
        dots.sort_by_key(|(order, _)| *order); // stable
        dots
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    const WHITE: [f32; 3] = [1.0; 3];

    fn entity(index: u32) -> Entity {
        Entity { index, version: 1 }
    }

    /// One picture, `seconds` after the last one, with the trails of `entities`.
    fn picture(trails: &mut Trails, seconds: f32, entities: &[(Entity, Trail, [f32; 3])]) -> Vec<Dot> {
        trails.seconds = seconds;
        if trails.begin() {
            for (entity, trail, at) in entities {
                trails.leave(*entity, trail, *at, false, 0);
            }
            trails.end();
        }
        trails.dots().into_iter().map(|(_, dot)| dot).collect()
    }

    /// The places (x) of the dots behind an entity that goes 6 units per second for one second.
    fn way(frames: &[f32], trail: Trail) -> Vec<f32> {
        let mut trails = Trails::default();
        picture(&mut trails, 0.01, &[(entity(0), trail, [0.0; 3])]);
        trails.sources.values_mut().for_each(|source| source.part = 0.0);
        let (mut time, mut frames) = (0.0, frames.iter().cycle());
        while time < 1.0 {
            let seconds = frames.next().unwrap().min(1.0 - time);
            time += seconds;
            picture(&mut trails, seconds, &[(entity(0), trail, [time * 6.0, 0.0, 0.0])]);
        }
        trails.dots().iter().map(|(_, dot)| dot.pos[0]).collect()
    }

    #[test]
    fn the_dots_lie_evenly_on_the_way_whatever_the_length_of_the_frames() {
        let trail = Trail::new(WHITE).rate(20.5).speed(0.0).seconds(0.5);
        for frames in [&[1.0 / 144.0][..], &[1.0 / 60.0], &[0.25], &[0.004, 0.3, 0.011]] {
            let places = way(frames, trail);
            // Dot n comes out after n / 20.5 seconds; the ones of the last half second are left.
            let expected: Vec<f32> = (11..=20).map(|n| n as f32 / 20.5 * 6.0).collect();
            assert_eq!(places.len(), expected.len(), "{frames:?}: {places:?}");
            for (place, expected) in places.iter().zip(&expected) {
                assert!((place - expected).abs() < 1e-3, "{frames:?}: {place} instead of {expected}");
            }
        }
    }

    #[test]
    fn a_dot_drifts_falls_gets_smaller_and_vanishes_also_after_its_entity() {
        let mut trails = Trails::default();
        let trail = Trail::new([1.0, 0.5, 0.0]).rate(10.0).size(0.2).speed(0.0).seconds(1.0).push([2.0, 0.0, 0.0]).gravity(8.0);
        let of = [(entity(0), trail, [1.0, 2.0, 3.0])];
        let first = picture(&mut trails, 0.1, &of);
        assert_eq!(first, [Dot { pos: [1.0, 2.0, 3.0], radius: 0.2, color: [1.0, 0.5, 0.0, 1.0] }]);

        let [half] = picture(&mut trails, 0.5, &[])[..] else { panic!("one dot, and the entity is gone") };
        assert!((half.pos[0] - 2.0).abs() < 1e-5 && (half.pos[1] - 1.0).abs() < 1e-5 && half.pos[2] == 3.0, "{half:?}");
        assert!((half.radius - 0.1).abs() < 1e-6 && half.color[3] < 1.0);
        assert!(trails.sources.is_empty());
        assert!(picture(&mut trails, 0.5, &[]).is_empty());
    }

    #[test]
    fn flat_dots_drift_in_the_plane_and_not_all_alike() {
        let trail = Trail::new(WHITE).rate(100.0).speed(3.0).seconds(10.0);
        for flat in [true, false] {
            let mut trails = Trails { seconds: 1.0, ..Trails::default() };
            trails.begin();
            trails.leave(entity(0), &trail, [0.0; 3], flat, 0);
            trails.end();
            let speeds: Vec<f32> = trails.live.iter().map(|live| live.velocity.iter().map(|v| v * v).sum::<f32>().sqrt()).collect();
            assert!(speeds.len() >= 99 && speeds.iter().all(|speed| (0.999..=3.001).contains(speed)), "{speeds:?}");
            assert_eq!(trails.live.iter().all(|live| live.velocity[2] == 0.0), flat);
            for axis in 0..2 {
                assert!(trails.live.iter().any(|live| live.velocity[axis] > 0.5) && trails.live.iter().any(|live| live.velocity[axis] < -0.5));
            }
        }
    }

    #[test]
    fn a_pause_holds_the_dots_and_a_reset_clears_them() {
        let mut trails = Trails::default();
        let of = [(entity(0), Trail::new(WHITE), [0.0; 3])];
        let shown = picture(&mut trails, 0.2, &of);
        assert!(shown.len() > 3);
        for paused in [0.0, -1.0, f32::NAN] {
            assert_eq!(picture(&mut trails, paused, &of), shown);
        }
        trails.reset();
        assert!(picture(&mut trails, 0.0, &of).is_empty());
    }

    #[test]
    fn no_dots_lie_on_the_way_of_a_jump() {
        let trail = Trail::new(WHITE).rate(60.0).speed(0.0);
        let mut trails = Trails::default();
        for x in [0.0, 0.1, 50.0, 50.1] {
            picture(&mut trails, 1.0 / 30.0, &[(entity(0), trail, [x, 0.0, 0.0])]);
        }
        let places: Vec<f32> = trails.dots().iter().map(|(_, dot)| dot.pos[0]).collect();
        assert!(places.iter().any(|x| *x <= 0.1) && places.iter().any(|x| *x >= 50.0), "{places:?}");
        assert!(places.iter().all(|x| *x <= 0.1 || *x >= 50.0), "{places:?}");

        let fast = picture(&mut trails, 1.0 / 30.0, &[(entity(0), trail.top_speed(f32::INFINITY), [0.0; 3])]);
        assert!(fast.iter().any(|dot| (1.0..49.0).contains(&dot.pos[0])), "{fast:?}");
    }

    #[test]
    fn what_cannot_be_drawn_is_left_out_and_the_oldest_dots_make_room() {
        let mut trails = Trails::default();
        let good = Trail::new(WHITE);
        let bad = [good.rate(0.0), good.rate(f32::NAN), good.size(0.0), good.seconds(-1.0), good.speed(f32::INFINITY), good.from([f32::NAN; 3])];
        for trail in bad {
            assert!(picture(&mut trails, 0.5, &[(entity(0), trail, [0.0; 3])]).is_empty(), "{trail:?}");
        }
        assert!(picture(&mut trails, 0.5, &[(entity(0), good, [f32::NAN, 0.0, 0.0])]).is_empty());
        // An hour without a picture costs no more than the time of one trail.
        assert!(picture(&mut trails, 3600.0, &[(entity(0), good, [0.0; 3])]).len() <= 18);

        trails.reset();
        picture(&mut trails, 0.1, &[(entity(0), good.seconds(10.0), [9.0; 3])]);
        let many: Vec<_> = (1..10).map(|n| (entity(n), good.rate(1e9).seconds(10.0).speed(0.0), [0.0; 3])).collect();
        let dots = picture(&mut trails, 1.0, &many);
        assert_eq!(dots.len(), MAX_LIVE_DOTS);
        assert!(dots.iter().all(|dot| dot.pos == [0.0; 3]), "the first ones are gone");
    }
}
