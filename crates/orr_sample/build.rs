//! Collects the license notices that the exporters put next to a player (`src/export_licenses.rs`).
//! An export copies a player that is already built, so the notices have to be made when the exporter is built.

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    #[cfg(feature = "project-export")]
    if let Err(error) = notices() {
        panic!("cannot collect the license notices for exported games: {error}");
    }
}

#[cfg(feature = "project-export")]
fn notices() -> Result<(), String> {
    use std::{env, fs, path::PathBuf};

    let var = |name: &str| env::var(name).map_err(|e| format!("{name}: {e}"));
    let package = PathBuf::from(var("CARGO_MANIFEST_DIR")?);
    let out = PathBuf::from(var("OUT_DIR")?);
    for input in ["Cargo.toml", "../../Cargo.toml", "../../Cargo.lock", "../../LICENSE.md"] {
        println!("cargo:rerun-if-changed={input}");
    }
    let intro = "The program in this folder is built from the software listed here, under the licenses that follow.\n\
                 The list covers every optional part of the engine's players, so this program may not contain all of it.";
    // All features: the player may be built with other features than the exporter.
    let notices = orr_licenses::of_package(intro, &package.join("Cargo.toml"), &var("TARGET")?)?;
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
