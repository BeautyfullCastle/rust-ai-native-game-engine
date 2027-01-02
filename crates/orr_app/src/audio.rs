//! Sound for the views: `ViewContext::audio()`.
//!
//! The app owns the audio output. A run opens the system device when the first sound plays.
//! When there is no device (or the crate was built without `audio-native`), the run goes on
//! without sound and says so once on stderr. A `--screenshot` run never opens a device.
//! Nothing here reaches the simulation: sound is presentation only.

use std::cell::RefCell;
use std::collections::BTreeMap;
use std::rc::Rc;

use orr_audio::{Bus, Clip, Listener, OfflineAudio, SoundId};
#[cfg(feature = "audio-native")]
use orr_audio::AudioConfig;

use crate::audio_settings::Levels;
use crate::sound_at::{Ears, SoundAt};

/// The sound of one `play`, to stop it later (see [`Audio::stop`]).
pub type SoundHandle = SoundId;

/// An audio output that can start and stop one-shot sounds. [`OfflineAudio`] and the system
/// device implement it. [`crate::Views::set_sound_out`] takes any of them.
pub trait SoundOut {
    /// Starts `clip`. `None` when it did not start (paused or too many sounds).
    fn play(&mut self, clip: &Clip) -> Option<SoundHandle>;
    /// Fades the sound out. Does nothing when it already ended.
    fn stop(&mut self, handle: SoundHandle);
    fn is_playing(&self, handle: SoundHandle) -> bool;
    /// Sets the linear volume (0..=1) of a playing sound. Does nothing by default.
    fn set_volume(&mut self, handle: SoundHandle, volume: f32) {
        let _ = (handle, volume);
    }
    /// Sets the linear volume (0..=1) of everything this output plays. Does nothing by default.
    fn set_master_volume(&mut self, volume: f32) {
        let _ = volume;
    }
    /// Sets the linear volume (0..=1) of the sounds in `bus`. Does nothing by default.
    fn set_bus_volume(&mut self, bus: Bus, volume: f32) {
        let _ = (bus, volume);
    }
    /// Holds the sounds of `bus` that play now, or lets them go on. A sound that starts in between is heard.
    /// Does nothing by default.
    fn set_bus_paused(&mut self, bus: Bus, paused: bool) {
        let _ = (bus, paused);
    }
    /// Where placed clips ([`Clip::at`]) are heard from.
    fn set_listener(&mut self, listener: Listener);
    /// A device error since the last call, as text. After it the app drops this output.
    fn take_error(&mut self) -> Option<String> {
        None
    }
}

impl SoundOut for OfflineAudio {
    fn play(&mut self, clip: &Clip) -> Option<SoundHandle> {
        OfflineAudio::play(self, clip)
    }
    fn stop(&mut self, handle: SoundHandle) {
        OfflineAudio::stop(self, handle);
    }
    fn is_playing(&self, handle: SoundHandle) -> bool {
        OfflineAudio::is_playing(self, handle)
    }
    fn set_volume(&mut self, handle: SoundHandle, volume: f32) {
        OfflineAudio::set_volume(self, handle, volume);
    }
    fn set_master_volume(&mut self, volume: f32) {
        let _ = OfflineAudio::set_gain(self, volume.clamp(0.0, 1.0));
    }
    fn set_bus_volume(&mut self, bus: Bus, volume: f32) {
        OfflineAudio::set_bus_volume(self, bus, volume);
    }
    fn set_bus_paused(&mut self, bus: Bus, paused: bool) {
        OfflineAudio::set_bus_paused(self, bus, paused);
    }
    fn set_listener(&mut self, listener: Listener) {
        OfflineAudio::set_listener(self, listener);
    }
}

#[cfg(feature = "audio-native")]
impl SoundOut for orr_audio::NativeAudio {
    fn play(&mut self, clip: &Clip) -> Option<SoundHandle> {
        orr_audio::NativeAudio::play(self, clip)
    }
    fn stop(&mut self, handle: SoundHandle) {
        orr_audio::NativeAudio::stop(self, handle);
    }
    fn is_playing(&self, handle: SoundHandle) -> bool {
        orr_audio::NativeAudio::is_playing(self, handle)
    }
    fn set_volume(&mut self, handle: SoundHandle, volume: f32) {
        orr_audio::NativeAudio::set_volume(self, handle, volume);
    }
    fn set_master_volume(&mut self, volume: f32) {
        let _ = orr_audio::NativeAudio::set_gain(self, volume.clamp(0.0, 1.0));
    }
    fn set_bus_volume(&mut self, bus: Bus, volume: f32) {
        orr_audio::NativeAudio::set_bus_volume(self, bus, volume);
    }
    fn set_bus_paused(&mut self, bus: Bus, paused: bool) {
        orr_audio::NativeAudio::set_bus_paused(self, bus, paused);
    }
    fn set_listener(&mut self, listener: Listener) {
        orr_audio::NativeAudio::set_listener(self, listener);
    }
    fn take_error(&mut self) -> Option<String> {
        self.device_error().map(|e| e.to_string())
    }
}

/// An output that the game keeps a handle to, for example to read what an offline output rendered.
impl<S: SoundOut> SoundOut for Rc<RefCell<S>> {
    fn play(&mut self, clip: &Clip) -> Option<SoundHandle> {
        self.borrow_mut().play(clip)
    }
    fn stop(&mut self, handle: SoundHandle) {
        self.borrow_mut().stop(handle);
    }
    fn is_playing(&self, handle: SoundHandle) -> bool {
        self.borrow().is_playing(handle)
    }
    fn set_volume(&mut self, handle: SoundHandle, volume: f32) {
        self.borrow_mut().set_volume(handle, volume);
    }
    fn set_master_volume(&mut self, volume: f32) {
        self.borrow_mut().set_master_volume(volume);
    }
    fn set_bus_volume(&mut self, bus: Bus, volume: f32) {
        self.borrow_mut().set_bus_volume(bus, volume);
    }
    fn set_bus_paused(&mut self, bus: Bus, paused: bool) {
        self.borrow_mut().set_bus_paused(bus, paused);
    }
    fn set_listener(&mut self, listener: Listener) {
        self.borrow_mut().set_listener(listener);
    }
    fn take_error(&mut self) -> Option<String> {
        self.borrow_mut().take_error()
    }
}

enum Port {
    /// No output: every `play` does nothing.
    Silent,
    /// The system device, opened by the first `play`.
    Device,
    Out(Box<dyn SoundOut>),
}

/// What a view can do with sound. Valid for one call, like the rest of the `ViewContext`.
///
/// Play on `EventState::Predicted`, keep the handle, and stop it on `EventState::Canceled`:
/// a rollback took the event back, so its sound must not go on.
pub struct Audio {
    port: Port,
    clips: BTreeMap<String, Clip>,
    /// The listener position that 2D and 3D runs hear placed clips from.
    listener: Listener,
    /// Where the camera of the last picture hears from.
    ears: Ears,
    /// Whether the listener goes with the camera: from the first [`Audio::play_placed`] until [`Audio::set_listener`].
    follow: Follow,
    /// The master volume (0..=1) and the volume and mute of each bus: applied to an output when it
    /// opens and when they change.
    levels: Levels,
    /// The bus of a registered name ([`crate::App::sound_bus`]), over the bus of its clip.
    named_bus: BTreeMap<String, Bus>,
    /// The volume of a registered name ([`crate::App::sound_volume`]), which its clip and every play multiply with.
    named_volume: BTreeMap<String, f32>,
    /// Whether the clock of the game stands still (see [`Audio::game_paused`]).
    game_paused: bool,
}

/// See `Audio::follow`.
#[derive(Clone, Copy, PartialEq, Eq)]
enum Follow {
    NotYet,
    Camera,
    /// A view places the listener itself.
    Never,
}

#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct BusLevel {
    pub(crate) volume: f32,
    pub(crate) muted: bool,
}

impl BusLevel {
    fn heard(self) -> f32 {
        if self.muted { 0.0 } else { self.volume }
    }
}

impl Default for Audio {
    fn default() -> Self {
        Self { port: Port::Silent, clips: BTreeMap::new(), listener: Listener::default(), ears: Ears::default(), follow: Follow::NotYet, levels: Levels { master: 1.0, buses: [BusLevel { volume: 1.0, muted: false }; Bus::ALL.len()] }, named_bus: BTreeMap::new(), named_volume: BTreeMap::new(), game_paused: false }
    }
}

impl Audio {
    /// Makes the run open the system device when the first sound plays.
    pub(crate) fn use_device(&mut self) {
        self.port = Port::Device;
    }

    /// No output at all (a screenshot run).
    pub(crate) fn mute(&mut self) {
        self.port = Port::Silent;
    }

    pub(crate) fn set_out(&mut self, mut out: Box<dyn SoundOut>) {
        out.set_listener(self.listener);
        self.apply_levels(out.as_mut());
        self.port = Port::Out(out);
    }

    /// Gives an output that was just opened the volumes that were set before.
    fn apply_levels(&self, out: &mut dyn SoundOut) {
        if self.levels.master < 1.0 {
            out.set_master_volume(self.levels.master);
        }
        for bus in Bus::ALL {
            let heard = self.levels.buses[bus as usize].heard();
            if heard < 1.0 {
                out.set_bus_volume(bus, heard);
            }
        }
    }

    pub(crate) fn levels(&self) -> Levels {
        self.levels
    }

    /// Sets every volume and mute at once, like the calls for each of them.
    pub(crate) fn set_levels(&mut self, levels: Levels) {
        self.set_master_volume(levels.master);
        for bus in Bus::ALL {
            let level = levels.buses[bus as usize];
            self.set_bus_volume(bus, level.volume);
            self.set_bus_muted(bus, level.muted);
        }
    }

    pub(crate) fn set_named_bus(&mut self, name: &str, bus: Bus) {
        self.named_bus.insert(name.to_string(), bus);
    }

    pub(crate) fn set_named_volume(&mut self, name: &str, volume: f32) {
        self.named_volume.insert(name.to_string(), if volume.is_finite() { volume.clamp(0.0, 1.0) } else { 0.0 });
    }

    fn volume_of(&self, name: &str) -> f32 {
        self.named_volume.get(name).copied().unwrap_or(1.0)
    }

    /// The clip registered under `name`, in the bus and at the volume that were named for it.
    fn named(&self, name: &str) -> Option<Clip> {
        let mut clip = self.clips.get(name)?.clone();
        if let Some(volume) = self.named_volume.get(name) {
            let own = clip.amplitude();
            clip = clip.volume(own * volume);
        }
        Some(match self.named_bus.get(name) {
            Some(bus) => clip.bus(*bus),
            None => clip,
        })
    }

    pub(crate) fn add(&mut self, name: &str, clip: Clip) {
        self.clips.insert(name.to_string(), clip);
    }

    /// The output, opened now when it is the device that was not opened yet. `None` is silence.
    fn out(&mut self) -> Option<&mut dyn SoundOut> {
        if matches!(self.port, Port::Device) {
            self.port = match open_device() {
                Ok(mut out) => {
                    out.set_listener(self.listener);
                    self.apply_levels(out.as_mut());
                    Port::Out(out)
                }
                Err(reason) => {
                    eprintln!("no sound: {reason}");
                    Port::Silent
                }
            };
        }
        match &mut self.port {
            Port::Out(out) => Some(out.as_mut()),
            _ => None,
        }
    }

    /// Looks at the device once per frame: after an error the output is dropped, said once.
    pub(crate) fn poll(&mut self) {
        if let Port::Out(out) = &mut self.port {
            if let Some(error) = out.take_error() {
                eprintln!("no sound from now on: {error}");
                self.port = Port::Silent;
            }
        }
    }

    /// Plays `clip` once. The handle is for [`Audio::stop`]. `None` when nothing was played: there is no
    /// audio device, or too many sounds play already.
    pub fn play(&mut self, clip: &Clip) -> Option<SoundHandle> {
        self.out()?.play(clip)
    }

    /// Plays the clip registered with [`crate::App::sound`] under `name`. `None` when there is no
    /// such clip (nothing is said) or nothing was played.
    pub fn play_named(&mut self, name: &str) -> Option<SoundHandle> {
        let clip = self.named(name)?;
        self.play(&clip)
    }

    /// Plays `clip` from the world position `position`. It is loud within `near` units of the
    /// listener and silent from `far` units on, and it pans toward its side
    /// (listener: [`Audio::set_listener`], by default at the origin with its right side toward `+x`).
    pub fn play_at(&mut self, clip: &Clip, position: [f32; 3], near: f32, far: f32) -> Option<SoundHandle> {
        self.play(&clip.clone().at(position, near, far))
    }

    /// Plays a registered sound once from a place in the world (see [`SoundAt`]). From the first call on, the ears
    /// of the run go with the camera, for [`Audio::play_at`] too, unless a view calls [`Audio::set_listener`].
    /// `None` when there is no such clip or nothing was played.
    pub fn play_placed(&mut self, sound: &SoundAt) -> Option<SoundHandle> {
        if self.follow == Follow::NotYet {
            self.follow = Follow::Camera;
            self.place_listener(self.ears.listener);
        }
        let [near, far] = sound.reach.unwrap_or_else(|| self.ears.reach());
        if !sound.at.iter().chain([&near, &far]).all(|v| v.is_finite()) {
            return None;
        }
        let clip = self.named(&sound.name)?.at(sound.at, near, far);
        self.play(&clip)
    }

    /// Called with the camera of every picture.
    pub(crate) fn hear_from(&mut self, ears: Ears) {
        self.ears = ears;
        if self.follow == Follow::Camera && self.listener != ears.listener {
            self.place_listener(ears.listener);
        }
    }

    /// Plays `clip` again and again until [`Audio::stop`] (music, an engine hum).
    pub fn play_looped(&mut self, clip: &Clip) -> Option<SoundHandle> {
        self.play(&clip.clone().looped())
    }

    /// Plays the clip registered under `name` at the linear `volume` (0..=1, 1 as recorded, times that of
    /// [`crate::App::sound_volume`]), in a loop when `looped`. `None` when there is no such clip or nothing was played.
    pub fn play_named_with(&mut self, name: &str, volume: f32, looped: bool) -> Option<SoundHandle> {
        let mut clip = self.named(name)?.volume(volume * self.volume_of(name));
        if looped {
            clip = clip.looped();
        }
        self.play(&clip)
    }

    /// Starts the clip registered under `name` as music (see [`crate::App::music`]): in a loop at `part` of its own
    /// volume, and in [`Bus::Music`] when no bus was named for it. Gives its own volume too.
    pub(crate) fn play_music(&mut self, name: &str, part: f32) -> Option<(SoundHandle, f32)> {
        let bus = self.named_bus.get(name).copied().unwrap_or(Bus::Music);
        let clip = self.clips.get(name)?.clone();
        let full = clip.amplitude() * self.volume_of(name);
        let handle = self.play(&clip.bus(bus).volume(full * part).looped())?;
        Some((handle, full))
    }

    /// Sets the linear volume (0..=1) of a playing sound, over 20 ms. Does nothing when it ended. It takes the place of
    /// the volume that the sound started with, that of [`crate::App::sound_volume`] included.
    pub fn set_volume(&mut self, handle: SoundHandle, volume: f32) {
        if let Some(out) = self.out() {
            out.set_volume(handle, volume);
        }
    }

    /// Sets the linear volume (0..=1, default 1) of everything the run plays. It also applies to
    /// the output that opens later. A value outside 0..=1 is clamped.
    pub fn set_master_volume(&mut self, volume: f32) {
        self.levels.master = if volume.is_finite() { volume.clamp(0.0, 1.0) } else { 0.0 };
        if let Port::Out(out) = &mut self.port {
            out.set_master_volume(self.levels.master);
        }
    }

    /// The master volume that [`Audio::set_master_volume`] set.
    pub fn master_volume(&self) -> f32 {
        self.levels.master
    }

    /// Sets the linear volume (0..=1, default 1) of the sounds in `bus`: the playing ones over 20 ms and
    /// the ones that start later, also on an output that opens later. It multiplies with the volume of
    /// a sound and the master volume. A muted bus stays silent and keeps the value for the unmute.
    /// A value outside 0..=1 is clamped.
    pub fn set_bus_volume(&mut self, bus: Bus, volume: f32) {
        self.levels.buses[bus as usize].volume = if volume.is_finite() { volume.clamp(0.0, 1.0) } else { 0.0 };
        self.send_bus(bus);
    }

    /// The volume that [`Audio::set_bus_volume`] set, also while the bus is muted.
    pub fn bus_volume(&self, bus: Bus) -> f32 {
        self.levels.buses[bus as usize].volume
    }

    /// Silences `bus`, or brings it back at its volume. A muted loop goes on silently.
    pub fn set_bus_muted(&mut self, bus: Bus, muted: bool) {
        self.levels.buses[bus as usize].muted = muted;
        self.send_bus(bus);
    }

    pub fn is_bus_muted(&self, bus: Bus) -> bool {
        self.levels.buses[bus as usize].muted
    }

    fn send_bus(&mut self, bus: Bus) {
        if let Port::Out(out) = &mut self.port {
            out.set_bus_volume(bus, self.levels.buses[bus as usize].heard());
        }
    }

    /// Holds the sounds of `bus` that play now where they are, and lets them go on from there with `false`.
    /// A sound that starts in between is heard. [`crate::App::pause_when`] does it for [`Bus::Effects`] and
    /// [`Bus::Speech`]. For music that stops too, a view calls `set_bus_paused(Bus::Music, screens.is_paused())`
    /// every frame.
    pub fn set_bus_paused(&mut self, bus: Bus, paused: bool) {
        if let Port::Out(out) = &mut self.port {
            out.set_bus_paused(bus, paused);
        }
    }

    /// Called every frame with whether the clock of the game stands still: the sounds of the game world stand
    /// still with it, and the music goes on.
    pub(crate) fn game_paused(&mut self, paused: bool) {
        // Only on a change, so that a view can decide otherwise.
        if std::mem::replace(&mut self.game_paused, paused) != paused {
            self.set_bus_paused(Bus::Effects, paused);
            self.set_bus_paused(Bus::Speech, paused);
        }
    }

    /// Fades the sound out. Use it when a rollback canceled the event that started it.
    pub fn stop(&mut self, handle: SoundHandle) {
        if let Some(out) = self.out() {
            out.stop(handle);
        }
    }

    pub fn is_playing(&mut self, handle: SoundHandle) -> bool {
        self.out().is_some_and(|out| out.is_playing(handle))
    }

    /// Moves the ear that placed clips are heard from. From then on it does not go with the camera (see
    /// [`Audio::play_placed`]): the view moves it.
    pub fn set_listener(&mut self, listener: Listener) {
        self.follow = Follow::Never;
        self.place_listener(listener);
    }

    fn place_listener(&mut self, listener: Listener) {
        self.listener = listener;
        if let Port::Out(out) = &mut self.port {
            out.set_listener(listener);
        }
    }

    /// Whether a clip is registered under `name`.
    pub fn has_sound(&self, name: &str) -> bool {
        self.clips.contains_key(name)
    }
}

#[cfg(feature = "audio-native")]
fn open_device() -> Result<Box<dyn SoundOut>, String> {
    orr_audio::NativeAudio::new_native(AudioConfig::default()).map(|out| Box::new(out) as Box<dyn SoundOut>).map_err(|e| e.to_string())
}

#[cfg(not(feature = "audio-native"))]
fn open_device() -> Result<Box<dyn SoundOut>, String> {
    Err("built without the audio-native feature".to_string())
}

#[cfg(test)]
mod tests {
    use super::*;

    /// The level at the end of the next 0.1 seconds.
    fn level(mixer: &Rc<RefCell<OfflineAudio>>) -> f32 {
        let mut samples = vec![0.0; 9600];
        for block in samples.chunks_mut(256) {
            mixer.borrow_mut().render(block).unwrap();
        }
        samples[8600..].iter().fold(0.0f32, |peak, v| peak.max(v.abs()))
    }

    #[test]
    fn a_pause_of_the_game_holds_the_effects_and_the_speech_but_not_the_music() {
        let loop_at = |volume: f32, bus| Clip::from_stereo(48_000, vec![[volume; 2]; 2400]).unwrap().bus(bus).looped();
        let mixer = Rc::new(RefCell::new(OfflineAudio::new_offline(Default::default(), 48_000).unwrap()));
        let mut audio = Audio::default();
        audio.game_paused(true); // no output yet
        audio.game_paused(false);
        audio.set_out(Box::new(mixer.clone()));
        for (volume, bus) in [(0.4, Bus::Effects), (0.2, Bus::Speech), (0.1, Bus::Music)] {
            audio.play(&loop_at(volume, bus)).unwrap();
        }
        #[track_caller]
        fn hears(mixer: &Rc<RefCell<OfflineAudio>>, expected: f32) {
            let heard = level(mixer);
            assert!((heard - expected).abs() < 0.005, "heard {heard}, expected {expected}");
        }
        hears(&mixer, 0.7);
        for _ in 0..3 {
            audio.game_paused(true); // every frame
            hears(&mixer, 0.1);
        }
        // The sample sound of the sound screen, and a view that stops the music too.
        let sample = audio.play(&loop_at(0.3, Bus::Effects)).unwrap();
        audio.set_bus_paused(Bus::Music, true);
        audio.game_paused(true);
        hears(&mixer, 0.3);
        audio.stop(sample);
        audio.game_paused(false);
        hears(&mixer, 0.6);
        audio.set_bus_paused(Bus::Music, false);
        hears(&mixer, 0.7);
    }

    /// How loud the left and the right side are at the end of the next 0.1 seconds.
    fn sides(mixer: &Rc<RefCell<OfflineAudio>>) -> [f32; 2] {
        let mut samples = vec![0.0; 9600];
        for block in samples.chunks_mut(256) {
            mixer.borrow_mut().render(block).unwrap();
        }
        [0, 1].map(|side| samples[8600..].iter().skip(side).step_by(2).fold(0.0f32, |peak, v| peak.max(v.abs())))
    }

    fn audio_with_hum() -> (Audio, Rc<RefCell<OfflineAudio>>) {
        let mixer = Rc::new(RefCell::new(OfflineAudio::new_offline(Default::default(), 48_000).unwrap()));
        let mut audio = Audio::default();
        audio.set_out(Box::new(mixer.clone()));
        audio.add("hum", Clip::from_stereo(48_000, vec![[0.4; 2]; 48_000 * 5]).unwrap());
        (audio, mixer)
    }

    #[test]
    fn a_placed_sound_is_heard_from_its_side_and_goes_with_the_camera() {
        let camera = |x: f32| Ears::of_2d(&orr_render::Camera::new([x, 0.0], 5.0));
        let (mut audio, mixer) = audio_with_hum();
        audio.hear_from(camera(100.0));
        audio.play_placed(&SoundAt::flat([105.0, 0.0], "hum")).unwrap();
        let [left, right] = sides(&mixer);
        assert!(right > 2.0 * left && left > 0.0, "on the right: {left} {right}");
        audio.hear_from(camera(110.0));
        let [left, right] = sides(&mixer);
        assert!(left > 2.0 * right && right > 0.0, "the camera went past it: {left} {right}");
        audio.hear_from(camera(150.0));
        assert_eq!(sides(&mixer), [0.0; 2], "far away");

        assert!(audio.play_placed(&SoundAt::flat([f32::NAN, 0.0], "hum")).is_none());
        assert!(audio.play_placed(&SoundAt::flat([150.0, 0.0], "hum").reach(f32::NAN, 3.0)).is_none());
        assert!(audio.play_placed(&SoundAt::flat([150.0, 0.0], "nope")).is_none());
        // 5 units from the ears in the middle of the picture, where this one is silent.
        audio.play_placed(&SoundAt::flat([150.0, 0.0], "hum").reach(1.0, 4.0)).unwrap();
        assert_eq!(sides(&mixer), [0.0; 2]);
    }

    #[test]
    fn the_ears_stay_where_a_view_puts_them_and_where_they_were_in_a_game_without_placed_sounds() {
        let away = Ears::of_2d(&orr_render::Camera::new([500.0, 0.0], 5.0));
        let hum = |audio: &mut Audio| audio.play_at(&audio.clips["hum"].clone(), [1.0, 0.0, 0.0], 5.0, 50.0).unwrap();

        let (mut audio, mixer) = audio_with_hum();
        audio.hear_from(away);
        hum(&mut audio);
        assert!(sides(&mixer)[1] > 0.1, "`play_at` alone is heard from the origin, as ever");
        audio.play_placed(&SoundAt::flat([0.0, 0.0], "hum").reach(1.0, 2.0)).unwrap();
        assert_eq!(sides(&mixer), [0.0; 2], "now the ears are at the camera");

        let (mut audio, mixer) = audio_with_hum();
        audio.set_listener(Listener::default());
        audio.hear_from(away);
        audio.play_placed(&SoundAt::flat([1.0, 0.0], "hum").reach(5.0, 50.0)).unwrap();
        audio.hear_from(away);
        assert!(sides(&mixer)[1] > 0.1);
    }

    #[test]
    fn a_placed_sound_keeps_the_volume_and_the_bus_of_its_name() {
        let (mut audio, mixer) = audio_with_hum();
        audio.play_placed(&SoundAt::flat([0.0, 0.0], "hum")).unwrap();
        let [full, _] = sides(&mixer);
        let (mut audio, mixer) = audio_with_hum();
        audio.set_named_volume("hum", 0.5);
        audio.set_named_bus("hum", Bus::Speech);
        audio.play_placed(&SoundAt::flat([0.0, 0.0], "hum")).unwrap();
        let [half, _] = sides(&mixer);
        assert!((half - full / 2.0).abs() < 0.01 && full > 0.2, "{half} {full}");
        audio.set_bus_volume(Bus::Speech, 0.0);
        assert_eq!(sides(&mixer), [0.0; 2]);
    }
}
