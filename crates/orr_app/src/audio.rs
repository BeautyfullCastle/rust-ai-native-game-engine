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
    /// The master volume (0..=1) and the volume and mute of each bus: applied to an output when it
    /// opens and when they change.
    levels: Levels,
    /// The bus of a registered name ([`crate::App::sound_bus`]), over the bus of its clip.
    named_bus: BTreeMap<String, Bus>,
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
        Self { port: Port::Silent, clips: BTreeMap::new(), listener: Listener::default(), levels: Levels { master: 1.0, buses: [BusLevel { volume: 1.0, muted: false }; Bus::ALL.len()] }, named_bus: BTreeMap::new() }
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

    /// The clip registered under `name`, in the bus that was named for it.
    fn named(&self, name: &str) -> Option<Clip> {
        let clip = self.clips.get(name)?.clone();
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

    /// Plays `clip` again and again until [`Audio::stop`] (music, an engine hum).
    pub fn play_looped(&mut self, clip: &Clip) -> Option<SoundHandle> {
        self.play(&clip.clone().looped())
    }

    /// Plays the clip registered under `name` at the linear `volume` (0..=1, 1 as recorded), in a
    /// loop when `looped`. `None` when there is no such clip or nothing was played.
    pub fn play_named_with(&mut self, name: &str, volume: f32, looped: bool) -> Option<SoundHandle> {
        let mut clip = self.named(name)?.volume(volume);
        if looped {
            clip = clip.looped();
        }
        self.play(&clip)
    }

    /// Sets the linear volume (0..=1) of a playing sound, over 20 ms. Does nothing when it ended.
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

    /// Fades the sound out. Use it when a rollback canceled the event that started it.
    pub fn stop(&mut self, handle: SoundHandle) {
        if let Some(out) = self.out() {
            out.stop(handle);
        }
    }

    pub fn is_playing(&mut self, handle: SoundHandle) -> bool {
        self.out().is_some_and(|out| out.is_playing(handle))
    }

    /// Moves the ear that placed clips are heard from.
    pub fn set_listener(&mut self, listener: Listener) {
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
