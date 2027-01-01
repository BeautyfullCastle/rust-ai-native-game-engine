//! A color over the whole window that fades: the red of a hit, the white of a blast, the black between two levels.

use crate::effects::MAX_SECONDS;

/// A color lies over the picture and goes away. For [`crate::App::on_event_flash`] and [`crate::ViewContext::flash`].
///
/// ```
/// use orr_app::Flash;
///
/// let hit = Flash::new([0.9, 0.1, 0.1, 0.35]);
/// let next_level = Flash::new([0.0, 0.0, 0.0, 1.0]).seconds(0.8); // the new level comes out of the dark
/// # let _ = (hit, next_level);
/// ```
///
/// It covers the world and its labels. The panels, pictures and texts of the window stay over it, so the score and the
/// menus can be read all the time.
#[derive(Clone, Copy, Debug, PartialEq)]
pub struct Flash {
    color: [f32; 4],
    pub(crate) seconds: f32,
}

impl Flash {
    /// `color` is red, green, blue and the opacity at the start: with 1.0 nothing of the world is seen at first.
    pub fn new(color: [f32; 4]) -> Self {
        Self { color, seconds: 0.3 }
    }

    /// How long it takes to go away, at most 10. 0.3 seconds without this call.
    pub fn seconds(mut self, seconds: f32) -> Self {
        self.seconds = seconds.clamp(0.0, MAX_SECONDS);
        self
    }

    pub(crate) fn shows(&self) -> bool {
        self.color.iter().all(|n| n.is_finite()) && self.color[3] > 0.0 && self.seconds.is_finite() && self.seconds > 0.0
    }

    /// The opacity at this age.
    fn opacity(&self, age: f32) -> f32 {
        self.color[3].min(1.0) * (1.0 - age / self.seconds).clamp(0.0, 1.0)
    }
}

/// The color of several flashes at once (each with its age), a later one over an earlier one. Together they hide no more
/// than the strongest of them: ten hits in one tick do not blind the player. The opacity is 0 when there is none.
pub(crate) fn blend<'a>(flashes: impl Iterator<Item = (&'a Flash, f32)>) -> [f32; 4] {
    let (mut color, mut covered, mut strongest) = ([0.0; 3], 0.0_f32, 0.0_f32);
    for (flash, age) in flashes {
        let opacity = flash.opacity(age);
        let together = opacity + covered * (1.0 - opacity);
        if together > 0.0 {
            color = std::array::from_fn(|c| color[c] + (flash.color[c] - color[c]) * opacity / together);
        }
        (covered, strongest) = (together, strongest.max(opacity));
    }
    [color[0], color[1], color[2], strongest]
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn a_flash_starts_with_its_color_and_fades_evenly() {
        let flash = Flash::new([1.0, 0.5, 0.0, 0.8]).seconds(2.0);
        for (age, opacity) in [(0.0, 0.8), (1.0, 0.4), (2.0, 0.0), (3.0, 0.0)] {
            let [red, green, blue, shown] = blend([(&flash, age)].into_iter());
            assert!((shown - opacity).abs() < 1e-6, "{age}: {shown}");
            assert!(opacity == 0.0 || [red, green, blue] == [1.0, 0.5, 0.0]);
        }
        assert_eq!(blend([(&Flash::new([0.0, 0.0, 0.0, 7.0]), 0.0)].into_iter())[3], 1.0, "no more than all of it");
        assert_eq!(Flash::new([1.0; 4]).seconds(99.0).seconds, MAX_SECONDS);
        assert_eq!(blend(std::iter::empty()), [0.0; 4]);
    }

    #[test]
    fn many_flashes_together_hide_no_more_than_the_strongest_and_the_last_color_lies_on_top() {
        let (red, blue) = (Flash::new([1.0, 0.0, 0.0, 0.4]), Flash::new([0.0, 0.0, 1.0, 0.4]));
        assert_eq!(blend([(&red, 0.0); 10].into_iter()), [1.0, 0.0, 0.0, 0.4]);
        let [r, _, b, opacity] = blend([(&red, 0.0), (&blue, 0.0)].into_iter());
        assert!(b > r && r > 0.0 && (r + b - 1.0).abs() < 1e-6 && opacity == 0.4, "{r} {b} {opacity}");
        let black = Flash::new([0.0, 0.0, 0.0, 1.0]);
        assert_eq!(blend([(&red, 0.0), (&black, 0.0)].into_iter()), [0.0, 0.0, 0.0, 1.0]);
    }
}
