//! `orr pack`: builds a game project in release and copies what it needs into a new folder. Needs no running host.

use std::env;
use std::ffi::OsString;
use std::fs;
use std::io::{BufRead, BufReader, ErrorKind};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use serde_json::{json, Value as J};

use crate::{args, out, CliErr};

/// The project folders copied next to the program.
const DATA_FOLDERS: [&str; 2] = ["assets", "scenes"];
const WINDOWS_TARGET: &str = "x86_64-pc-windows-msvc";
const STATIC_CRT: &str = "-Ctarget-feature=+crt-static";

pub fn run(rest: &[String], as_json: bool) -> Result<(), CliErr> {
    let p = args::parse(rest, &[("--out", true)], false)?;
    let folder = match p.pos.as_slice() {
        [] => ".",
        [folder] if !folder.is_empty() => folder,
        _ => return Err(CliErr::Usage("pack takes at most one project folder".into())),
    };
    let project = absolute(folder)?;
    let name = game_binary(&project)?;
    let dest = match p.get("--out") {
        Some(given) => absolute(given)?,
        None => project.join("dist").join(&name),
    };
    refuse_existing(&dest)?;
    if let Some(data) = data_folder_holding(&project, &dest) {
        return Err(CliErr::Erp(format!("the output folder cannot be inside '{data}', which is copied into it")));
    }
    eprintln!("building '{name}' in release (a first build compiles the engine and takes several minutes)");
    let program = build(&project, &name)?;
    let (files, bytes) = assemble(&project, &program, &dest)?;
    let program_name = program.file_name().unwrap_or_default().to_string_lossy().into_owned();
    if as_json {
        out(&json!({"folder": dest.to_string_lossy(), "program": program_name, "files": files, "bytes": bytes}).to_string());
    } else {
        out(&format!(
            "packed '{name}' into {}\n{} file(s), {}.{} MB\ngive the whole folder to the player, who double-clicks {program_name}",
            dest.display(),
            files.len(),
            bytes / 1_000_000,
            bytes / 100_000 % 10
        ));
    }
    Ok(())
}

fn absolute(path: &str) -> Result<PathBuf, CliErr> {
    std::path::absolute(path).map_err(|e| CliErr::Erp(format!("cannot resolve '{path}': {e}")))
}

/// The data folder that `dest` is inside, by where the folders really are and in any letter case.
fn data_folder_holding(project: &Path, dest: &Path) -> Option<&'static str> {
    let existing = dest.ancestors().find(|a| a.exists())?;
    let real = fs::canonicalize(existing).ok()?.join(dest.strip_prefix(existing).ok()?);
    let inside = real.strip_prefix(fs::canonicalize(project).ok()?).ok()?;
    let first = inside.components().next()?.as_os_str();
    DATA_FOLDERS.into_iter().find(|data| first.eq_ignore_ascii_case(data))
}

/// Cargo's own name when this program runs under cargo, else the one on PATH.
fn cargo(project: &Path) -> Command {
    let mut command = Command::new(env::var_os("CARGO").unwrap_or_else(|| "cargo".into()));
    // Cargo finds `.cargo/config.toml` from the current folder.
    command.current_dir(project);
    command
}

fn cargo_error(e: std::io::Error) -> CliErr {
    match e.kind() {
        ErrorKind::NotFound => CliErr::Erp("cargo was not found; install Rust from https://rustup.rs and open a new terminal".into()),
        _ => CliErr::Erp(format!("cannot run cargo: {e}")),
    }
}

/// The name of the program to pack: the binary of a package that uses `orr_app`.
fn game_binary(project: &Path) -> Result<String, CliErr> {
    let shown = project.display();
    let not_a_game = |why: &str| CliErr::Erp(format!("{shown} is not a game project: {why}"));
    let manifest = project.join("Cargo.toml");
    if !manifest.is_file() {
        return Err(not_a_game("it has no Cargo.toml"));
    }
    let output = cargo(project)
        .args(["metadata", "--no-deps", "--format-version", "1"])
        .stderr(Stdio::inherit())
        .output()
        .map_err(cargo_error)?;
    if !output.status.success() {
        return Err(CliErr::Erp(format!("cargo cannot read the project in {shown}; its message is above")));
    }
    let metadata: J = serde_json::from_slice(&output.stdout).map_err(|e| CliErr::Erp(format!("cannot read cargo metadata: {e}")))?;
    let wanted = fs::canonicalize(&manifest).ok();
    let package = metadata["packages"]
        .as_array()
        .into_iter()
        .flatten()
        .find(|package| package["manifest_path"].as_str().and_then(|path| fs::canonicalize(path).ok()) == wanted)
        .ok_or_else(|| not_a_game("its Cargo.toml has no [package]"))?;
    let uses_engine = package["dependencies"].as_array().into_iter().flatten().any(|d| d["name"] == "orr_app" && d["kind"].is_null());
    if !uses_engine {
        return Err(not_a_game("it does not depend on orr_app"));
    }
    let binaries: Vec<&str> = package["targets"]
        .as_array()
        .into_iter()
        .flatten()
        .filter(|target| target["kind"].as_array().is_some_and(|kinds| kinds.iter().any(|k| k == "bin")))
        .filter_map(|target| target["name"].as_str())
        .collect();
    let preferred = package["default_run"].as_str().or_else(|| package["name"].as_str());
    match binaries.as_slice() {
        [] => Err(not_a_game("it has no program to run")),
        [only] => Ok(only.to_string()),
        several => several
            .iter()
            .find(|name| Some(**name) == preferred)
            .map(|name| name.to_string())
            .ok_or_else(|| CliErr::Erp(format!("{shown} has several programs ({}); set default-run in its Cargo.toml", several.join(", ")))),
    }
}

/// Adds the static C runtime without dropping the flags the user already has.
fn static_crt(command: &mut Command) {
    for (variable, separator) in [("CARGO_ENCODED_RUSTFLAGS", "\x1f"), ("RUSTFLAGS", " ")] {
        if let Some(mut flags) = env::var_os(variable) {
            if !flags.is_empty() {
                flags.push(separator);
            }
            flags.push(STATIC_CRT);
            command.env(variable, flags);
            return;
        }
    }
    // Cargo joins this list with the target flags of the user's config files.
    command.arg("--config").arg(format!("target.{WINDOWS_TARGET}.rustflags=[\"{STATIC_CRT}\"]"));
}

/// Builds the program and returns where cargo put it. Cargo's messages go to stderr as usual.
fn build(project: &Path, name: &str) -> Result<PathBuf, CliErr> {
    let mut command = cargo(project);
    command.args(["build", "--release", "--bin", name, "--message-format=json-render-diagnostics"]);
    if cfg!(windows) {
        // With --target the build has its own folder, so `cargo run --release` stays up to date.
        command.args(["--target", WINDOWS_TARGET]);
        static_crt(&mut command);
    }
    let mut child = command.stdout(Stdio::piped()).spawn().map_err(cargo_error)?;
    let mut program = None;
    for line in BufReader::new(child.stdout.take().expect("stdout is piped")).split(b'\n') {
        let line = line.map_err(cargo_error)?;
        let Ok(message) = serde_json::from_slice::<J>(&line) else { continue };
        if message["reason"] == "compiler-artifact" && message["target"]["name"] == name {
            if let Some(path) = message["executable"].as_str() {
                program = Some(PathBuf::from(path));
            }
        }
    }
    if !child.wait().map_err(cargo_error)?.success() {
        return Err(CliErr::Erp("the build failed; cargo's messages are above. Nothing was packed".into()));
    }
    program.ok_or_else(|| CliErr::Erp(format!("cargo did not report a program for '{name}'")))
}

fn refuse_existing(dest: &Path) -> Result<(), CliErr> {
    match fs::symlink_metadata(dest) {
        Ok(_) => Err(CliErr::Erp(format!("{} already exists; delete it or pass another --out", dest.display()))),
        Err(e) if e.kind() == ErrorKind::NotFound => Ok(()),
        Err(e) => Err(CliErr::Erp(format!("cannot use {}: {e}", dest.display()))),
    }
}

/// Fills a temporary folder next to `dest` and renames it, so `dest` is never half made.
fn assemble(project: &Path, program: &Path, dest: &Path) -> Result<(Vec<String>, u64), CliErr> {
    let failed = |what: &Path, e: std::io::Error| CliErr::Erp(format!("cannot pack {}: {e}", what.display()));
    let parent = dest.parent().ok_or_else(|| CliErr::Erp(format!("{} is not a usable output folder", dest.display())))?;
    fs::create_dir_all(parent).map_err(|e| failed(parent, e))?;
    let stage = tempfile::Builder::new().prefix(".orr-pack-").tempdir_in(parent).map_err(|e| failed(parent, e))?;
    let mut files = Vec::new();
    let mut bytes = 0;
    let program_name = OsString::from(program.file_name().unwrap_or_default());
    bytes += fs::copy(program, stage.path().join(&program_name)).map_err(|e| failed(program, e))?;
    files.push(program_name.to_string_lossy().into_owned());
    for data in DATA_FOLDERS {
        let source = project.join(data);
        if fs::symlink_metadata(&source).is_ok() {
            copy_tree(&source, &stage.path().join(data), data, &mut files, &mut bytes)?;
        }
    }
    refuse_existing(dest)?;
    fs::rename(stage.path(), dest).map_err(|e| failed(dest, e))?;
    Ok((files, bytes))
}

/// Copies plain files and folders; a link could lead anywhere, also back into itself.
fn copy_tree(source: &Path, dest: &Path, shown: &str, files: &mut Vec<String>, bytes: &mut u64) -> Result<(), CliErr> {
    let failed = |e: std::io::Error| CliErr::Erp(format!("cannot copy {}: {e}", source.display()));
    let kind = fs::symlink_metadata(source).map_err(failed)?.file_type();
    if kind.is_file() {
        *bytes += fs::copy(source, dest).map_err(failed)?;
        files.push(shown.to_string());
    } else if kind.is_dir() {
        fs::create_dir(dest).map_err(failed)?;
        let mut names = fs::read_dir(source).map_err(failed)?.map(|entry| entry.map(|e| e.file_name())).collect::<Result<Vec<_>, _>>().map_err(failed)?;
        names.sort();
        for name in names {
            let shown = format!("{shown}/{}", name.to_string_lossy());
            copy_tree(&source.join(&name), &dest.join(&name), &shown, files, bytes)?;
        }
    } else {
        return Err(CliErr::Erp(format!("{} is a link; orr pack copies plain files and folders only", source.display())));
    }
    Ok(())
}
