//! How much work the pictures of a 3D game take (see [`crate::App::quality`]).

use orr_render::Settings3D;

/// The quality of the pictures of a 3D game. It changes the look only, never the simulation, so the players of a
/// networked game can each have their own. A 2D game draws the same at every level.
#[derive(Clone, Copy, Debug, Default, PartialEq, Eq)]
pub enum Quality {
    /// For weak graphics chips: no smoothing of edges, coarse shadows and round shapes with fewer sides.
    Low,
    /// No smoothing of edges, and shadows half as sharp as in `High`.
    Medium,
    /// Smooth edges (4 samples per pixel) and sharp shadows.
    #[default]
    High,
}

impl Quality {
    pub const ALL: [Quality; 3] = [Quality::Low, Quality::Medium, Quality::High];

    /// `low`, `medium` or `high`: the word of `--quality` and of the file that remembers it.
    pub fn name(self) -> &'static str {
        match self {
            Quality::Low => "low",
            Quality::Medium => "medium",
            Quality::High => "high",
        }
    }

    pub(crate) fn from_name(name: &str) -> Option<Self> {
        Self::ALL.into_iter().find(|quality| quality.name() == name)
    }

    /// The level that the key of the player goes to: one lower, and from the lowest back to the highest.
    pub(crate) fn next(self) -> Self {
        match self {
            Quality::High => Quality::Medium,
            Quality::Medium => Quality::Low,
            Quality::Low => Quality::High,
        }
    }

    /// One level lower. The lowest stays.
    pub(crate) fn lower(self) -> Self {
        if self == Quality::High { Quality::Medium } else { Quality::Low }
    }

    /// One level higher. The highest stays.
    pub(crate) fn higher(self) -> Self {
        if self == Quality::Low { Quality::Medium } else { Quality::High }
    }

    pub(crate) fn settings(self) -> Settings3D {
        match self {
            Quality::Low => Settings3D::LOW,
            Quality::Medium => Settings3D { msaa: 1, shadow_map_size: 1024, ..Settings3D::default() },
            Quality::High => Settings3D::default(),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn the_key_goes_through_every_level_and_each_one_asks_for_less() {
        assert_eq!(Quality::default(), Quality::High);
        assert_eq!(Quality::High.settings(), Settings3D::default(), "games look as before");
        let mut quality = Quality::High;
        for _ in 0..2 {
            let (more, less) = (quality.settings(), quality.next().settings());
            assert!(less.msaa <= more.msaa && less.shadow_map_size < more.shadow_map_size && less.mesh_segments <= more.mesh_segments);
            quality = quality.next();
        }
        assert_eq!((quality, quality.next()), (Quality::Low, Quality::High));
        for quality in Quality::ALL {
            assert_eq!(Quality::from_name(quality.name()), Some(quality));
        }
        assert_eq!(Quality::from_name("High"), None);
    }
}
