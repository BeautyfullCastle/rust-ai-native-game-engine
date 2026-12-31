//! `orr new` as a child process: no host runs, everything is written under a temporary folder.
// Test harness: the clippy rules of sim code do not apply.
#![allow(clippy::disallowed_types)]

use std::fs;
use std::io::ErrorKind;
use std::path::{Path, PathBuf};
use std::process::{Command, Output};
use std::thread::sleep;
use std::time::{Duration, Instant};

const ORR: &str = env!("CARGO_BIN_EXE_orr");

fn repo() -> PathBuf {
    std::path::absolute(Path::new(env!("CARGO_MANIFEST_DIR")).join("../..")).unwrap()
}

/// `orr` with a host address that nothing listens on, so any connection attempt fails with exit 3.
fn orr(cwd: &Path, args: &[&str]) -> Output {
    Command::new(ORR).current_dir(cwd).env("ORR_ERP", "ws://127.0.0.1:1").args(args).output().expect("spawn orr")
}

/// Runs a program that this process has just copied. While the copy is being written, a test on
/// another thread may fork a child that holds the write handle until its exec; Linux then refuses
/// to run the copy with "Text file busy". That ends by itself, so only that error is retried.
fn run_copied(command: &mut Command) -> Output {
    let deadline = Instant::now() + Duration::from_secs(10);
    loop {
        match command.output() {
            Err(e) if e.kind() == ErrorKind::ExecutableFileBusy && Instant::now() < deadline => sleep(Duration::from_millis(5)),
            result => return result.expect("run the copied program"),
        }
    }
}

fn code(o: &Output) -> i32 {
    o.status.code().expect("exit code")
}

fn err(o: &Output) -> String {
    String::from_utf8_lossy(&o.stderr).into_owned()
}

/// An engine stand-in: only the files that `orr new` looks for.
fn fake_engine(dir: &Path) {
    for name in ["orr_app", "orr_sim"] {
        fs::create_dir_all(dir.join("crates").join(name)).unwrap();
        fs::write(dir.join("crates").join(name).join("Cargo.toml"), "").unwrap();
    }
}

/// The lines of one TOML table, without blank lines and comments.
fn table(text: &str, header: &str) -> Vec<String> {
    let mut lines = text.lines().skip_while(|l| l.trim() != header);
    assert!(lines.next().is_some(), "no {header} in {text}");
    lines.take_while(|l| !l.starts_with('[')).filter(|l| !l.is_empty() && !l.starts_with('#')).map(str::to_string).collect()
}

#[test]
fn writes_the_project_without_a_host() {
    let tmp = tempfile::tempdir().unwrap();
    let out = orr(tmp.path(), &["new", "my_game"]);
    assert_eq!(code(&out), 0, "{}", err(&out));
    let project = tmp.path().join("my_game");
    let read = |f: &str| fs::read_to_string(project.join(f)).unwrap();
    let manifest = read("Cargo.toml");
    assert!(manifest.contains("name = \"my_game\""), "{manifest}");
    assert!(manifest.contains("[package.metadata.orrery]\ntitle = \"my_game\"\n"), "{manifest}");
    assert!(manifest.contains("bytemuck = { version = \"1\", features = [\"derive\"] }"), "{manifest}");
    assert!(manifest.lines().any(|l| l == "[workspace]"), "{manifest}");
    let engine_manifest = fs::read_to_string(repo().join("Cargo.toml")).unwrap();
    for header in ["[profile.release]", "[profile.iterate]"] {
        assert_eq!(table(&manifest, header), table(&engine_manifest, header), "{header} differs from the engine");
    }
    assert!(read("src/main.rs").contains(".title(\"my_game\")"));
    assert!(read("src/main.rs").contains(".remember_keys(\"my_game\", &screens)"));
    assert!(read("src/main.rs").contains(".saves(\"my_game\", SAVE_VERSION)"));
    assert!(read("README.md").starts_with("# my_game"));
    assert_eq!(read(".gitignore"), "/target\n/dist\n");
    assert!(read("scenes/level.scene.yaml").starts_with("schema: orr.scene/1"));
    assert!(read("src/main.rs").contains(".icon(data_file(\"assets/icon.png\"))"));
    assert!(read("src/main.rs").contains(".crash_report(\"my_game\", env!(\"CARGO_PKG_VERSION\"))"));
    assert!(fs::read(project.join("assets/icon.png")).unwrap().starts_with(b"\x89PNG"));
    assert!(read("src/main.rs").contains(".sound_file(\"pickup\", data_file(\"assets/pickup.wav\"))"));
    assert!(read("src/main.rs").contains(".sound_file(\"theme\", data_file(\"assets/theme.ogg\"))"));
    for picture in ["player", "coin"] {
        assert!(read("src/main.rs").contains(&format!(".image_file(\"{picture}\", data_file(\"assets/{picture}.png\"))")));
        assert!(fs::read(project.join(format!("assets/{picture}.png"))).unwrap().starts_with(b"\x89PNG"));
    }
    assert!(orr_app::clip_from_wav(&fs::read(project.join("assets/pickup.wav")).unwrap()).is_ok());
    let theme = fs::read(project.join("assets/theme.ogg")).unwrap();
    assert!(orr_app::clip_from_ogg(&theme).is_ok());
    // The last page says how many frames the music has. 16 seconds to the frame: its end joins its start.
    let last_page = theme.windows(4).rposition(|bytes| bytes == b"OggS").unwrap();
    assert_eq!(theme[last_page + 6..last_page + 14], (16 * 44_100u64).to_le_bytes());
    assert_eq!(fs::read(project.join("Cargo.lock")).unwrap(), fs::read(repo().join("Cargo.lock")).unwrap());
}

#[test]
fn the_3d_template_writes_a_complete_project() {
    let tmp = tempfile::tempdir().unwrap();
    let out = orr(tmp.path(), &["new", "ball_game", "--template", "3d"]);
    assert_eq!(code(&out), 0, "{}", err(&out));
    let project = tmp.path().join("ball_game");
    let read = |f: &str| fs::read_to_string(project.join(f)).unwrap();
    let manifest = read("Cargo.toml");
    let crates: Vec<String> = table(&manifest, "[dependencies]").iter().map(|l| l.split(' ').next().unwrap().to_string()).collect();
    assert_eq!(crates, ["bytemuck", "orr_app", "orr_gfx", "orr_physics3d", "orr_reflect", "orr_sim"]);
    assert!(read("src/main.rs").contains("mod tests;") && read("src/tests.rs").contains("RulesTest<Roll>"));
    assert!(read("src/main.rs").contains(".title(\"ball_game\")"));
    assert!(read("src/main.rs").contains(".remember_keys(\"ball_game\", &screens)"));
    assert!(read("src/main.rs").contains(".saves(\"ball_game\", SAVE_VERSION)"));
    assert!(read("README.md").starts_with("# ball_game"));
    assert_eq!(read(".gitignore"), "/target\n/dist\n");
    assert!(read("scenes/level.scene.yaml").contains("orr_physics3d::Body"));
    assert!(read("src/main.rs").contains(".quality_key(KeyCode::F10)"));
    assert!(read("src/main.rs").contains(".with_graphics(GraphicsWords::default())"));
    assert!(fs::read(project.join("assets/icon.png")).unwrap().starts_with(b"\x89PNG"));
    assert!(read("src/main.rs").contains(".sound_file(\"pickup\", data_file(\"assets/pickup.wav\"))"));
    assert!(read("src/main.rs").contains(".sound_file(\"theme\", data_file(\"assets/theme.ogg\"))"));
    assert!(project.join("assets/pickup.wav").is_file() && project.join("assets/theme.ogg").is_file());
    assert!(project.join("Cargo.lock").is_file());
}

#[test]
fn the_coop_template_writes_a_complete_project() {
    let tmp = tempfile::tempdir().unwrap();
    let out = orr(tmp.path(), &["new", "our_game", "--template", "coop"]);
    assert_eq!(code(&out), 0, "{}", err(&out));
    let project = tmp.path().join("our_game");
    let read = |f: &str| fs::read_to_string(project.join(f)).unwrap();
    let crates: Vec<String> = table(&read("Cargo.toml"), "[dependencies]").iter().map(|l| l.split(' ').next().unwrap().to_string()).collect();
    assert_eq!(crates, ["bytemuck", "orr_app", "orr_reflect", "orr_sim"]);
    let main = read("src/main.rs");
    assert!(main.contains(".title(\"our_game\")") && !main.contains("{{name}}"));
    assert!(read("README.md").starts_with("# our_game") && !read("README.md").contains("{{name}}"));
    assert!(read("scenes/level.scene.yaml").contains("Player: { slot: 1"));
    for file in ["src/tests.rs", "assets/icon.png", "assets/pickup.wav", "assets/theme.ogg", "Cargo.lock", ".gitignore"] {
        assert!(project.join(file).is_file(), "{file}");
    }
}

#[test]
fn the_default_template_is_2d() {
    let tmp = tempfile::tempdir().unwrap();
    assert_eq!(code(&orr(tmp.path(), &["new", "plain", "--name", "game"])), 0);
    assert_eq!(code(&orr(tmp.path(), &["new", "named", "--name", "game", "--template=2d"])), 0);
    for file in ["Cargo.toml", "src/main.rs", "src/tests.rs", "scenes/level.scene.yaml", "assets/icon.png", "assets/pickup.wav", "assets/theme.ogg", "README.md"] {
        assert_eq!(fs::read(tmp.path().join("plain").join(file)).unwrap(), fs::read(tmp.path().join("named").join(file)).unwrap(), "{file}");
    }
}

#[test]
fn an_unknown_template_lists_the_choices_and_creates_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    let out = orr(tmp.path(), &["new", "game", "--template", "4d"]);
    assert_eq!(code(&out), 2, "{}", err(&out));
    assert!(err(&out).contains("unknown template '4d'; choose one of: 2d, 3d, coop"), "{}", err(&out));
    assert!(!tmp.path().join("game").exists());
}

#[test]
fn an_empty_folder_is_used_and_a_filled_one_is_refused() {
    let tmp = tempfile::tempdir().unwrap();
    fs::create_dir(tmp.path().join("game")).unwrap();
    assert_eq!(code(&orr(tmp.path(), &["new", "game"])), 0);

    fs::create_dir(tmp.path().join("used")).unwrap();
    fs::write(tmp.path().join("used/keep.txt"), "mine").unwrap();
    let out = orr(tmp.path(), &["new", "used"]);
    assert_eq!(code(&out), 1, "{}", err(&out));
    assert!(err(&out).contains("is not empty"), "{}", err(&out));
    assert_eq!(fs::read_dir(tmp.path().join("used")).unwrap().count(), 1);
    assert_eq!(fs::read_to_string(tmp.path().join("used/keep.txt")).unwrap(), "mine");

    fs::write(tmp.path().join("file"), "mine").unwrap();
    let out = orr(tmp.path(), &["new", "file"]);
    assert_eq!(code(&out), 1, "{}", err(&out));
    assert_eq!(fs::read_to_string(tmp.path().join("file")).unwrap(), "mine");
}

#[test]
fn invalid_names_ask_for_name_and_create_nothing() {
    let tmp = tempfile::tempdir().unwrap();
    for folder in ["게임", "my game", "1game", "match", "test", "nul", "orr-app"] {
        let out = orr(tmp.path(), &["new", folder]);
        assert_eq!(code(&out), 2, "{folder}: {}", err(&out));
        assert!(err(&out).contains("--name"), "{folder}: {}", err(&out));
        assert!(!tmp.path().join(folder).exists(), "{folder}");
    }
    assert_eq!(code(&orr(tmp.path(), &["new", "ok", "--name", "no space"])), 2);
    // --name is a global flag elsewhere; for `new` it belongs to the command.
    let out = orr(tmp.path(), &["new", "게임 폴더", "--name", "my-game"]);
    assert_eq!(code(&out), 0, "{}", err(&out));
    assert!(fs::read_to_string(tmp.path().join("게임 폴더/Cargo.toml")).unwrap().contains("name = \"my-game\""));
}

#[test]
fn usage_errors_are_exit_2() {
    let tmp = tempfile::tempdir().unwrap();
    for args in [vec!["new"], vec!["new", "a", "b"], vec!["new", "a", "--nope"], vec!["new", "a", "--engine"]] {
        let out = orr(tmp.path(), &args);
        assert_eq!(code(&out), 2, "{args:?}: {}", err(&out));
    }
    assert_eq!(code(&orr(tmp.path(), &["help", "new"])), 0);
}

#[test]
fn the_engine_path_is_written_for_toml() {
    let tmp = tempfile::tempdir().unwrap();
    // An apostrophe, a space and Korean letters; a double quote cannot be in a Windows file name.
    let engine = tmp.path().join("엔진 it's here");
    fake_engine(&engine);
    let out = orr(tmp.path(), &["new", "game", "--engine", "엔진 it's here"]);
    assert_eq!(code(&out), 0, "{}", err(&out));
    let manifest = fs::read_to_string(tmp.path().join("game/Cargo.toml")).unwrap();
    let line = manifest.lines().find(|l| l.starts_with("orr_app")).unwrap();
    assert!(line.contains("엔진 it's here/crates/orr_app\" }"), "{line}");
    assert!(!line.contains('\\') && !line.contains("//?/"), "{line}");
    assert!(!tmp.path().join("game/Cargo.lock").exists(), "an engine without a lock file gives none");
}

#[cfg(windows)]
#[test]
fn a_verbatim_engine_path_loses_its_prefix() {
    let tmp = tempfile::tempdir().unwrap();
    fake_engine(&tmp.path().join("engine"));
    let verbatim = tmp.path().join("engine").canonicalize().unwrap();
    assert!(verbatim.to_str().unwrap().starts_with(r"\\?\"));
    let out = orr(tmp.path(), &["new", "game", "--engine", verbatim.to_str().unwrap()]);
    assert_eq!(code(&out), 0, "{}", err(&out));
    let manifest = fs::read_to_string(tmp.path().join("game/Cargo.toml")).unwrap();
    assert!(!manifest.contains('?') && !manifest.contains('\\'), "{manifest}");
}

#[test]
fn a_missing_engine_says_to_pass_it() {
    let tmp = tempfile::tempdir().unwrap();
    let out = orr(tmp.path(), &["new", "game", "--engine", "nowhere"]);
    assert_eq!(code(&out), 1, "{}", err(&out));
    assert!(err(&out).contains("--engine"), "{}", err(&out));

    // A copy of the program outside the repository, run outside it, finds no engine.
    let exe = tmp.path().join(Path::new(ORR).file_name().unwrap());
    fs::copy(ORR, &exe).unwrap();
    let out = run_copied(Command::new(&exe).current_dir(tmp.path()).args(["new", "game"]));
    assert_eq!(code(&out), 1, "{}", err(&out));
    assert!(err(&out).contains("Pass --engine"), "{}", err(&out));
    assert!(!tmp.path().join("game").exists());

    // The same copy run inside the repository finds it from the current folder.
    let out = run_copied(Command::new(&exe).current_dir(repo().join("crates")).arg("new").arg(tmp.path().join("found")));
    assert_eq!(code(&out), 0, "{}", err(&out));
}

#[test]
#[ignore = "compiles the engine for the generated projects, which takes minutes on a cold target folder"]
fn the_generated_project_compiles_and_its_tests_pass() {
    let tmp = tempfile::tempdir().unwrap();
    // <target>/<profile>/orr
    let target = Path::new(ORR).parent().and_then(Path::parent).unwrap();
    for template in ["2d", "3d", "coop"] {
        let name = format!("game_{template}");
        assert_eq!(code(&orr(tmp.path(), &["new", &name, "--template", template, "--engine", repo().to_str().unwrap()])), 0);
        let status = Command::new(env!("CARGO"))
            .current_dir(tmp.path().join(&name))
            .env("CARGO_TARGET_DIR", target)
            .args(["test", "-j", "6", "--profile", "iterate"])
            .status()
            .unwrap();
        assert!(status.success(), "{template}");
    }
}
