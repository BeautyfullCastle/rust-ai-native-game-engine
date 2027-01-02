//! The music that the state of the game chooses (`App::music`), and that of the start menu (`App::menu_music`).

use std::f32::consts::FRAC_PI_2;

use orr_bridge::FrameView;

use crate::audio::{Audio, SoundHandle};

/// How long a track takes to go over into the next one, unless the game says so.
const CROSSFADE_SECONDS: f32 = 1.0;
const LONGEST_CROSSFADE: f32 = 60.0;
/// The longest step of a fade: a picture that took long must not make the music jump.
const LONGEST_STEP: f32 = 0.1;

pub(crate) type TrackOf = Box<dyn Fn(FrameView<'_>) -> Option<String>>;

struct Track {
    name: String,
    handle: SoundHandle,
    /// The volume of its clip, which the fade multiplies.
    full: f32,
    /// How far it is faded in, 0..=1.
    shown: f32,
}

impl Track {
    /// Goes `step` on (back when negative).
    fn fade(&mut self, step: f32, audio: &mut Audio) {
        let shown = (self.shown + step).clamp(0.0, 1.0);
        if shown != self.shown {
            self.shown = shown;
            // Two tracks on a quarter of a circle are together as loud as one.
            audio.set_volume(self.handle, self.full * (shown * FRAC_PI_2).sin());
        }
    }
}

/// See [`crate::Views::music`] and [`crate::App::menu_music`].
pub(crate) struct Music {
    track_of: Option<TrackOf>,
    /// The track of the start menu.
    menu: Option<String>,
    playing: Option<Track>,
    /// The tracks that fade out.
    leaving: Vec<Track>,
    /// The name without a sound that was told last.
    unknown: Option<String>,
    /// How long a track takes to go over into the next one; 0 is at once.
    crossfade: f32,
}

impl Default for Music {
    fn default() -> Self {
        Self { track_of: None, menu: None, playing: None, leaving: Vec::new(), unknown: None, crossfade: CROSSFADE_SECONDS }
    }
}

impl Music {
    pub(crate) fn choose(&mut self, track_of: TrackOf) {
        self.track_of = Some(track_of);
    }

    pub(crate) fn choose_for_menu(&mut self, track: String) {
        self.menu = Some(track);
    }

    pub(crate) fn fade_for(&mut self, seconds: f32) {
        self.crossfade = if seconds.is_nan() { 0.0 } else { seconds.clamp(0.0, LONGEST_CROSSFADE) };
    }

    pub(crate) fn is_chosen(&self) -> bool {
        self.track_of.is_some() || self.menu.is_some()
    }

    /// One picture of the start menu, or of the wait for the other players that began there.
    pub(crate) fn update_in_menu(&mut self, seconds: f32, audio: &mut Audio) {
        self.turn_to(self.menu.clone(), audio);
        self.fade(seconds, audio);
    }

    /// One picture of `seconds` real time. `frame` is the state that chooses; without one the track stays.
    pub(crate) fn update(&mut self, frame: Option<FrameView<'_>>, seconds: f32, audio: &mut Audio) {
        if let Some(frame) = frame {
            // A game that chooses nothing is silent: the track of the menu ends here.
            let wanted = self.track_of.as_ref().and_then(|track_of| track_of(frame));
            self.turn_to(wanted, audio);
        }
        self.fade(seconds, audio);
    }

    fn fade(&mut self, seconds: f32, audio: &mut Audio) {
        let step = if self.crossfade > 0.0 { seconds.clamp(0.0, LONGEST_STEP) / self.crossfade } else { 1.0 };
        if let Some(track) = &mut self.playing {
            track.fade(step, audio);
        }
        self.leaving.retain_mut(|track| {
            track.fade(-step, audio);
            if track.shown <= 0.0 {
                audio.stop(track.handle);
            }
            track.shown > 0.0
        });
    }

    fn turn_to(&mut self, wanted: Option<String>, audio: &mut Audio) {
        if self.playing.as_ref().map(|track| &track.name) == wanted.as_ref() {
            return;
        }
        let Some(name) = wanted else {
            self.leaving.extend(self.playing.take());
            return;
        };
        if !audio.has_sound(&name) {
            if self.unknown.as_ref() != Some(&name) {
                eprintln!("no music: there is no sound named {name:?}");
                self.unknown = Some(name);
            }
            self.leaving.extend(self.playing.take());
            return;
        }
        // A track that still fades out comes back from where it is.
        let next = match self.leaving.iter().position(|track| track.name == name) {
            Some(at) => self.leaving.remove(at),
            None => {
                // Out of silence the music starts at once.
                let shown = if self.playing.is_none() && self.leaving.is_empty() { 1.0 } else { 0.0 };
                // No output, or too many sounds: the old track goes on, and the next picture tries again.
                let Some((handle, full)) = audio.play_music(&name, shown) else { return };
                Track { name, handle, full, shown }
            }
        };
        self.leaving.extend(self.playing.replace(next));
    }

    /// The start menu opens. Its track takes over in the next picture; without one the music ends with the game.
    pub(crate) fn game_left(&mut self, audio: &mut Audio) {
        if self.menu.is_some() {
            return;
        }
        for track in self.leaving.drain(..).chain(self.playing.take()) {
            audio.stop(track.handle);
        }
    }
}

#[cfg(test)]
mod tests {
    use std::cell::RefCell;
    use std::rc::Rc;

    use orr_audio::{Clip, OfflineAudio};

    use super::*;

    #[test]
    fn a_game_that_was_left_takes_its_music_along() {
        let mixer = Rc::new(RefCell::new(OfflineAudio::new_offline(Default::default(), 48_000).unwrap()));
        let (mut audio, mut music) = (Audio::default(), Music::default());
        audio.set_out(Box::new(mixer));
        for name in ["old", "new"] {
            audio.add(name, Clip::from_stereo(48_000, vec![[0.1; 2]; 2400]).unwrap());
            music.turn_to(Some(name.to_string()), &mut audio);
        }
        let handles = [music.leaving[0].handle, music.playing.as_ref().unwrap().handle];
        assert!(handles.iter().all(|handle| audio.is_playing(*handle)));
        music.game_left(&mut audio);
        assert!(music.playing.is_none() && music.leaving.is_empty());
        assert!(handles.iter().all(|handle| !audio.is_playing(*handle)));
    }
}
