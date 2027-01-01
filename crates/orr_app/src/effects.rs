//! Bursts of small dots that fly apart, texts that rise, a picture that shakes and a color over the window, all for a
//! moment: the answer of the picture to a hit, a pick-up, a landing.
//!
//! Only the views have them. The simulation never sees them, so they change no checksum, save or recording. A dot
//! is not stored: its place follows from the burst, its number and the age of the burst, so a burst costs the same
//! at every frame rate and a picture of `--screenshot` is always the same.
//!
//! `orr_view::particles` is the pool of the effect files of the editor (emitters, presets, a renderer of its own).
//! These dots are ordinary shapes of the draw list instead, so they work in 2D and 3D and in every render path.

use orr_bridge::EventKey;

use crate::flash::{self, Flash};
use crate::overlay::LabelItem;
use crate::shake::{self, Shake};

/// The most dots of one burst.
const MAX_DOTS: u32 = 256;
/// The most dots at a time. The oldest bursts go first.
const MAX_LIVE_DOTS: u32 = 2048;
/// The most rising texts at a time. The oldest ones go first.
const MAX_LIVE_POPUPS: usize = 128;
/// The most shakes at a time. The oldest ones go first.
const MAX_LIVE_SHAKES: usize = 32;
/// The most flashes at a time. The oldest ones go first.
const MAX_LIVE_FLASHES: usize = 32;
/// The longest time an effect lasts, in seconds.
pub(crate) const MAX_SECONDS: f32 = 10.0;

/// Dots that fly out of one place, get smaller and vanish. For [`crate::App::on_event_burst`] and
/// [`crate::ViewContext::burst`].
///
/// The numbers are in the units of the world and in seconds:
///
/// ```
/// use orr_app::Burst;
///
/// let coin = Burst::flat([2.0, 1.0], [1.0, 0.8, 0.2]); // a 2D game
/// let landing = Burst::new([0.0, 0.0, 3.0], [0.6, 0.6, 0.6]) // a 3D game
///     .count(24)
///     .size(0.08)
///     .speed(2.0)
///     .seconds(0.4)
///     .push([0.0, 2.0, 0.0])
///     .gravity(9.8);
/// # let _ = (coin, landing);
/// ```
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Burst {
    at: [f32; 3],
    color: [f32; 3],
    flat: bool,
    count: u32,
    size: f32,
    speed: f32,
    seconds: f32,
    push: [f32; 3],
    gravity: f32,
}

impl Burst {
    /// A burst in space: the dots fly in all directions. `color` is red, green and blue, like in `Style3`.
    pub fn new(at: [f32; 3], color: [f32; 3]) -> Self {
        Self { at, color, flat: false, count: 16, size: 0.12, speed: 3.0, seconds: 0.5, push: [0.0; 3], gravity: 0.0 }
    }

    /// A burst of a 2D game: the dots stay in the plane.
    pub fn flat(at: [f32; 2], color: [f32; 3]) -> Self {
        Self { flat: true, ..Self::new([at[0], at[1], 0.0], color) }
    }

    /// How many dots, at most 256. 16 without this call.
    pub fn count(mut self, count: u32) -> Self {
        self.count = count.min(MAX_DOTS);
        self
    }

    /// The radius of a dot at the start. 0.12 without this call.
    pub fn size(mut self, radius: f32) -> Self {
        self.size = radius;
        self
    }

    /// How fast the fastest dots fly, in units per second. The others are up to three times slower. 3 without this call.
    pub fn speed(mut self, speed: f32) -> Self {
        self.speed = speed;
        self
    }

    /// How long the burst lasts, at most 10. Half a second without this call.
    pub fn seconds(mut self, seconds: f32) -> Self {
        self.seconds = seconds.min(MAX_SECONDS);
        self
    }

    /// A speed that all dots get on top of their own, for example up, or away from a wall.
    pub fn push(mut self, velocity: [f32; 3]) -> Self {
        self.push = velocity;
        self
    }

    /// How fast the dots fall (down is -y), in units per second in a second. They do not fall without this call.
    pub fn gravity(mut self, gravity: f32) -> Self {
        self.gravity = gravity;
        self
    }

    /// Whether there is anything to draw. A number that is not finite would reach the graphics card.
    fn shows(&self) -> bool {
        let numbers = [self.size, self.speed, self.seconds, self.gravity];
        let finite = numbers.iter().chain(&self.at).chain(&self.color).chain(&self.push).all(|n| n.is_finite());
        finite && self.count > 0 && self.size > 0.0 && self.seconds > 0.0
    }

    fn dot(&self, seed: u32, number: u32, age: f32) -> Dot {
        let random = |which: u32| unit(seed, number * 3 + which);
        let angle = random(0) * std::f32::consts::TAU;
        // The height of an even spread over a sphere; a flat burst has none.
        let z = if self.flat { 0.0 } else { random(1) * 2.0 - 1.0 };
        let around = (1.0 - z * z).sqrt();
        let direction = [angle.cos() * around, angle.sin() * around, z];
        let speed = self.speed * (1.0 + 2.0 * random(2)) / 3.0;
        let mut pos: [f32; 3] = std::array::from_fn(|axis| self.at[axis] + (direction[axis] * speed + self.push[axis]) * age);
        pos[1] -= 0.5 * self.gravity * age * age;
        let left = 1.0 - age / self.seconds;
        Dot { pos, radius: self.size * left, color: [self.color[0], self.color[1], self.color[2], left.sqrt()] }
    }
}

/// An even number in `0..1` that depends on `seed` and `number` only.
pub(crate) fn unit(seed: u32, number: u32) -> f32 {
    let mut x = (u64::from(seed) << 32 | u64::from(number)).wrapping_add(0x9e37_79b9_7f4a_7c15);
    x = (x ^ (x >> 30)).wrapping_mul(0xbf58_476d_1ce4_e5b9);
    x = (x ^ (x >> 27)).wrapping_mul(0x94d0_49bb_1331_11eb);
    ((x ^ (x >> 31)) >> 40) as f32 / (1u32 << 24) as f32
}

/// One dot of a [`Burst`] as this frame shows it (see [`crate::Overlay::dots`]).
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Dot {
    /// A 2D run draws `x` and `y` and ignores `z`.
    pub pos: [f32; 3],
    pub radius: f32,
    /// The last number is the opacity. A 3D run draws solid dots and ignores it.
    pub color: [f32; 4],
}

/// A short text that rises over a place in the world and fades: `+1` over a coin, the damage of a hit. For
/// [`crate::App::on_event_popup`] and [`crate::ViewContext::popup`].
///
/// ```
/// use orr_app::Popup;
///
/// let coin = Popup::flat([2.0, 1.0], [1.0, 0.8, 0.2], "+1"); // a 2D game
/// let hit = Popup::new([0.0, 1.0, 3.0], [1.0, 0.3, 0.2], format!("-{}", 25)) // a 3D game
///     .size(28.0)
///     .rise(1.5)
///     .seconds(1.2);
/// # let _ = (coin, hit);
/// ```
///
/// It is drawn like [`crate::Overlay::label3`]: one line, centered, over the shapes of the world and under all panels.
#[derive(Clone, Debug, PartialEq)]
pub struct Popup {
    at: [f32; 3],
    color: [f32; 3],
    text: String,
    size: f32,
    rise: f32,
    seconds: f32,
}

impl Popup {
    /// `text` over a point in space. `color` is red, green and blue.
    pub fn new(at: [f32; 3], color: [f32; 3], text: impl Into<String>) -> Self {
        Self { at, color, text: text.into(), size: 20.0, rise: 1.0, seconds: 0.8 }
    }

    /// `text` over a point of a 2D game.
    pub fn flat(at: [f32; 2], color: [f32; 3], text: impl Into<String>) -> Self {
        Self::new([at[0], at[1], 0.0], color, text)
    }

    /// The height of a capital letter in pixels, larger in a large window (see [`crate::Overlay::ui_scale`]). 20 without
    /// this call.
    pub fn size(mut self, size: f32) -> Self {
        self.size = size;
        self
    }

    /// How far it rises (up is +y) while it lasts, in units of the world. 1 without this call.
    pub fn rise(mut self, rise: f32) -> Self {
        self.rise = rise;
        self
    }

    /// How long it lasts, at most 10. 0.8 seconds without this call.
    pub fn seconds(mut self, seconds: f32) -> Self {
        self.seconds = seconds.min(MAX_SECONDS);
        self
    }

    fn shows(&self) -> bool {
        let finite = [self.size, self.rise, self.seconds].iter().chain(&self.at).chain(&self.color).all(|n| n.is_finite());
        finite && !self.text.is_empty() && self.size > 0.0 && self.seconds > 0.0
    }

    /// It rises fast and then slower, and starts to fade at half of its time.
    fn label(&self, age: f32) -> LabelItem {
        let left = 1.0 - age / self.seconds;
        let [x, y, z] = self.at;
        LabelItem {
            at: [x, y + self.rise * (1.0 - left * left), z],
            size: self.size,
            color: [self.color[0], self.color[1], self.color[2], (left * 2.0).min(1.0)],
            text: self.text.clone(),
        }
    }
}

/// What an event of the game can show for a moment.
pub(crate) enum Effect {
    Burst(Burst),
    Popup(Popup),
    Shake(Shake),
    Flash(Flash),
}

impl Effect {
    fn shows(&self) -> bool {
        match self {
            Effect::Burst(burst) => burst.shows(),
            Effect::Popup(popup) => popup.shows(),
            Effect::Shake(shake) => shake.shows(),
            Effect::Flash(flash) => flash.shows(),
        }
    }

    fn seconds(&self) -> f32 {
        match self {
            Effect::Burst(burst) => burst.seconds,
            Effect::Popup(popup) => popup.seconds,
            Effect::Shake(shake) => shake.seconds,
            Effect::Flash(flash) => flash.seconds,
        }
    }
}

impl From<Burst> for Effect {
    fn from(burst: Burst) -> Self {
        Effect::Burst(burst)
    }
}

impl From<Popup> for Effect {
    fn from(popup: Popup) -> Self {
        Effect::Popup(popup)
    }
}

impl From<Shake> for Effect {
    fn from(shake: Shake) -> Self {
        Effect::Shake(shake)
    }
}

impl From<Flash> for Effect {
    fn from(flash: Flash) -> Self {
        Effect::Flash(flash)
    }
}

struct Live {
    /// The predicted event that started it, while a rollback can still cancel it.
    guess: Option<EventKey>,
    effect: Effect,
    seed: u32,
    age: f32,
}

/// The effects that are on the screen, the oldest first.
#[derive(Default)]
pub(crate) struct Effects {
    live: Vec<Live>,
    /// How many effects there were: each burst flies apart in its own way.
    started: u32,
}

impl Effects {
    /// `age`: how many seconds ago it began.
    pub(crate) fn start(&mut self, guess: Option<EventKey>, effect: impl Into<Effect>, age: f32) {
        let effect = effect.into();
        if !effect.shows() || age >= effect.seconds() {
            return;
        }
        self.live.push(Live { guess, effect, seed: self.started, age });
        self.started = self.started.wrapping_add(1);
        let (mut dots, mut popups, mut shakes, mut flashes) = (0, 0, 0, 0);
        for live in &self.live {
            match &live.effect {
                Effect::Burst(burst) => dots += burst.count,
                Effect::Popup(_) => popups += 1,
                Effect::Shake(_) => shakes += 1,
                Effect::Flash(_) => flashes += 1,
            }
        }
        // The oldest ones of the kind that is over its limit make room.
        self.live.retain(|live| {
            match &live.effect {
                Effect::Burst(burst) if dots > MAX_LIVE_DOTS => dots -= burst.count,
                Effect::Popup(_) if popups > MAX_LIVE_POPUPS => popups -= 1,
                Effect::Shake(_) if shakes > MAX_LIVE_SHAKES => shakes -= 1,
                Effect::Flash(_) if flashes > MAX_LIVE_FLASHES => flashes -= 1,
                _ => return true,
            }
            false
        });
    }

    /// The event of `key` came true: its effects can no longer be canceled.
    pub(crate) fn settle(&mut self, key: EventKey) {
        for live in self.live.iter_mut().filter(|live| live.guess == Some(key)) {
            live.guess = None;
        }
    }

    pub(crate) fn cancel(&mut self, key: EventKey) {
        self.live.retain(|live| live.guess != Some(key));
    }

    /// The guesses are forgotten: nothing would cancel them any more.
    pub(crate) fn drop_guesses(&mut self) {
        self.live.retain(|live| live.guess.is_none());
    }

    pub(crate) fn clear(&mut self) {
        self.live.clear();
    }

    pub(crate) fn advance(&mut self, seconds: f32) {
        for live in &mut self.live {
            live.age += seconds;
        }
        self.live.retain(|live| live.age < live.effect.seconds());
    }

    pub(crate) fn dots(&self) -> impl Iterator<Item = Dot> + '_ {
        let bursts = self.live.iter().filter_map(|live| match &live.effect {
            Effect::Burst(burst) => Some((live, burst)),
            _ => None,
        });
        bursts.flat_map(|(live, burst)| (0..burst.count).map(|number| burst.dot(live.seed, number, live.age)))
    }

    /// The rising texts. Their size is that of a small window.
    pub(crate) fn labels(&self) -> impl Iterator<Item = LabelItem> + '_ {
        self.live.iter().filter_map(|live| match &live.effect {
            Effect::Popup(popup) => Some(popup.label(live.age)),
            _ => None,
        })
    }

    /// How far the picture is from its place: to the right and up, in units of the world.
    pub(crate) fn shake(&self) -> [f32; 2] {
        shake::sum(self.live.iter().filter_map(|live| match &live.effect {
            Effect::Shake(shake) => Some((shake, live.seed, live.age)),
            _ => None,
        }))
    }

    /// The color over the world. Its opacity is 0 when nothing flashes.
    pub(crate) fn flash(&self) -> [f32; 4] {
        flash::blend(self.live.iter().filter_map(|live| match &live.effect {
            Effect::Flash(flash) => Some((flash, live.age)),
            _ => None,
        }))
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    fn after(burst: Burst, seconds: f32) -> Vec<Dot> {
        let mut effects = Effects::default();
        effects.start(None, burst, 0.0);
        effects.advance(seconds);
        effects.dots().collect()
    }

    fn way(dot: &Dot, from: [f32; 3]) -> f32 {
        (0..3).map(|axis| (dot.pos[axis] - from[axis]).powi(2)).sum::<f32>().sqrt()
    }

    #[test]
    fn the_dots_start_in_one_place_fly_apart_get_smaller_and_vanish() {
        let at = [1.0, 2.0, 3.0];
        let burst = Burst::new(at, [1.0, 0.5, 0.0]).count(40).size(0.2).speed(4.0).seconds(1.0);
        assert!(after(burst, 0.0).iter().all(|dot| dot.pos == at && dot.radius == 0.2 && dot.color == [1.0, 0.5, 0.0, 1.0]));

        let half = after(burst, 0.5);
        assert_eq!(half.len(), 40);
        for dot in &half {
            assert!((0.66..=2.001).contains(&way(dot, at)), "between a third of the speed and all of it: {dot:?}");
            assert!((dot.radius - 0.1).abs() < 1e-6 && dot.color[3] < 1.0);
        }
        for axis in 0..3 {
            assert!(half.iter().any(|dot| dot.pos[axis] > at[axis] + 0.3) && half.iter().any(|dot| dot.pos[axis] < at[axis] - 0.3), "both ways on axis {axis}");
        }
        assert!(after(burst, 1.0).is_empty());
    }

    #[test]
    fn a_flat_burst_stays_in_the_plane_and_push_and_gravity_move_every_dot_alike() {
        let burst = Burst::flat([1.0, 2.0], [1.0; 3]).seconds(1.0);
        let plain = after(burst, 0.5);
        assert!(plain.iter().all(|dot| dot.pos[2] == 0.0));
        for (dot, moved) in plain.iter().zip(after(burst.push([2.0, 0.0, 0.0]).gravity(8.0), 0.5)) {
            assert!((moved.pos[0] - dot.pos[0] - 1.0).abs() < 1e-5);
            assert!((moved.pos[1] - dot.pos[1] + 1.0).abs() < 1e-5, "8 * 0.5 * 0.5 / 2 down");
        }
    }

    #[test]
    fn the_way_does_not_depend_on_the_frame_rate_and_two_bursts_differ() {
        let burst = Burst::new([0.0; 3], [1.0; 3]).gravity(5.0);
        let (mut slow, mut fast) = (Effects::default(), Effects::default());
        slow.start(None, burst, 0.0);
        fast.start(None, burst, 0.0);
        slow.advance(0.25);
        for _ in 0..16 {
            fast.advance(0.25 / 16.0);
        }
        assert_eq!(slow.dots().collect::<Vec<_>>(), fast.dots().collect::<Vec<_>>());

        slow.start(None, burst, 0.0);
        slow.advance(0.1);
        let dots: Vec<Dot> = slow.dots().collect();
        assert_ne!(dots[16].pos, after(burst, 0.1)[0].pos);
    }

    #[test]
    fn a_burst_that_cannot_be_drawn_is_left_out_and_the_oldest_ones_make_room() {
        let mut effects = Effects::default();
        let good = Burst::new([0.0; 3], [1.0; 3]);
        for bad in [good.count(0), good.size(0.0), good.seconds(0.0), good.seconds(-1.0), good.speed(f32::NAN), Burst::flat([f32::INFINITY, 0.0], [1.0; 3])] {
            effects.start(None, bad, 0.0);
        }
        effects.start(None, good, 0.5); // it is over
        assert_eq!(effects.dots().count(), 0);

        effects.start(None, Burst::new([9.0; 3], [1.0; 3]).count(1), 0.0);
        for _ in 0..20 {
            effects.start(None, good.count(100_000), 0.0);
        }
        assert_eq!(effects.dots().count(), MAX_LIVE_DOTS as usize);
        assert!(effects.dots().all(|dot| dot.pos == [0.0; 3]), "the first one is gone");
    }

    #[test]
    fn a_popup_rises_fades_and_goes_at_the_end_of_its_time() {
        let mut effects = Effects::default();
        effects.start(None, Popup::flat([1.0, 2.0], [1.0, 0.5, 0.0], "+1").size(30.0).rise(2.0).seconds(1.0), 0.0);
        let now = |effects: &Effects| effects.labels().next().map(|label| (label.at, label.color[3]));
        let first = LabelItem { at: [1.0, 2.0, 0.0], size: 30.0, color: [1.0, 0.5, 0.0, 1.0], text: "+1".to_string() };
        assert_eq!(effects.labels().collect::<Vec<_>>(), [first]);
        assert_eq!(effects.dots().count(), 0);
        effects.advance(0.5);
        assert_eq!(now(&effects), Some(([1.0, 3.5, 0.0], 1.0)), "most of the way is behind it, and it is still solid");
        effects.advance(0.25);
        assert_eq!(now(&effects), Some(([1.0, 3.875, 0.0], 0.5)));
        effects.advance(0.25);
        assert_eq!(now(&effects), None);
    }

    #[test]
    fn a_popup_that_cannot_be_drawn_is_left_out_and_popups_and_dots_do_not_push_each_other_out() {
        let mut effects = Effects::default();
        let good = |text: &str| Popup::new([0.0; 3], [1.0; 3], text);
        for bad in [good(""), good("a").size(0.0), good("a").seconds(0.0), good("a").rise(f32::NAN), Popup::flat([f32::INFINITY, 0.0], [1.0; 3], "a")] {
            effects.start(None, bad, 0.0);
        }
        assert_eq!(effects.labels().count(), 0);

        effects.start(None, Burst::new([0.0; 3], [1.0; 3]).count(7), 0.0);
        for number in 0..=MAX_LIVE_POPUPS {
            effects.start(None, good(&number.to_string()), 0.0);
        }
        assert_eq!(effects.labels().count(), MAX_LIVE_POPUPS);
        assert_eq!(effects.labels().next().unwrap().text, "1", "the oldest text went");
        assert_eq!(effects.dots().count(), 7, "the burst is older and stays");
        for _ in 0..MAX_LIVE_DOTS / MAX_DOTS {
            effects.start(None, Burst::new([0.0; 3], [1.0; 3]).count(MAX_DOTS), 0.0);
        }
        assert_eq!(effects.dots().count(), MAX_LIVE_DOTS as usize);
        assert_eq!(effects.labels().count(), MAX_LIVE_POPUPS);
    }

    #[test]
    fn a_shake_that_cannot_be_shown_is_left_out_and_shakes_push_out_only_shakes() {
        let mut effects = Effects::default();
        for bad in [Shake::new(0.0), Shake::new(-1.0), Shake::new(f32::NAN), Shake::new(f32::INFINITY), Shake::new(1.0).seconds(0.0)] {
            effects.start(None, bad, 0.0);
        }
        assert!(effects.live.is_empty());

        effects.start(None, Burst::new([0.0; 3], [1.0; 3]).count(7), 0.0);
        effects.start(None, Popup::new([0.0; 3], [1.0; 3], "a"), 0.0);
        for _ in 0..MAX_LIVE_SHAKES + 5 {
            effects.start(None, Shake::new(1.0), 0.0);
        }
        assert_eq!(effects.live.len(), MAX_LIVE_SHAKES + 2);
        assert_eq!((effects.dots().count(), effects.labels().count()), (7, 1));
        effects.advance(0.1);
        assert_ne!(effects.shake(), [0.0; 2]);
        effects.advance(0.25);
        assert_eq!(effects.shake(), [0.0; 2], "it is over");
    }

    #[test]
    fn a_flash_that_cannot_be_shown_is_left_out_and_flashes_push_out_only_flashes() {
        let mut effects = Effects::default();
        let good = Flash::new([1.0; 4]);
        for bad in [Flash::new([1.0, 1.0, 1.0, 0.0]), Flash::new([f32::NAN, 0.0, 0.0, 1.0]), good.seconds(0.0), good.seconds(f32::NAN)] {
            effects.start(None, bad, 0.0);
        }
        assert!(effects.live.is_empty());

        effects.start(None, Shake::new(1.0), 0.0);
        for _ in 0..MAX_LIVE_FLASHES + 5 {
            effects.start(None, good.seconds(1.0), 0.0);
        }
        assert_eq!(effects.live.len(), MAX_LIVE_FLASHES + 1);
        assert_eq!(effects.flash(), [1.0; 4]);
        effects.advance(0.5);
        assert_eq!(effects.flash()[3], 0.5);
        effects.advance(0.5);
        assert_eq!(effects.flash(), [0.0; 4], "it is over");
    }
}
