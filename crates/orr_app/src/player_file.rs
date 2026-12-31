//! A small text file of what a player chose in one game, kept between runs: the volumes, the keys and the mouse.
//!
//! None of it is worth stopping a game for: the callers say a failure once on stderr and play on.

use std::io::Read;
use std::path::{Path, PathBuf};

use crate::save::{make_real_dir, valid_game, write_atomic, SaveError, SaveStore};

const MAX_BYTES: u64 = 4096;

/// Where a file of a run is kept.
#[derive(Clone, Debug)]
pub(crate) enum Place {
    /// In the per-user data folder of the game with this id.
    Game(String),
    File(PathBuf),
}

#[derive(Clone, Debug)]
pub(crate) struct PlayerFile {
    path: PathBuf,
    /// How many folders above the file belong to the game and must be real folders.
    own_folders: usize,
}

impl PlayerFile {
    /// The file `name` in `place`. Fails for a bad game id only; `None` (said on stderr with `what`) when
    /// this computer has no per-user data folder.
    pub(crate) fn locate(place: Place, name: &str, what: &str) -> Result<Option<Self>, SaveError> {
        let game = match place {
            Place::File(path) => return Ok(Some(Self { path, own_folders: 1 })),
            Place::Game(game) => game,
        };
        if !valid_game(&game) {
            return Err(SaveError::Unavailable(format!("bad game id {game:?}")));
        }
        match SaveStore::default_dir(&game) {
            // `<data>/orrery/games/<game>/saves`: the file is beside `saves`, three folders are ours.
            Ok(saves) => Ok(Some(Self { path: saves.with_file_name(name), own_folders: 3 })),
            Err(error) => {
                eprintln!("the {what} are not remembered: {error}");
                Ok(None)
            }
        }
    }

    pub(crate) fn path(&self) -> &Path {
        &self.path
    }

    /// Another file in the same folder.
    pub(crate) fn beside(&self, name: &str) -> Self {
        Self { path: self.path.with_file_name(name), own_folders: self.own_folders }
    }

    /// `None` when there is no file yet.
    pub(crate) fn read(&self) -> Result<Option<String>, String> {
        let file = match orr_fsid::open_file(&self.path) {
            Ok(file) => file,
            Err(e) if e.kind() == std::io::ErrorKind::NotFound => return Ok(None),
            Err(e) => return Err(e.to_string()),
        };
        let mut bytes = Vec::new();
        file.take(MAX_BYTES + 1).read_to_end(&mut bytes).map_err(|e| e.to_string())?;
        if bytes.len() as u64 > MAX_BYTES {
            return Err(format!("the file is larger than {MAX_BYTES} bytes"));
        }
        String::from_utf8(bytes).map(Some).map_err(|_| "the file is not utf-8".to_string())
    }

    /// Replaces the file as a whole.
    pub(crate) fn write(&self, content: impl AsRef<[u8]>) -> Result<(), SaveError> {
        // The parent of a bare file name is "", which is the working folder.
        let dir = self.path.parent().filter(|dir| !dir.as_os_str().is_empty()).unwrap_or(Path::new("."));
        make_real_dir(dir, self.own_folders)?;
        write_atomic(&dir.join(self.path.file_name().unwrap_or_default()), content.as_ref())
    }
}
