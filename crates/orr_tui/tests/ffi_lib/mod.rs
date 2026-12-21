//! Builds the `orr_ffi` cdylib for the tests that load it (`cargo test` does not build it).
//!
//! The library path comes from cargo's JSON artifact messages, not from this test binary's
//! path: since cargo 1.100 test binaries live in the build directory
//! (`target/<profile>/build/<pkg>/<hash>/out/`), apart from the final libraries.

use std::path::PathBuf;
use std::process::{Command, Stdio};

/// Whether this test binary was built with the release profile (old layout
/// `target/release/deps/<test>`, cargo 1.100 `target/release/build/<pkg>/<hash>/out/<test>`).
fn is_release() -> bool {
    let exe = std::env::current_exe().unwrap();
    exe.ancestors().skip(1).any(|d| d.file_name().is_some_and(|n| n == "release"))
}

/// Always builds (a no-op when current), so a library left by an earlier run never hides a change.
pub fn ensure_lib() -> PathBuf {
    let mut cmd = Command::new(env!("CARGO"));
    cmd.args(["build", "-p", "orr_ffi", "--lib", "--message-format=json-render-diagnostics"]);
    if is_release() {
        cmd.arg("--release");
    }
    let out = cmd.stderr(Stdio::inherit()).output().expect("could not run cargo build -p orr_ffi");
    assert!(out.status.success(), "cargo build -p orr_ffi failed: {}", out.status);
    let file = orr_tui::ffi::lib_file_name();
    let stdout = String::from_utf8_lossy(&out.stdout);
    let lib = stdout
        .lines()
        .filter(|l| l.contains("\"reason\":\"compiler-artifact\"") && l.contains("\"name\":\"orr_ffi\""))
        .filter_map(|l| l.split_once("\"filenames\":[").and_then(|(_, rest)| rest.split_once(']')).map(|(list, _)| list.to_string()))
        .flat_map(|list| list.split(',').map(|q| PathBuf::from(q.trim().trim_matches('"').replace("\\\\", "\\"))).collect::<Vec<_>>())
        .find(|p| p.file_name().is_some_and(|n| n == file))
        .unwrap_or_else(|| panic!("cargo reported no {file} for orr_ffi"));
    assert!(lib.is_file(), "{} was not built", lib.display());
    lib
}
