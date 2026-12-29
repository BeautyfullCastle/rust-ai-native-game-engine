//! `orr pack`: builds a game project in release and copies what it needs into a new folder. Needs no running host.

use std::env;
use std::ffi::OsString;
use std::fs;
use std::io::{BufRead, BufReader, ErrorKind};
use std::path::{Path, PathBuf};
use std::process::{Command, Stdio};

use orr_licenses::Notices;
use serde_json::{json, Value as J};

use crate::exe_version::{self, About};
use crate::{args, exe_resources, out, CliErr};

/// The project folders copied next to the program.
const DATA_FOLDERS: [&str; 2] = ["assets", "scenes"];
/// The picture of the window of games made by `orr new`; `pack` also makes it the icon of a Windows program.
const ICON: &str = "assets/icon.png";
/// The folder with the license notices, next to the program.
const LICENSES: &str = "licenses";
const WINDOWS_TARGET: &str = "x86_64-pc-windows-msvc";
const STATIC_CRT: &str = "-Ctarget-feature=+crt-static";

pub fn run(rest: &[String], as_json: bool) -> Result<(), CliErr> {
    let p = args::parse(rest, &[("--out", true), ("--zip", false)], false)?;
    let folder = match p.pos.as_slice() {
        [] => ".",
        [folder] if !folder.is_empty() => folder,
        _ => return Err(CliErr::Usage("pack takes at most one project folder".into())),
    };
    let project = absolute(folder)?;
    let game = read_project(&project)?;
    let name = game.program.clone();
    let dest = match p.get("--out") {
        Some(given) => absolute(given)?,
        None => project.join("dist").join(&name),
    };
    refuse_existing(&dest)?;
    let zip = if p.has("--zip") { Some(zip_path(&dest)?) } else { None };
    if let Some(zip) = &zip {
        refuse_existing(zip)?;
    }
    if let Some(data) = data_folder_holding(&project, &dest) {
        return Err(CliErr::Erp(format!("the output folder cannot be inside '{data}', which is copied into it")));
    }
    let notices = read_licenses(&project)?;
    eprintln!("building '{name}' in release (a first build compiles the engine and takes several minutes)");
    let program = build(&project, &game)?;
    let (files, bytes) = assemble(&project, &program, &game.about, &notices, &dest, zip.as_deref())?;
    if !notices.unknown.is_empty() {
        eprintln!("warning: no license text found for {}; add it to {LICENSES} before you share the game", notices.unknown.join(", "));
    }
    if notices.rust.is_none() {
        eprintln!("warning: this Rust toolchain has no COPYRIGHT-library.html, so the notices of its standard library are missing in {LICENSES}");
    }
    let program_name = program.file_name().unwrap_or_default().to_string_lossy().into_owned();
    if as_json {
        let mut result = json!({"folder": dest.to_string_lossy(), "program": program_name, "files": files, "bytes": bytes});
        if let Some(zip) = &zip {
            result["zip"] = zip.to_string_lossy().into();
        }
        out(&result.to_string());
    } else {
        let give = match &zip {
            Some(zip) => format!("give {} to the player, who unpacks it and double-clicks {program_name}", zip.display()),
            None => format!("give the whole folder to the player, who double-clicks {program_name}"),
        };
        out(&format!(
            "packed '{name}' into {}\n{} file(s), {}.{} MB\n{give}",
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

/// `<dest>.zip`. A dot in the folder name, as in `game 1.2`, stays.
fn zip_path(dest: &Path) -> Result<PathBuf, CliErr> {
    let name = dest.file_name().and_then(|name| name.to_str());
    let name = name.ok_or_else(|| CliErr::Erp(format!("{} cannot name a ZIP file; pass another --out", dest.display())))?;
    Ok(dest.with_file_name(format!("{name}.zip")))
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

/// What `pack` needs to know about the project.
struct Game {
    program: String,
    about: About,
    /// The folders of its path dependencies (the engine) and its build folder.
    engine: Vec<PathBuf>,
    target: Option<PathBuf>,
}

/// Reads the project: a package that uses `orr_app` and has one program to run.
fn read_project(project: &Path) -> Result<Game, CliErr> {
    let shown = project.display();
    let not_a_game = |why: &str| CliErr::Erp(format!("{shown} is not a game project: {why}"));
    let manifest = project.join("Cargo.toml");
    if !manifest.is_file() {
        return Err(not_a_game("it has no Cargo.toml"));
    }
    let metadata = metadata(project, &["--no-deps"])?;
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
    let program = match binaries.as_slice() {
        [] => Err(not_a_game("it has no program to run")),
        [only] => Ok(only.to_string()),
        several => several
            .iter()
            .find(|name| Some(**name) == preferred)
            .map(|name| name.to_string())
            .ok_or_else(|| CliErr::Erp(format!("{shown} has several programs ({}); set default-run in its Cargo.toml", several.join(", ")))),
    }?;
    let about = read_about(package, &program)?;
    // `<engine>/crates/<name>` stands for the whole engine folder.
    let engine = package["dependencies"]
        .as_array()
        .into_iter()
        .flatten()
        .filter_map(|d| d["path"].as_str().map(Path::new))
        .map(|path| path.parent().filter(|p| p.ends_with("crates")).and_then(Path::parent).unwrap_or(path).to_path_buf())
        .collect();
    Ok(Game { program, about, engine, target: metadata["target_directory"].as_str().map(PathBuf::from) })
}

/// What the program file says about the game: `version` and `[package.metadata.orrery]` of its Cargo.toml.
/// The authors are not used: they often hold a mail address.
fn read_about(package: &J, program: &str) -> Result<About, CliErr> {
    let text = |key: &str| match &package["metadata"]["orrery"][key] {
        J::Null => Ok(None),
        J::String(text) if (1..=exe_version::MAX_TEXT).contains(&text.chars().count()) && !text.contains(char::is_control) => {
            Ok(Some(text.clone()))
        }
        _ => Err(CliErr::Erp(format!(
            "'{key}' under [package.metadata.orrery] in Cargo.toml must be one line of 1 to {} characters",
            exe_version::MAX_TEXT
        ))),
    };
    Ok(About {
        title: text("title")?.unwrap_or_else(|| program.to_string()),
        version: package["version"].as_str().unwrap_or("0.0.0").to_string(),
        company: text("company")?,
        copyright: text("copyright")?,
    })
}

/// The license notices of what the build links into the program.
fn read_licenses(project: &Path) -> Result<Notices, CliErr> {
    let toolchain = orr_licenses::toolchain(project).map_err(CliErr::Erp)?;
    let platform = if cfg!(windows) { WINDOWS_TARGET } else { &toolchain.host };
    let metadata = metadata(project, &["--filter-platform", platform])?;
    let intro = "This game contains the software listed here, under the licenses that follow.";
    orr_licenses::collect(intro, &metadata, &toolchain).map_err(CliErr::Erp)
}

fn metadata(project: &Path, args: &[&str]) -> Result<J, CliErr> {
    let output =
        cargo(project).args(["metadata", "--format-version", "1"]).args(args).stderr(Stdio::inherit()).output().map_err(cargo_error)?;
    if !output.status.success() {
        return Err(CliErr::Erp(format!("cargo cannot read the project in {}; its message is above", project.display())));
    }
    serde_json::from_slice(&output.stdout).map_err(|e| CliErr::Erp(format!("cannot read cargo metadata: {e}")))
}

/// The builder's folders, which panic messages would carry into the program. A later entry wins.
fn private_folders(game: &Game) -> Vec<(PathBuf, &'static str)> {
    let home = env::var_os(if cfg!(windows) { "USERPROFILE" } else { "HOME" }).map(PathBuf::from);
    let cargo_home = env::var_os("CARGO_HOME").map(PathBuf::from).or_else(|| Some(home.as_ref()?.join(".cargo")));
    let mut folders = Vec::new();
    folders.extend(home.map(|path| (path, "~")));
    folders.extend(cargo_home.map(|path| (path, "cargo")));
    folders.extend(game.target.clone().map(|path| (path, "target")));
    folders.extend(game.engine.iter().map(|path| (path.clone(), "engine")));
    folders.retain(|(path, _)| path.parent().is_some());
    folders
}

fn remap(folder: &Path, name: &str) -> String {
    format!("--remap-path-prefix={}={name}", folder.display())
}

/// Passes `ours` to every crate of the build without dropping the flags the user already has.
fn add_rustflags(command: &mut Command, ours: Vec<String>) -> Result<(), CliErr> {
    let given = [("CARGO_ENCODED_RUSTFLAGS", Some('\x1f')), ("RUSTFLAGS", None)].into_iter().find_map(|(variable, separator)| {
        env::var_os(variable).map(|value| (variable, separator, value))
    });
    let Some((variable, separator, value)) = given else {
        // Cargo joins this list with the target flags of the user's config files.
        let key = if cfg!(windows) { WINDOWS_TARGET } else { "'cfg(not(windows))'" };
        // A JSON list of strings is also a TOML list.
        command.arg("--config").arg(format!("target.{key}.rustflags={}", json!(ours)));
        return Ok(());
    };
    let value = value.into_string().map_err(|_| CliErr::Erp(format!("{variable} is not valid Unicode")))?;
    let theirs: Vec<&str> = match separator {
        Some(separator) => value.split(separator).filter(|f| !f.is_empty()).collect(),
        None => value.split_whitespace().collect(),
    };
    // The encoded form keeps folders with spaces whole, and cargo prefers it over RUSTFLAGS.
    command.env("CARGO_ENCODED_RUSTFLAGS", theirs.into_iter().chain(ours.iter().map(String::as_str)).collect::<Vec<_>>().join("\x1f"));
    Ok(())
}

/// Builds the program and returns where cargo put it. Cargo's messages go to stderr as usual.
fn build(project: &Path, game: &Game) -> Result<PathBuf, CliErr> {
    let name = game.program.as_str();
    let mut command = cargo(project);
    // `cargo rustc` passes what follows `--` to the program only, not to its dependencies.
    command.args(["rustc", "--release", "--bin", name, "--message-format=json-render-diagnostics"]);
    let mut flags: Vec<String> = private_folders(game).iter().map(|(folder, name)| remap(folder, name)).collect();
    let mut program_only = vec![remap(project, "game")];
    if cfg!(windows) {
        // With --target the build has its own folder, so `cargo run --release` stays up to date.
        command.args(["--target", WINDOWS_TARGET]);
        flags.push(STATIC_CRT.to_string());
        // No console window for the player, and no folder of the .pdb in the program.
        program_only.extend(["/SUBSYSTEM:WINDOWS", "/ENTRY:mainCRTStartup", "/PDBALTPATH:%_PDB%"].map(|arg| format!("-Clink-arg={arg}")));
    }
    add_rustflags(&mut command, flags)?;
    command.arg("--").args(program_only);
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

/// Fills a temporary folder next to `dest` and renames it, so `dest` is never half made. The same goes for `zip`.
fn assemble(
    project: &Path,
    program: &Path,
    about: &About,
    notices: &Notices,
    dest: &Path,
    zip: Option<&Path>,
) -> Result<(Vec<String>, u64), CliErr> {
    let failed = |what: &Path, e: std::io::Error| CliErr::Erp(format!("cannot pack {}: {e}", what.display()));
    let parent = dest.parent().ok_or_else(|| CliErr::Erp(format!("{} is not a usable output folder", dest.display())))?;
    fs::create_dir_all(parent).map_err(|e| failed(parent, e))?;
    let stage = tempfile::Builder::new().prefix(".orr-pack-").tempdir_in(parent).map_err(|e| failed(parent, e))?;
    let mut files = Vec::new();
    let mut bytes = 0;
    let program_name = OsString::from(program.file_name().unwrap_or_default());
    let staged = stage.path().join(&program_name);
    fs::copy(program, &staged).map_err(|e| failed(program, e))?;
    describe(&staged, about, &project.join(ICON)).map_err(|e| failed(&staged, e))?;
    bytes += fs::metadata(&staged).map_err(|e| failed(&staged, e))?.len();
    files.push(program_name.to_string_lossy().into_owned());
    for data in DATA_FOLDERS {
        let source = project.join(data);
        if fs::symlink_metadata(&source).is_ok() {
            copy_tree(&source, &stage.path().join(data), data, &mut files, &mut bytes)?;
        }
    }
    let folder = stage.path().join(LICENSES);
    fs::create_dir(&folder).map_err(|e| failed(&folder, e))?;
    fs::write(folder.join("LICENSES.txt"), &notices.text).map_err(|e| failed(&folder, e))?;
    bytes += notices.text.len() as u64;
    files.push(format!("{LICENSES}/LICENSES.txt"));
    if let Some(rust) = &notices.rust {
        bytes += fs::copy(rust, folder.join("rust-standard-library.html")).map_err(|e| failed(rust, e))?;
        files.push(format!("{LICENSES}/rust-standard-library.html"));
    }
    let zipped = match zip {
        Some(path) => {
            let mut file = tempfile::Builder::new().prefix(".orr-pack-").tempfile_in(parent).map_err(|e| failed(parent, e))?;
            let top = dest.file_name().unwrap_or_default().to_string_lossy();
            crate::zip::write(file.as_file_mut(), stage.path(), &top, &files, &files[0]).map_err(|e| failed(path, e))?;
            // A temporary file is private to its owner; give it the rights of any new file.
            #[cfg(unix)]
            {
                let probe = stage.path().join(LICENSES).join("LICENSES.txt");
                let rights = fs::metadata(&probe).map_err(|e| failed(&probe, e))?.permissions();
                fs::set_permissions(file.path(), rights).map_err(|e| failed(path, e))?;
            }
            Some((file, path))
        }
        None => None,
    };
    refuse_existing(dest)?;
    if let Some((file, path)) = zipped {
        file.persist_noclobber(path).map_err(|e| failed(path, e.error))?;
    }
    if let Err(e) = fs::rename(stage.path(), dest) {
        if let Some(path) = zip {
            let _ = fs::remove_file(path); // made just above
        }
        return Err(failed(dest, e));
    }
    Ok((files, bytes))
}

/// Gives a Windows program its version information and, if the project has the picture, its icon. What it cannot take
/// is left out with a warning: the game itself runs the same.
fn describe(program: &Path, about: &About, picture: &Path) -> std::io::Result<()> {
    let mut bytes = fs::read(program)?;
    if !exe_resources::is_windows_program(&bytes) {
        return Ok(());
    }
    let mut icons = Vec::new();
    if fs::symlink_metadata(picture).is_ok_and(|found| found.is_file()) {
        match exe_resources::icons(&fs::read(picture)?) {
            Ok(made) => icons = made,
            Err(why) => eprintln!("warning: the program file did not get {ICON} as its icon: {why}"),
        }
    }
    let file = program.file_name().unwrap_or_default().to_string_lossy();
    match exe_resources::add(&mut bytes, &icons, &exe_version::resource(about, &file)) {
        Ok(()) => fs::write(program, bytes),
        Err(why) => {
            eprintln!("warning: the program file did not get its icon and version information: {why}");
            Ok(())
        }
    }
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

#[cfg(test)]
mod tests {
    use super::*;

    const PICTURE: &[u8] = include_bytes!("../templates/new_game/icon.png");

    #[test]
    fn only_a_windows_program_is_changed() {
        let tmp = tempfile::tempdir().unwrap();
        let about = read_about(&json!({"version": "1.2.3"}), "game").unwrap();
        assert_eq!((about.title.as_str(), about.version.as_str()), ("game", "1.2.3"));
        let (program, picture) = (tmp.path().join("game"), tmp.path().join("icon.png"));
        for content in [&b"\x7fELF and more"[..], b"MZ but damaged"] {
            fs::write(&program, content).unwrap();
            describe(&program, &about, &picture).unwrap(); // no picture
            fs::write(&picture, PICTURE).unwrap();
            describe(&program, &about, &picture).unwrap();
            assert_eq!(fs::read(&program).unwrap(), content);
            fs::remove_file(&picture).unwrap();
        }
    }
}
