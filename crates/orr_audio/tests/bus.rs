//! Volume groups (`Clip::bus`, `EventAudio::set_bus_volume`).
#![allow(clippy::float_arithmetic)]

use orr_audio::{AudioConfig, Bus, Clip, Listener, OfflineAudio, ReverbParams};

const RATE: u32 = 48_000;

/// A constant 0.5 level: its peak is its level, so a gain shows directly.
fn flat() -> Clip {
    Clip::from_stereo(RATE, vec![[0.5, 0.5]; 2400]).unwrap().looped()
}

fn mixer() -> OfflineAudio {
    OfflineAudio::new_offline(AudioConfig::default(), RATE).unwrap()
}

/// The level at the end of 0.1 seconds, after every 20 ms change is over.
fn level(audio: &mut OfflineAudio) -> f32 {
    let mut samples = vec![0.0; 9600];
    for block in samples.chunks_mut(256) {
        audio.render(block).unwrap();
    }
    samples[8600..].iter().fold(0.0f32, |peak, v| peak.max(v.abs()))
}

#[track_caller]
fn assert_level(audio: &mut OfflineAudio, expected: f32) {
    let heard = level(audio);
    assert!((heard - expected).abs() < 0.005, "heard {heard}, expected {expected}");
}

#[test]
fn a_bus_volume_changes_its_playing_and_later_sounds_and_no_other_bus() {
    let mut audio = mixer();
    audio.set_bus_volume(Bus::Speech, 0.0);
    let music = audio.play(&flat().bus(Bus::Music)).unwrap();
    assert_level(&mut audio, 0.5);
    audio.set_bus_volume(Bus::Music, 0.5);
    assert_level(&mut audio, 0.25);
    audio.play(&flat().volume(0.2)).unwrap(); // Effects, the default bus
    assert_level(&mut audio, 0.35);
    audio.play(&flat().bus(Bus::Speech)).unwrap(); // starts silent
    assert_level(&mut audio, 0.35);
    audio.set_bus_volume(Bus::Music, 0.0);
    assert_level(&mut audio, 0.1);
    assert!(audio.is_playing(music), "a silent loop goes on");
    audio.set_bus_volume(Bus::Music, 1.0);
    assert_level(&mut audio, 0.6);
}

#[test]
fn a_bus_volume_multiplies_with_every_other_volume() {
    let mut audio = mixer();
    audio.set_bus_volume(Bus::Music, 0.5);
    let id = audio.play(&flat().bus(Bus::Music)).unwrap();
    audio.set_volume(id, 0.5);
    assert_level(&mut audio, 0.125);
    audio.set_bus_volume(Bus::Music, 1.0);
    assert_level(&mut audio, 0.25);
    audio.set_gain(0.5).unwrap();
    assert_level(&mut audio, 0.125);
}

#[test]
fn a_gain_in_thousandths_survives_a_bus_change_and_a_place() {
    let quiet = flat().with_gain_milli(500).unwrap();
    let mut audio = mixer();
    audio.play(&quiet).unwrap();
    assert_level(&mut audio, 0.25);
    audio.set_bus_volume(Bus::Effects, 0.5);
    assert_level(&mut audio, 0.125);
    audio.set_bus_volume(Bus::Effects, 1.0);
    assert_level(&mut audio, 0.25);

    let mut audio = mixer();
    audio.play(&quiet.at([0.0; 3], 5.0, 50.0)).unwrap();
    assert_level(&mut audio, 0.25);
}

#[test]
fn a_placed_sound_keeps_its_bus_volume_when_the_listener_moves() {
    let mut audio = mixer();
    audio.play(&flat().bus(Bus::Music).at([0.0; 3], 5.0, 50.0)).unwrap();
    audio.set_bus_volume(Bus::Music, 0.5);
    assert_level(&mut audio, 0.25);
    audio.set_listener(Listener { position: [0.0, 0.0, 0.5], ..Listener::default() });
    assert_level(&mut audio, 0.25);
}

#[test]
fn a_silent_bus_sends_nothing_into_the_reverb() {
    let mut audio = mixer();
    audio.set_ambient_reverb(ReverbParams::HALL).unwrap();
    audio.set_bus_volume(Bus::Music, 0.0);
    audio.play(&flat().bus(Bus::Music).reverb(1.0)).unwrap();
    assert!(level(&mut audio) < 1e-6);
    audio.set_bus_volume(Bus::Music, 1.0);
    assert!(level(&mut audio) > 0.4);
}

#[test]
fn a_bus_volume_out_of_range_is_bounded_and_a_reset_keeps_it() {
    let mut audio = mixer();
    audio.set_bus_volume(Bus::Effects, 9.0);
    audio.play(&flat()).unwrap();
    assert_level(&mut audio, 0.5);
    audio.set_bus_volume(Bus::Effects, f32::NAN);
    assert_level(&mut audio, 0.0);
    audio.set_bus_volume(Bus::Effects, 0.5);
    audio.reset();
    audio.play(&flat()).unwrap();
    assert_level(&mut audio, 0.25);
}
