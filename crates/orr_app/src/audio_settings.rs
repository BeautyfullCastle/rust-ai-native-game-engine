//! The volumes that a player chose, kept in a file between runs (see [`crate::App::remember_audio`]).
//!
//! One small text file per game, next to the `saves` folder: `audio.txt`.
//!
//! ```text
//! orrery-audio 1
//! master 0.8
//! effects 1
//! music 0.4 muted
//! speech 1
//! ```
//!
//! The volumes are not worth stopping a game for: a file that cannot be read or used is said once on
//! stderr and the run keeps the volumes of the game. The next change replaces the file as a whole.

use std::fmt::Write;
use std::io::Read;
use std::path::{Path, PathBuf};

use orr_audio::Bus;

use crate::audio::{Audio, BusLevel};
use crate::save::{make_real_dir, valid_game, write_atomic, SaveError, SaveStore};

const HEADER: &str = "orrery-audio 1";
const FILE: &str = "audio.txt";
const MAX_BYTES: u64 = 4096;
/// How many frames the volumes must rest before they are written, so that dragging a slider is one write.
pub(crate) const REST_FRAMES: u32 = 30;

/// The volumes of a run: what [`Audio`] applies and what the file holds.
#[derive(Clone, Copy, Debug, PartialEq)]
pub(crate) struct Levels {
    pub(crate) master: f32,
    /// In the order of `Bus::ALL`.
    pub(crate) buses: [BusLevel; Bus::ALL.len()],
}

fn name(bus: Bus) -> &'static str {
    match bus {
        Bus::Effects => "effects",
        Bus::Music => "music",
        Bus::Speech => "speech",
    }
}

fn encode(levels: &Levels) -> String {
    let mut out = format!("{HEADER}\nmaster {}\n", levels.master);
    for bus in Bus::ALL {
        let level = levels.buses[bus as usize];
        let _ = writeln!(out, "{} {}{}", name(bus), level.volume, if level.muted { " muted" } else { "" });
    }
    out
}

/// Every line must be there, once and in order: a file is used as a whole or not at all.
fn decode(text: &str) -> Result<Levels, String> {
    if !text.ends_with('\n') {
        return Err("the file is cut off".to_string());
    }
    let mut lines = text.lines();
    let header = lines.next().unwrap_or_default();
    if header != HEADER {
        return Err(format!("the first line is {header:?}, this build reads only {HEADER:?}"));
    }
    let mut level = |name: &str, may_mute: bool| {
        let line = lines.next().ok_or_else(|| format!("there is no line for {name:?}"))?;
        let bad = || format!("bad line {line:?}, expected {name:?} and a volume from 0 to 1");
        let mut words = line.split(' ');
        if words.next() != Some(name) {
            return Err(bad());
        }
        let volume = words.next().and_then(|word| word.parse::<f32>().ok()).filter(|v| (0.0..=1.0).contains(v)).ok_or_else(bad)?;
        let muted = match words.next() {
            None => false,
            Some("muted") if may_mute => true,
            Some(_) => return Err(bad()),
        };
        if words.next().is_some() {
            return Err(bad());
        }
        Ok(BusLevel { volume, muted })
    };
    let master = level("master", false)?.volume;
    let mut buses = [BusLevel { volume: 1.0, muted: false }; Bus::ALL.len()];
    for bus in Bus::ALL {
        buses[bus as usize] = level(name(bus), true)?;
    }
    match lines.next() {
        Some(line) => Err(format!("unexpected line {line:?}")),
        None => Ok(Levels { master, buses }),
    }
}

/// Where the volumes of a run are kept.
#[derive(Clone, Debug)]
pub(crate) enum AudioPlace {
    /// In the per-user data folder of the game with this id.
    Game(String),
    File(PathBuf),
}

/// The settings file of a run and what it holds.
pub(crate) struct AudioFile {
    path: PathBuf,
    /// How many folders above the file belong to the game and must be real folders.
    own_folders: usize,
    /// The levels that need no write: read from the file, written to it, or refused by the disk.
    settled: Levels,
    /// The levels of the last frame, and for how many frames they did not change.
    seen: Levels,
    rest: u32,
}

impl AudioFile {
    /// Finds the file and gives `audio` the volumes in it. Fails for a bad game id only.
    pub(crate) fn open(place: AudioPlace, audio: &mut Audio) -> Result<Option<Self>, SaveError> {
        let (path, own_folders) = match place {
            AudioPlace::File(path) => (path, 1),
            AudioPlace::Game(game) => {
                if !valid_game(&game) {
                    return Err(SaveError::Unavailable(format!("bad game id {game:?}")));
                }
                match SaveStore::default_dir(&game) {
                    // `<data>/orrery/games/<game>/saves`: the file is beside `saves`, three folders are ours.
                    Ok(saves) => (saves.with_file_name(FILE), 3),
                    Err(error) => {
                        eprintln!("the volumes are not remembered: {error}");
                        return Ok(None);
                    }
                }
            }
        };
        match read(&path) {
            Ok(Some(levels)) => audio.set_levels(levels),
            Ok(None) => {}
            Err(why) => eprintln!("the remembered volumes in {} are not used: {why}", path.display()),
        }
        let levels = audio.levels();
        Ok(Some(Self { path, own_folders, settled: levels, seen: levels, rest: 0 }))
    }

    /// One frame passes. Writes the volumes when they changed and then rested for [`REST_FRAMES`] frames.
    pub(crate) fn tick(&mut self, levels: Levels) {
        if levels != self.seen {
            self.seen = levels;
            self.rest = 0;
        } else if levels != self.settled {
            self.rest += 1;
            if self.rest >= REST_FRAMES {
                self.flush(levels);
            }
        }
    }

    /// Writes the volumes now when they are not the ones in the file. A failure is said on stderr and tried
    /// again only after another change.
    pub(crate) fn flush(&mut self, levels: Levels) {
        if levels == self.settled {
            return;
        }
        self.settled = levels;
        self.seen = levels;
        self.rest = 0;
        if let Err(error) = write(&self.path, self.own_folders, &levels) {
            eprintln!("the volumes were not remembered in {}: {error}", self.path.display());
        }
    }
}

/// `None` when there is no file yet.
fn read(path: &Path) -> Result<Option<Levels>, String> {
    let file = match orr_fsid::open_file(path) {
        Ok(file) => file,
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
        Err(e) => return Err(e.to_string()),
    };
    let mut bytes = Vec::new();
    file.take(MAX_BYTES + 1).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
    if bytes.len() as u64 > MAX_BYTES {
        return Err(format!("the file is larger than {MAX_BYTES} bytes"));
    }
    let text = std::str::from_utf8(&bytes).map_err(|_| "the file is not utf-8".to_string())?;
    decode(text).map(Some)
}

fn write(path: &Path, own_folders: usize, levels: &Levels) -> Result<(), SaveError> {
    // The parent of a bare file name is "", which is the working folder.
    let dir = path.parent().filter(|dir| !dir.as_os_str().is_empty()).unwrap_or(Path::new("."));
    make_real_dir(dir, own_folders)?;
    write_atomic(&dir.join(path.file_name().unwrap_or_default()), encode(levels).as_bytes())
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::fs;

    fn temp_file(name: &str) -> PathBuf {
        let dir = std::env::temp_dir().join(format!("orr_app_audio_{name}_{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        dir.join(FILE)
    }

    fn open(path: &Path, audio: &mut Audio) -> AudioFile {
        AudioFile::open(AudioPlace::File(path.to_path_buf()), audio).unwrap().unwrap()
    }

    fn sample() -> Levels {
        let mut audio = Audio::default();
        audio.set_master_volume(0.8);
        audio.set_bus_volume(Bus::Music, 0.1 + 0.2);
        audio.set_bus_muted(Bus::Music, true);
        audio.levels()
    }

    #[test]
    fn the_text_round_trips_exactly_and_a_wrong_file_is_refused_as_a_whole() {
        let text = encode(&sample());
        assert_eq!(decode(&text), Ok(sample()));
        assert_eq!(decode(&text.replace('\n', "\r\n")), Ok(sample()), "an editor on Windows may change the line ends");
        for len in 0..text.len() {
            assert!(decode(&text[..len]).is_err(), "a file cut at {len} was accepted");
        }
        let good = "orrery-audio 1\nmaster 1\neffects 1\nmusic 0.5\nspeech 1\n";
        assert!(decode(good).is_ok());
        for (from, to) in [("audio 1", "audio 2"), ("0.5", "1.5"), ("0.5", "-0.1"), ("0.5", "NaN"), ("0.5", "loud"), ("0.5", "0.5 quiet"), ("0.5", "0.5 muted x"), ("music", "voice"), ("master 1", "master 1 muted"), ("speech 1\n", "speech 1\nspeech 1\n")] {
            assert!(decode(&good.replacen(from, to, 1)).is_err(), "{from:?} -> {to:?} was accepted");
        }
    }

    #[test]
    fn a_change_is_written_once_after_it_rests_and_nothing_is_written_without_one() {
        let path = temp_file("rest");
        let mut audio = Audio::default();
        let mut file = open(&path, &mut audio);
        for _ in 0..REST_FRAMES * 3 {
            file.tick(audio.levels());
        }
        file.flush(audio.levels());
        assert!(!path.exists(), "a run that changes nothing writes nothing");

        // A slider that moves every frame.
        for step in 0..REST_FRAMES * 2 {
            audio.set_bus_volume(Bus::Music, 1.0 - step as f32 / 100.0);
            file.tick(audio.levels());
        }
        assert!(!path.exists(), "the slider still moves");
        for _ in 0..REST_FRAMES {
            file.tick(audio.levels());
        }
        assert_eq!(read(&path), Ok(Some(audio.levels())));
        fs::remove_file(&path).unwrap();
        for _ in 0..REST_FRAMES * 3 {
            file.tick(audio.levels());
        }
        assert!(!path.exists(), "one change is one write");
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn a_damaged_file_keeps_the_volumes_of_the_game_until_the_next_change_replaces_it() {
        let path = temp_file("damaged");
        fs::create_dir_all(path.parent().unwrap()).unwrap();
        for damaged in [&b"orrery-audio 9\nnew things\n"[..], b"\xff\xfe\n", &[b'a'; 5000]] {
            fs::write(&path, damaged).unwrap();
            let mut audio = Audio::default();
            audio.set_bus_volume(Bus::Music, 0.5);
            let before = audio.levels();
            let mut file = open(&path, &mut audio);
            assert_eq!(audio.levels(), before);
            file.flush(audio.levels());
            assert_eq!(fs::read(&path).unwrap(), damaged, "the file is left alone without a change");
            audio.set_bus_muted(Bus::Music, true);
            file.flush(audio.levels());
            assert_eq!(read(&path), Ok(Some(audio.levels())));
        }
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }

    #[test]
    fn a_disk_that_refuses_does_not_stop_the_run_and_a_bad_game_id_is_an_error() {
        // A folder is in the place of the file.
        let path = temp_file("refused");
        fs::create_dir_all(&path).unwrap();
        let mut audio = Audio::default();
        let mut file = open(&path, &mut audio);
        audio.set_master_volume(0.5);
        file.flush(audio.levels());
        assert!(path.is_dir());
        assert_eq!(fs::read_dir(path.parent().unwrap()).unwrap().count(), 1, "no temporary file is left");
        assert!(AudioFile::open(AudioPlace::Game("../demo".to_string()), &mut audio).is_err());
        let _ = fs::remove_dir_all(path.parent().unwrap());
    }
}
