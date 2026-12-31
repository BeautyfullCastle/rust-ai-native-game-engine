//! `orr new`: writes a standalone `orr_app` game project. Needs no running host.

use std::fs::{self, OpenOptions};
use std::io::Write;
use std::path::{Path, PathBuf};

use serde_json::json;

use crate::{args, out, CliErr};

/// One kind of starting game.
struct Template {
    name: &'static str,
    main_rs: &'static str,
    tests_rs: &'static str,
    readme: &'static str,
    level: &'static str,
    icon: &'static [u8],
    /// The pictures of the game, CC0: `templates/make_pictures.py` makes them.
    pictures: &'static [(&'static str, &'static [u8])],
    /// The engine crates the game code names.
    crates: &'static [&'static str],
}

/// The first one is made without `--template`.
const TEMPLATES: &[Template] = &[
    Template {
        name: "2d",
        main_rs: include_str!("../templates/new_game/src/main.rs"),
        tests_rs: include_str!("../templates/new_game/src/tests.rs"),
        readme: include_str!("../templates/new_game/README.md"),
        level: include_str!("../templates/new_game/scenes/level.scene.yaml"),
        icon: include_bytes!("../templates/new_game/icon.png"),
        pictures: &[
            ("assets/player.png", include_bytes!("../templates/new_game/player.png")),
            ("assets/coin.png", include_bytes!("../templates/new_game/coin.png")),
        ],
        crates: &["orr_app", "orr_reflect", "orr_sim"],
    },
    Template {
        name: "3d",
        main_rs: include_str!("../templates/new_game_3d/src/main.rs"),
        tests_rs: include_str!("../templates/new_game_3d/src/tests.rs"),
        readme: include_str!("../templates/new_game_3d/README.md"),
        level: include_str!("../templates/new_game_3d/scenes/level.scene.yaml"),
        icon: include_bytes!("../templates/new_game_3d/icon.png"),
        pictures: &[],
        crates: &["orr_app", "orr_gfx", "orr_physics3d", "orr_reflect", "orr_sim"],
    },
    Template {
        name: "coop",
        main_rs: include_str!("../templates/new_game_coop/src/main.rs"),
        tests_rs: include_str!("../templates/new_game_coop/src/tests.rs"),
        readme: include_str!("../templates/new_game_coop/README.md"),
        level: include_str!("../templates/new_game_coop/scenes/level.scene.yaml"),
        icon: include_bytes!("../templates/new_game/icon.png"),
        pictures: &[],
        crates: &["orr_app", "orr_reflect", "orr_sim"],
    },
];
/// The pickup sound of all templates: the CC0 one of the tutorial.
const PICKUP_WAV: &[u8] = include_bytes!("../../../tutorial/star_pick/assets/pickup.wav");
/// The music of all templates, CC0: `templates/make_theme_ogg.py` makes it.
const THEME_OGG: &[u8] = include_bytes!("../templates/theme.ogg");
const GITIGNORE: &str = "/target\n/dist\n";

/// The profiles of the engine's root `Cargo.toml`: `iterate` inherits `release`, so both are needed.
const PROFILES: &str = r#"[profile.release]
debug = 0
strip = "debuginfo"
codegen-units = 1
lto = "thin"

[profile.iterate]
inherits = "release"
lto = "off"
codegen-units = 16
incremental = true
"#;

/// Names cargo refuses, names that clash with its build folders or Windows devices, and the direct dependencies. '-' counts as '_'.
const RESERVED: &[&str] = &[
    "_", "abstract", "as", "async", "await", "become", "box", "break", "const", "continue", "crate", "do", "dyn", "else", "enum", "extern",
    "false", "final", "fn", "for", "gen", "if", "impl", "in", "let", "loop", "macro", "match", "mod", "move", "mut", "override", "priv",
    "pub", "ref", "return", "self", "Self", "static", "struct", "super", "trait", "true", "try", "type", "typeof", "unsafe", "unsized",
    "use", "virtual", "where", "while", "yield", "alloc", "core", "proc_macro", "std", "test", "build", "deps", "examples",
    "incremental", "con", "prn", "aux", "nul", "bytemuck", "orr_app", "orr_gfx", "orr_physics3d", "orr_reflect", "orr_sim",
];

pub fn run(rest: &[String], as_json: bool) -> Result<(), CliErr> {
    let p = args::parse(rest, &[("--name", true), ("--engine", true), ("--template", true)], false)?;
    let [folder] = p.pos.as_slice() else {
        return Err(CliErr::Usage("new needs exactly one folder".into()));
    };
    if folder.is_empty() {
        return Err(CliErr::Usage("the folder must not be empty".into()));
    }
    let template = template(p.get("--template"))?;
    let folder = std::path::absolute(folder).map_err(|e| CliErr::Erp(format!("cannot resolve '{folder}': {e}")))?;
    let name = crate_name(&folder, p.get("--name"))?;
    let engine = find_engine(p.get("--engine"))?;
    let files = write_project(&folder, &name, &engine, template)?;
    if as_json {
        out(&json!({"folder": folder.to_string_lossy(), "name": name, "engine": engine.to_string_lossy(), "files": files}).to_string());
    } else {
        out(&format!(
            "created '{name}' in {}\nengine: {}\nrun it:\n  cd \"{}\"\n  cargo run --profile iterate\ntest its rules:\n  cargo test --profile iterate",
            folder.display(),
            engine.display(),
            folder.display()
        ));
    }
    Ok(())
}

fn template(given: Option<&str>) -> Result<&'static Template, CliErr> {
    let Some(given) = given else { return Ok(&TEMPLATES[0]) };
    TEMPLATES.iter().find(|t| t.name == given).ok_or_else(|| {
        let names: Vec<&str> = TEMPLATES.iter().map(|t| t.name).collect();
        CliErr::Usage(format!("unknown template '{given}'; choose one of: {}", names.join(", ")))
    })
}

fn crate_name(folder: &Path, given: Option<&str>) -> Result<String, CliErr> {
    let name = match given {
        Some(name) => name,
        None => folder.file_name().and_then(|n| n.to_str()).unwrap_or_default(),
    };
    let valid = name.starts_with(|c: char| c.is_ascii_alphabetic() || c == '_')
        && name.chars().all(|c| c.is_ascii_alphanumeric() || c == '_' || c == '-')
        && !RESERVED.contains(&name.replace('-', "_").as_str());
    if valid {
        return Ok(name.to_string());
    }
    let from = if given.is_some() { "" } else { " (taken from the folder name)" };
    Err(CliErr::Usage(format!(
        "'{name}'{from} is not a usable crate name. Pass --name with ASCII letters, digits, '-' or '_', not starting with a digit and not a reserved word, for example --name my_game"
    )))
}

fn is_engine(dir: &Path) -> bool {
    dir.join("crates/orr_app/Cargo.toml").is_file() && dir.join("crates/orr_sim/Cargo.toml").is_file()
}

fn find_engine(given: Option<&str>) -> Result<PathBuf, CliErr> {
    if let Some(given) = given {
        let dir = std::path::absolute(given).map_err(|e| CliErr::Erp(format!("cannot resolve --engine '{given}': {e}")))?;
        return if is_engine(&dir) {
            Ok(dir)
        } else {
            Err(CliErr::Erp(format!("--engine '{given}' is not an Orrery repository: it has no crates/orr_app/Cargo.toml and crates/orr_sim/Cargo.toml")))
        };
    }
    let starts = [std::env::current_exe().ok(), std::env::current_dir().ok()];
    starts
        .iter()
        .flatten()
        .find_map(|start| start.ancestors().find(|dir| is_engine(dir)))
        .map(Path::to_path_buf)
        .ok_or_else(|| CliErr::Erp("cannot find the Orrery repository from this program or the current folder. Pass --engine <repo path>".into()))
}

/// A path as the content of a TOML basic string: forward slashes, no `\\?\` prefix.
fn toml_path(path: &Path) -> Result<String, CliErr> {
    let text = path.to_str().ok_or_else(|| CliErr::Erp(format!("the engine path is not valid Unicode: {}", path.display())))?;
    let text = if cfg!(windows) {
        let plain = match text.strip_prefix(r"\\?\UNC\") {
            Some(share) => format!(r"\\{share}"),
            None => text.strip_prefix(r"\\?\").unwrap_or(text).to_string(),
        };
        plain.replace('\\', "/")
    } else {
        text.to_string()
    };
    Ok(toml_escape(&text))
}

fn toml_escape(text: &str) -> String {
    let mut escaped = String::with_capacity(text.len());
    for c in text.chars() {
        match c {
            '"' | '\\' => escaped.extend(['\\', c]),
            c if c.is_control() => escaped.push_str(&format!("\\u{:04X}", u32::from(c))),
            c => escaped.push(c),
        }
    }
    escaped
}

fn cargo_toml(name: &str, engine: &str, crates: &[&str]) -> String {
    let crates: String = crates.iter().map(|c| format!("{c} = {{ path = \"{engine}/crates/{c}\" }}\n")).collect();
    format!(
        r#"[package]
name = "{name}"
version = "0.1.0"
edition = "2021"
publish = false

# What Windows shows about the program that `orr pack` makes, with the version above. More keys: company, copyright.
[package.metadata.orrery]
title = "{name}"

[dependencies]
bytemuck = {{ version = "1", features = ["derive"] }}
{crates}
# This project is its own workspace, also when it sits inside another one.
[workspace]

{PROFILES}"#
    )
}

/// Refuses a folder that holds anything; a missing one is fine.
fn refuse_filled(folder: &Path) -> Result<(), CliErr> {
    let shown = folder.display();
    match fs::read_dir(folder) {
        Ok(mut entries) => match entries.next() {
            Some(_) => Err(CliErr::Erp(format!("{shown} is not empty; choose a new or empty folder"))),
            None => Ok(()),
        },
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => Ok(()),
        Err(e) => Err(CliErr::Erp(format!("cannot use {shown} as a folder: {e}"))),
    }
}

/// The names and contents of the project's files.
fn project_files(name: &str, engine: &Path, template: &Template) -> Result<Vec<(&'static str, Vec<u8>)>, CliErr> {
    let mut files = vec![
        ("Cargo.toml", cargo_toml(name, &toml_path(engine)?, template.crates).into_bytes()),
        ("src/main.rs", template.main_rs.replace("{{name}}", name).into_bytes()),
        ("src/tests.rs", template.tests_rs.as_bytes().to_vec()),
        ("scenes/level.scene.yaml", template.level.as_bytes().to_vec()),
        ("assets/icon.png", template.icon.to_vec()),
        ("assets/pickup.wav", PICKUP_WAV.to_vec()),
        ("assets/theme.ogg", THEME_OGG.to_vec()),
        (".gitignore", GITIGNORE.as_bytes().to_vec()),
        ("README.md", template.readme.replace("{{name}}", name).into_bytes()),
    ];
    files.extend(template.pictures.iter().map(|&(file, png)| (file, png.to_vec())));
    // The engine's lock file makes the project build the dependency versions the engine was built with.
    match fs::read(engine.join("Cargo.lock")) {
        Ok(lock) => files.push(("Cargo.lock", lock)),
        Err(e) if e.kind() == std::io::ErrorKind::NotFound => {}
        Err(e) => return Err(CliErr::Erp(format!("cannot read the engine's Cargo.lock: {e}"))),
    }
    Ok(files)
}

/// Writes the files into a new or empty folder and returns their names. Nothing is overwritten or removed.
fn write_project(folder: &Path, name: &str, engine: &Path, template: &Template) -> Result<Vec<&'static str>, CliErr> {
    refuse_filled(folder)?;
    let files = project_files(name, engine, template)?;
    let shown = folder.display();
    let incomplete = |path: &Path, e: std::io::Error| {
        CliErr::Erp(format!("cannot write {}: {e}. The project in {shown} is incomplete; files already written were left there", path.display()))
    };
    for sub in ["src", "scenes", "assets"] {
        let dir = folder.join(sub);
        fs::create_dir_all(&dir).map_err(|e| incomplete(&dir, e))?;
    }
    for (file, content) in &files {
        let path = folder.join(file);
        OpenOptions::new()
            .write(true)
            .create_new(true)
            .open(&path)
            .and_then(|mut f| f.write_all(content))
            .map_err(|e| incomplete(&path, e))?;
    }
    Ok(files.into_iter().map(|(file, _)| file).collect())
}
