//! `orr pack` as a child process, mostly on stand-in projects that build in seconds.
// Test harness: the clippy rules of sim code do not apply.
#![allow(clippy::disallowed_types)]

use std::fs;
use std::path::Path;
use std::process::{Command, Output};

const ORR: &str = env!("CARGO_BIN_EXE_orr");

fn orr(cwd: &Path, args: &[&str], envs: &[(&str, &str)]) -> Output {
    let mut command = Command::new(ORR);
    command.current_dir(cwd).args(args).env("CARGO_NET_OFFLINE", "true").env_remove("CARGO_TARGET_DIR");
    command.env_remove("RUSTFLAGS").env_remove("CARGO_ENCODED_RUSTFLAGS").envs(envs.iter().copied());
    command.output().expect("spawn orr")
}

fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

fn code(o: &Output) -> i32 {
    o.status.code().expect("exit code")
}

fn write(path: &Path, text: &str) {
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, text).unwrap();
}

/// A game project whose `orr_app` is an empty crate of the same name.
fn stand_in(dir: &Path, main: &str) {
    write(
        &dir.join("Cargo.toml"),
        "[package]\nname = \"tiny\"\nversion = \"0.1.0\"\nedition = \"2021\"\n[dependencies]\norr_app = { path = \"orr_app\" }\n[workspace]\n",
    );
    write(&dir.join("src/main.rs"), main);
    write(&dir.join("orr_app/Cargo.toml"), "[package]\nname = \"orr_app\"\nversion = \"0.1.0\"\nedition = \"2021\"\n");
    write(&dir.join("orr_app/src/lib.rs"), "");
}

fn names(dir: &Path) -> Vec<String> {
    let mut names: Vec<String> = fs::read_dir(dir).unwrap().map(|e| e.unwrap().file_name().to_string_lossy().into_owned()).collect();
    names.sort();
    names
}

fn program(name: &str) -> String {
    format!("{name}{}", std::env::consts::EXE_SUFFIX)
}

#[test]
fn packs_the_program_and_data_and_never_overwrites() {
    let tmp = tempfile::tempdir().unwrap();
    let game = tmp.path().join("게임 project");
    // The user's own flag must reach the build together with the one `pack` adds.
    stand_in(&game, "#[cfg(not(my_flag))]\ncompile_error!(\"RUSTFLAGS lost\");\nfn main() {}\n");
    write(&game.join("scenes/level.scene.yaml"), "one");
    write(&game.join("assets/sub/sound.wav"), "two");
    write(&game.join("notes.txt"), "private");
    let out = orr(tmp.path(), &["pack", "게임 project", "--out", "받은 폴더/내 게임", "--json"], &[("RUSTFLAGS", "--cfg my_flag")]);
    assert_eq!(code(&out), 0, "{}", err(&out));
    let json: serde_json::Value = serde_json::from_slice(&out.stdout).expect("stdout is only the JSON");
    assert_eq!(json["program"], program("tiny"));
    assert_eq!(json["files"].as_array().unwrap().len(), 3, "{json}");
    let packed = tmp.path().join("받은 폴더/내 게임");
    assert_eq!(names(&packed), ["assets".to_string(), "scenes".to_string(), program("tiny")]);
    assert_eq!(fs::read_to_string(packed.join("assets/sub/sound.wav")).unwrap(), "two");
    assert_eq!(names(&tmp.path().join("받은 폴더")), ["내 게임"], "no temporary folder is left");
    #[cfg(windows)]
    {
        let bytes = fs::read(packed.join("tiny.exe")).unwrap();
        assert!(!bytes.windows(16).any(|w| w.eq_ignore_ascii_case(b"vcruntime140.dll")), "the C runtime is not static");
    }

    fs::write(packed.join("scenes/level.scene.yaml"), "kept").unwrap();
    let out = orr(tmp.path(), &["pack", "게임 project", "--out", "받은 폴더/내 게임"], &[]);
    assert_eq!(code(&out), 1, "{}", err(&out));
    assert!(err(&out).contains("already exists"), "{}", err(&out));
    assert_eq!(fs::read_to_string(packed.join("scenes/level.scene.yaml")).unwrap(), "kept");
}

#[test]
fn a_failed_build_shows_cargo_errors_and_leaves_no_folder() {
    let tmp = tempfile::tempdir().unwrap();
    stand_in(tmp.path(), "fn main() { let n: u32 = \"text\"; }\n");
    // Neither a missing data folder nor another letter case may take the output.
    for inside in ["scenes/out", "Assets/deep/out"] {
        let out = orr(tmp.path(), &["pack", "--out", inside], &[]);
        assert!(err(&out).contains("cannot be inside"), "{}", err(&out));
    }
    assert!(!tmp.path().join("scenes").exists());
    let out = orr(tmp.path(), &["pack"], &[]);
    assert_eq!(code(&out), 1, "{}", err(&out));
    assert!(err(&out).contains("error[E0308]: mismatched types"), "{}", err(&out));
    assert!(err(&out).contains("Nothing was packed"), "{}", err(&out));
    assert!(out.stdout.is_empty());
    assert!(!tmp.path().join("dist").exists());
}

#[test]
fn says_in_one_line_what_is_wrong() {
    let tmp = tempfile::tempdir().unwrap();
    let out = orr(tmp.path(), &["pack"], &[]);
    assert_eq!(code(&out), 1);
    assert!(err(&out).contains("is not a game project: it has no Cargo.toml"), "{}", err(&out));
    assert_eq!(err(&out).lines().count(), 1, "{}", err(&out));

    write(&tmp.path().join("lib/Cargo.toml"), "[package]\nname = \"other\"\nversion = \"0.1.0\"\n[workspace]\n");
    write(&tmp.path().join("lib/src/main.rs"), "fn main() {}");
    let out = orr(tmp.path(), &["pack", "lib"], &[]);
    assert_eq!(code(&out), 1);
    assert!(err(&out).contains("does not depend on orr_app"), "{}", err(&out));

    let out = orr(tmp.path(), &["pack", "lib"], &[("CARGO", "no-such-cargo")]);
    assert_eq!(code(&out), 1);
    assert!(err(&out).contains("cargo was not found"), "{}", err(&out));
    assert_eq!(err(&out).lines().count(), 1, "{}", err(&out));

    assert_eq!(code(&orr(tmp.path(), &["pack", "a", "b"], &[])), 2);
    assert_eq!(code(&orr(tmp.path(), &["pack", "--nope"], &[])), 2);
    assert_eq!(code(&orr(tmp.path(), &["help", "pack"], &[])), 0);
}

#[test]
fn packs_a_project_made_by_orr_new() {
    let tmp = tempfile::tempdir().unwrap();
    let repo = std::path::absolute(Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap();
    let out = orr(tmp.path(), &["new", "game", "--engine", repo.to_str().unwrap()], &[]);
    assert_eq!(code(&out), 0, "{}", err(&out));
    // <target>/<profile>/orr: shared, so only the first run compiles the engine.
    let target = Path::new(ORR).parent().and_then(Path::parent).unwrap().to_str().unwrap();
    let out = orr(tmp.path(), &["pack", "game"], &[("CARGO_TARGET_DIR", target)]);
    assert_eq!(code(&out), 0, "{}", err(&out));
    let packed = tmp.path().join("game/dist/game");
    assert_eq!(names(&packed), [program("game"), "scenes".to_string()]);
    assert_eq!(
        fs::read(packed.join("scenes/level.scene.yaml")).unwrap(),
        fs::read(tmp.path().join("game/scenes/level.scene.yaml")).unwrap()
    );
}
