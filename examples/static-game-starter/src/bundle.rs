//! Bounded application-owned x86-64 delivery for Linux and Windows, not a general project exporter.
//!
//! The supplied executable must already be trusted. Hashes, executable headers and a
//! self-reported revision detect mix-ups; they do not authenticate arbitrary code.
//! Snapshots detect ordinary source mutation, not hostile concurrent path attacks.
use crate::game_contract::{admit, Starter};
use serde_json::{json, Value};
use sha2::{Digest, Sha256};
use std::{
    collections::BTreeMap,
    fs,
    io::Read,
    path::{Component, Path, PathBuf},
    process::Command,
    time::Duration,
};

#[cfg(target_os = "linux")]
#[path = "bundle/linux.rs"]
mod platform;
#[cfg(windows)]
#[path = "bundle/windows.rs"]
mod platform;
use platform::{
    check_path, output_path, run_bounded, write_new, Snapshot, BINARY, DATA_MODE,
    EXECUTABLE_MODE, LAUNCHER_NAME, REQUIREMENTS,
};
pub use platform::{LAUNCHER, TARGET};

pub const MAX_SCENE_BYTES: u64 = 4 * 1024 * 1024;
pub const MAX_BINARY_BYTES: u64 = 512 * 1024 * 1024;
const MAX_QUERY_BYTES: usize = 1024 * 1024;
const TIMEOUT: Duration = Duration::from_secs(10);

#[derive(Clone, Debug)]
pub struct Options {
    pub runtime: PathBuf,
    pub runtime_sha256: String,
    pub scene: PathBuf,
    pub output: PathBuf,
    /// Expected compile-bound ORR_STATIC_STANDALONE_BUILD_SHA.
    pub source_sha: String,
    /// Explicit caller assertion, not inferred from path or hash.
    pub trusted_runtime: bool,
}

/// Publish exactly one concrete game executable, its admitted initial scene,
/// fixed launcher and deterministic receipt. Never replaces an existing output.
pub fn export<G: Starter>(options: &Options) -> Result<Value, String> {
    export_with::<G>(options, |binary, scene, provenance| {
        let mut command = platform::query_command(binary);
        command.current_dir(binary.parent().ok_or("missing binary parent")?);
        if provenance {
            command.arg("--provenance");
        } else {
            command.arg("--identity").arg("--scene").arg(scene);
        }
        run_bounded(&mut command, TIMEOUT, MAX_QUERY_BYTES)
    })
}

fn export_with<G: Starter>(
    options: &Options,
    mut query: impl FnMut(&Path, &Path, bool) -> Result<Vec<u8>, String>,
) -> Result<Value, String> {
    if !options.trusted_runtime {
        return Err("explicit trusted runtime assertion required".into());
    }
    hex_string(&options.runtime_sha256, 64)?;
    hex_string(&options.source_sha, 40)?;
    let binary = Snapshot::read(&options.runtime, MAX_BINARY_BYTES)?;
    let scene = Snapshot::read(&options.scene, MAX_SCENE_BYTES)?;
    if binary.digest != options.runtime_sha256 {
        return Err("runtime SHA-256 mismatch".into());
    }
    platform::admit_runtime(&binary)?;
    let admitted = admit::<G>(std::str::from_utf8(&scene.bytes).map_err(error)?)?;
    let identity = admitted.identity().clone();
    let output = output_path(&options.output)?;
    for input in [&binary.path, &scene.path] {
        if input.starts_with(&output) || output.starts_with(input) {
            return Err("output overlaps bundle input".into());
        }
    }
    let parent = output.parent().ok_or("output parent missing")?;
    let stage = tempfile::Builder::new()
        .prefix(".orr-static-bundle-")
        .tempdir_in(parent)
        .map_err(error)?;
    fs::create_dir(stage.path().join("bin")).map_err(error)?;
    fs::create_dir(stage.path().join("scene")).map_err(error)?;
    let mut inventory = BTreeMap::new();
    for (path, bytes, mode) in [
        (BINARY, binary.bytes.as_slice(), EXECUTABLE_MODE),
        ("scene/game.scene.yaml", scene.bytes.as_slice(), DATA_MODE),
        (LAUNCHER_NAME, LAUNCHER.as_bytes(), EXECUTABLE_MODE),
    ] {
        write_new(&stage.path().join(path), bytes, mode)?;
        inventory.insert(path.to_owned(), (bytes.len() as u64, hash(bytes), mode));
    }
    let staged_binary = stage.path().join(BINARY);
    let staged_scene = stage.path().join("scene/game.scene.yaml");
    let measured_identity: Value =
        serde_json::from_slice(&query(&staged_binary, &staged_scene, false)?).map_err(error)?;
    if measured_identity != identity {
        return Err("concrete runtime identity or admitted scene mismatch".into());
    }
    let provenance: Value =
        serde_json::from_slice(&query(&staged_binary, &staged_scene, true)?).map_err(error)?;
    if provenance != json!({"source_sha": options.source_sha}) {
        return Err("compile-bound runtime source SHA mismatch".into());
    }
    let scene_descriptor = identity
        .get("schema")
        .filter(|v| v.is_object())
        .ok_or("missing scene descriptor object in runtime identity")?;
    let input_contract = identity
        .get("input_contract")
        .filter(|v| v.is_object())
        .ok_or("missing input contract object in runtime identity")?;
    let mut receipt = json!({
        "schema": 1,
        "target": TARGET,
        "identity": identity,
        "scene_descriptor_sha256": hash(&serde_json::to_vec(scene_descriptor).map_err(error)?),
        "input_contract_sha256": hash(&serde_json::to_vec(input_contract).map_err(error)?),
        "source_sha": options.source_sha,
        "runtime_sha256": binary.digest,
        "runtime_provenance": provenance,
        "trust_boundary": "Executable hash and compile-bound source_sha are mix-up checks, not authentication or source attestation. Exact source-to-executable provenance requires an independent build receipt; supplied executable must already be trusted.",
        "runtime_requirements": REQUIREMENTS,
        "files": inventory.iter().map(|(path,(bytes,sha256,mode))| json!({"path":path,"bytes":bytes,"sha256":sha256,"mode":mode})).collect::<Vec<_>>(),
    });
    if admitted.reachability().is_some() {
        receipt["reachability"] = admitted.reachability_report();
    }
    let receipt_bytes = serde_json::to_vec_pretty(&receipt).map_err(error)?;
    if receipt_bytes.len() > MAX_QUERY_BYTES {
        return Err("receipt exceeds limit".into());
    }
    write_new(&stage.path().join("bundle.json"), &receipt_bytes, DATA_MODE)?;
    inventory.insert(
        "bundle.json".into(),
        (receipt_bytes.len() as u64, hash(&receipt_bytes), DATA_MODE),
    );
    verify_stage(stage.path(), &inventory)?;
    binary.recheck()?;
    scene.recheck()?;
    check_path(parent, true)?;
    platform::publish(stage.path(), &output)?;
    Ok(receipt)
}

fn error(e: impl std::fmt::Display) -> String {
    e.to_string()
}
fn hash(bytes: &[u8]) -> String {
    Sha256::digest(bytes)
        .iter()
        .map(|byte| format!("{byte:02x}"))
        .collect()
}
fn hex_string(text: &str, len: usize) -> Result<(), String> {
    if text.len() != len
        || !text
            .bytes()
            .all(|b| b.is_ascii_digit() || (b'a'..=b'f').contains(&b))
    {
        return Err(format!("expected {len} lowercase hex characters"));
    }
    Ok(())
}
type Inventory = BTreeMap<String, (u64, String, u32)>;
fn verify_stage(root: &Path, expected: &Inventory) -> Result<(), String> {
    check_path(root, true)?;
    let mut actual = BTreeMap::new();
    for entry in fs::read_dir(root).map_err(error)? {
        let entry = entry.map_err(error)?;
        let name = entry
            .file_name()
            .into_string()
            .map_err(|_| "non-UTF8 stage entry")?;
        if name == "bin" || name == "scene" {
            check_path(&entry.path(), true)?;
            for child in fs::read_dir(entry.path()).map_err(error)? {
                let child = child.map_err(error)?;
                let leaf = child
                    .file_name()
                    .into_string()
                    .map_err(|_| "non-UTF8 stage file")?;
                collect(
                    &child.path(),
                    format!("{name}/{leaf}"),
                    expected,
                    &mut actual,
                )?;
            }
        } else {
            collect(&entry.path(), name, expected, &mut actual)?;
        }
    }
    if &actual != expected {
        return Err("staging inventory mismatch".into());
    }
    Ok(())
}
fn collect(
    path: &Path,
    name: String,
    expected: &Inventory,
    actual: &mut Inventory,
) -> Result<(), String> {
    let bound = expected.get(&name).ok_or("unexpected staging entry")?.0;
    let snap = Snapshot::read(path, bound)?;
    let mode = snap.mode();
    actual.insert(
        name,
        (
            snap.bytes.len() as u64,
            snap.digest,
            mode,
        ),
    );
    Ok(())
}
