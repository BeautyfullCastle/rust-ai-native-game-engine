//! The license notices that go next to a game: the engine, every crate linked into the program and Rust's own library.
//! `orr pack` uses this for a project, the build scripts of `orr_sample`, `orr_navigation_view` and `orr_editor` for the
//! players they export, and the `bundle` tool of the static game starter for the game it delivers.

use std::collections::{BTreeMap, BTreeSet};
use std::env;
use std::ffi::OsStr;
use std::fs;
use std::path::{Path, PathBuf};
use std::process::Command;

use serde_json::Value as J;

const APACHE: &str = include_str!("../texts/Apache-2.0.txt");
const BOOST: &str = include_str!("../texts/BSL-1.0.txt");
const MIT: &str = include_str!("../texts/MIT.txt");
const CRATES_IO: &str = "registry+https://github.com/rust-lang/crates.io-index";
/// How the names of license files start, in lower case.
const FILE_NAMES: [&str; 6] = ["license", "licence", "copying", "copyright", "notice", "unlicense"];

/// What goes into the `licenses` folder.
pub struct Notices {
    pub text: String,
    /// The notices of Rust's standard library, if the toolchain has them.
    pub rust: Option<PathBuf>,
    /// Crates whose license text was not found: the builder has to look at them.
    pub unknown: Vec<String>,
}

/// The toolchain cargo uses for the project.
pub struct Toolchain {
    pub host: String,
    sysroot: PathBuf,
}

pub fn toolchain(project: &Path) -> Result<Toolchain, String> {
    let ask = |args: &[&str]| {
        let output = Command::new(env::var_os("RUSTC").unwrap_or_else(|| "rustc".into()))
            .current_dir(project)
            .args(args)
            .output()
            .map_err(|e| format!("cannot run rustc: {e}"))?;
        match output.status.success() {
            true => Ok(String::from_utf8_lossy(&output.stdout).into_owned()),
            false => Err(format!("rustc failed: {}", String::from_utf8_lossy(&output.stderr).trim())),
        }
    };
    let version = ask(&["-vV"])?;
    let host = version.lines().find_map(|line| line.strip_prefix("host: ")).ok_or_else(|| "rustc -vV names no host".to_string())?;
    Ok(Toolchain { host: host.to_string(), sysroot: PathBuf::from(ask(&["--print", "sysroot"])?.trim_end()) })
}

/// The notices for the programs of the package at `manifest`, built for any of `targets` with any of its features. Runs
/// cargo.
pub fn of_package(intro: &str, manifest: &Path, targets: &[&str]) -> Result<Notices, String> {
    let folder = manifest.parent().ok_or_else(|| format!("{} is not a Cargo.toml", manifest.display()))?;
    let output = Command::new(env::var_os("CARGO").unwrap_or_else(|| "cargo".into()))
        .current_dir(folder)
        .args(["metadata", "--locked", "--format-version", "1", "--all-features", "--manifest-path"])
        .arg(manifest)
        .args(targets.iter().flat_map(|target| ["--filter-platform", target]))
        .output()
        .map_err(|e| format!("cannot run cargo metadata: {e}"))?;
    if !output.status.success() {
        let message = String::from_utf8_lossy(&output.stderr);
        return Err(format!("cargo metadata failed (without a network, run `cargo fetch` first): {}", message.trim()));
    }
    let metadata = serde_json::from_slice(&output.stdout).map_err(|e| format!("cannot read cargo metadata: {e}"))?;
    collect(intro, &metadata, &toolchain(folder)?)
}

/// For the build script of a crate of the engine that exports players built from it: writes `LICENSES.txt` and
/// `rust-standard-library.html` to `OUT_DIR`. The second is empty if the toolchain has no such file. An export copies a
/// player that is already built, so the notices have to be made when the exporter is built. `targets` are the platforms
/// of the players; empty means the one this build is for.
pub fn for_exported_players(targets: &[&str]) -> Result<(), String> {
    let var = |name: &str| env::var(name).map_err(|e| format!("{name}: {e}"));
    let package = PathBuf::from(var("CARGO_MANIFEST_DIR")?);
    let out = PathBuf::from(var("OUT_DIR")?);
    for input in ["Cargo.toml", "../../Cargo.toml", "../../Cargo.lock", "../../LICENSE.md"] {
        println!("cargo:rerun-if-changed={input}");
    }
    let intro = "The program in this folder is built from the software listed here, under the licenses that follow.\n\
                 The list covers every optional part of the engine's players, so this program may not contain all of it.";
    // All features: the player may be built with other features than the exporter.
    let own = var("TARGET")?;
    let targets = if targets.is_empty() { &[own.as_str()] } else { targets };
    let notices = of_package(intro, &package.join("Cargo.toml"), targets)?;
    if !notices.unknown.is_empty() {
        println!("cargo:warning=no license text found for {}: exported games lack it", notices.unknown.join(", "));
    }
    let rust = match &notices.rust {
        Some(path) => fs::read(path).map_err(|e| format!("cannot read {}: {e}", path.display()))?,
        None => {
            println!("cargo:warning=this Rust toolchain has no COPYRIGHT-library.html: exported games lack the notices of its standard library");
            Vec::new()
        }
    };
    let write = |name: &str, bytes: &[u8]| fs::write(out.join(name), bytes).map_err(|e| format!("cannot write {name}: {e}"));
    write("LICENSES.txt", notices.text.as_bytes())?;
    write("rust-standard-library.html", &rust)
}

/// The notices for the program of `metadata`, which is `cargo metadata` with its dependencies. `intro` is the first line.
pub fn collect(intro: &str, metadata: &J, toolchain: &Toolchain) -> Result<Notices, String> {
    let mut components = BTreeSet::new();
    // A text many crates share, by its words, is printed once.
    let mut texts: BTreeMap<String, (BTreeSet<String>, String)> = BTreeMap::new();
    let mut unknown = Vec::new();
    for package in linked(metadata)? {
        let field = |key: &str| package[key].as_str().unwrap_or_default();
        let license = field("license");
        let mut found = files_of(package)?;
        // A crate of the game itself that names no license.
        if found.is_empty() && license.is_empty() && package["source"].is_null() {
            continue;
        }
        let name = format!("{} {}", field("name"), field("version"));
        if found.is_empty() {
            let fonts = font_texts(package)?;
            match standard_text(package, !fonts.is_empty()) {
                Some(text) => found.push(text),
                None => unknown.push(name.clone()),
            }
            found.extend(fonts);
        }
        let shown = if license.is_empty() { "see its text below" } else { license };
        let home = match field("source") {
            CRATES_IO => format!("https://crates.io/crates/{}/{}", field("name"), field("version")),
            _ => field("repository").to_string(),
        };
        components.insert(format!("{name} | {shown} | {home}").trim_end_matches([' ', '|']).to_string());
        for text in found {
            let words = text.split_whitespace().collect::<Vec<_>>().join(" ");
            texts.entry(words).or_insert_with(|| (BTreeSet::new(), text)).0.insert(name.clone());
        }
    }
    let rust = Some(toolchain.sysroot.join("share/doc/rust/COPYRIGHT-library.html")).filter(|path| path.is_file());
    let mut out = format!("{intro}\nThe address after a license is where its source code is.\n\n");
    for component in &components {
        out += &format!("{component}\n");
    }
    out += "Rust standard library | MIT OR Apache-2.0 | https://github.com/rust-lang/rust\n";
    if rust.is_some() {
        out += "  its notices are in rust-standard-library.html\n";
    }
    let mut texts: Vec<_> = texts.into_values().collect();
    texts.sort();
    for (users, text) in texts {
        let users = users.into_iter().collect::<Vec<_>>().join(", ");
        out += &format!("\n{}\n{users}\n\n{}\n", "=".repeat(80), text.replace("\r\n", "\n").trim_matches('\n'));
    }
    Ok(Notices { text: out, rust, unknown })
}

/// The packages whose code ends up in the program: normal dependencies, without what only runs in the compiler.
fn linked(metadata: &J) -> Result<Vec<&J>, String> {
    fn by_id(list: &J) -> BTreeMap<&str, &J> {
        list.as_array().into_iter().flatten().filter_map(|item| Some((item["id"].as_str()?, item))).collect()
    }
    let packages = by_id(&metadata["packages"]);
    let nodes = by_id(&metadata["resolve"]["nodes"]);
    let root = metadata["resolve"]["root"].as_str().ok_or_else(|| "cargo metadata names no root package".to_string())?;
    let normal = |id: &str| -> Vec<&str> {
        let dependencies = nodes.get(id).and_then(|node| node["deps"].as_array()).into_iter().flatten();
        dependencies
            .filter(|d| d["dep_kinds"].as_array().is_some_and(|kinds| kinds.iter().any(|k| k["kind"].is_null())))
            .filter_map(|d| d["pkg"].as_str())
            .collect()
    };
    let mut seen = BTreeSet::new();
    let mut open = normal(root);
    while let Some(id) = open.pop() {
        let package = packages.get(id).ok_or_else(|| format!("cargo metadata does not describe {id}"))?;
        let targets = package["targets"].as_array().into_iter().flatten();
        let macros = targets.filter_map(|t| t["kind"].as_array()).flatten().any(|kind| kind == "proc-macro");
        if !macros && seen.insert(id) {
            open.extend(normal(id));
        }
    }
    Ok(seen.into_iter().map(|id| packages[id]).collect())
}

/// The license texts in the folder of a package, or of the workspace a path or git package belongs to.
fn files_of(package: &J) -> Result<Vec<String>, String> {
    let manifest = Path::new(package["manifest_path"].as_str().unwrap_or_default());
    let Some(folder) = manifest.parent() else { return Ok(Vec::new()) };
    let mut paths = license_files(folder)?;
    if let Some(named) = package["license_file"].as_str() {
        paths.insert(folder.join(named));
    }
    let shared = package["source"].as_str().is_none_or(|source| source.starts_with("git+"));
    if paths.is_empty() && shared {
        if let Some(workspace) = folder.ancestors().skip(1).find(|above| above.join("Cargo.toml").is_file()) {
            paths = license_files(workspace)?;
        }
    }
    paths.iter().map(|path| read(path)).collect()
}

/// The texts next to the fonts of a package (`fonts/OFL.txt` in the fonts of egui).
fn font_texts(package: &J) -> Result<Vec<String>, String> {
    let manifest = Path::new(package["manifest_path"].as_str().unwrap_or_default());
    let folder = manifest.with_file_name("fonts");
    if !folder.is_dir() {
        return Ok(Vec::new());
    }
    list(&folder)?.iter().filter(|path| path.extension() == Some(OsStr::new("txt"))).map(|path| read(path)).collect()
}

fn read(path: &Path) -> Result<String, String> {
    fs::read(path).map(|bytes| String::from_utf8_lossy(&bytes).into_owned()).map_err(|e| unreadable(path, e))
}

fn list(folder: &Path) -> Result<Vec<PathBuf>, String> {
    let entries = fs::read_dir(folder).map_err(|e| unreadable(folder, e))?;
    let mut paths = entries.map(|entry| entry.map(|e| e.path()).map_err(|e| unreadable(folder, e))).collect::<Result<Vec<_>, _>>()?;
    paths.sort();
    Ok(paths)
}

/// The files named like a license, and those in a folder named like one (`LICENSES`, `.licenses`).
fn license_files(folder: &Path) -> Result<BTreeSet<PathBuf>, String> {
    let mut found = BTreeSet::new();
    for path in list(folder)? {
        let name = path.file_name().unwrap_or_default().to_string_lossy().to_lowercase();
        let code = path.extension().is_some_and(|e| e == OsStr::new("rs") || e == OsStr::new("toml"));
        if code || !FILE_NAMES.iter().any(|start| name.trim_start_matches('.').starts_with(start)) {
            continue;
        }
        if path.is_dir() {
            found.extend(list(&path)?.into_iter().filter(|path| path.is_file()));
        } else if path.is_file() {
            found.insert(path);
        }
    }
    Ok(found)
}

fn unreadable(path: &Path, e: std::io::Error) -> String {
    format!("cannot read the license in {}: {e}", path.display())
}

/// For a crate published without its license file: the text its `license` field allows us to use.
/// With `fonts` the texts of its font licenses are known.
fn standard_text(package: &J, fonts: bool) -> Option<String> {
    // With AND every part applies, so one text is not enough.
    let parts = package["license"].as_str()?.split(" AND ");
    let mut parts = parts.filter(|part| !(fonts && matches!(*part, "OFL-1.1" | "Ubuntu-font-1.0")));
    let (license, None) = (parts.next()?, parts.next()) else { return None };
    let license = license.strip_prefix('(').and_then(|inner| inner.strip_suffix(')')).unwrap_or(license);
    let choices: Vec<&str> = license.split(['/', ' ']).filter(|word| !word.is_empty() && *word != "OR").collect();
    if choices.iter().any(|word| matches!(*word, "AND" | "WITH") || word.contains(['(', ')'])) {
        return None;
    }
    if choices.contains(&"Apache-2.0") {
        return Some(APACHE.to_string());
    }
    let authors: Vec<&str> = package["authors"].as_array().into_iter().flatten().filter_map(J::as_str).collect();
    let holder = if authors.is_empty() { format!("the authors of {}", package["name"].as_str()?) } else { authors.join(", ") };
    if choices.contains(&"MIT") {
        return Some(format!("MIT License\n\nCopyright (c) {holder}\n\n{MIT}"));
    }
    choices.contains(&"BSL-1.0").then(|| BOOST.to_string())
}

#[cfg(test)]
mod tests {
    use super::*;
    use serde_json::json;

    #[test]
    fn a_missing_text_is_replaced_only_where_the_license_field_allows_it() {
        let text = |license: &str| standard_text(&json!({"name": "a", "license": license, "authors": ["Ann"]}), false);
        for apache in ["MIT OR Apache-2.0", "Apache-2.0/MIT", "Apache-2.0 / MIT", "Apache-2.0"] {
            assert_eq!(text(apache).as_deref(), Some(APACHE), "{apache}");
        }
        assert!(text("MIT").unwrap().starts_with("MIT License\n\nCopyright (c) Ann\n\nPermission is hereby granted"));
        for unclear in ["MPL-2.0", "MIT AND BSD-3-Clause", "Apache-2.0 WITH LLVM-exception", "(MIT OR Apache-2.0) AND Unicode-3.0"] {
            assert_eq!(text(unclear), None, "{unclear}");
        }
        assert_eq!(text("BSL-1.0").as_deref(), Some(BOOST));
        assert_eq!(standard_text(&json!({"name": "a", "license": null}), false), None);
        // The fonts of egui: the texts of the font licenses are next to the fonts.
        let fonts = json!({"name": "a", "license": "(MIT OR Apache-2.0) AND OFL-1.1 AND Ubuntu-font-1.0"});
        assert_eq!(standard_text(&fonts, true).as_deref(), Some(APACHE));
        assert_eq!(standard_text(&fonts, false), None);
    }
}
