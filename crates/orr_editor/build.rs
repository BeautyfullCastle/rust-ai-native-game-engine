//! Embeds `windows.manifest` into `orr_editor.exe` and collects the license notices that the mesh game exporters put next
//! to a player (`src/player_notices.rs`).

fn main() {
    println!("cargo:rerun-if-changed=windows.manifest");
    let var = |name| std::env::var(name).unwrap_or_default();
    if var("CARGO_CFG_TARGET_OS") == "windows" && var("CARGO_CFG_TARGET_ENV") == "msvc" {
        println!("cargo:rustc-link-arg-bin=orr_editor=/MANIFEST:EMBED");
        println!("cargo:rustc-link-arg-bin=orr_editor=/MANIFESTINPUT:{}/windows.manifest", var("CARGO_MANIFEST_DIR"));
    }
    #[cfg(any(feature = "mesh-export", feature = "mesh-prop-delivery"))]
    {
        println!("cargo:rerun-if-changed=build.rs");
        // Every editor exports mesh games for Windows and hazard games for both, whatever it runs on itself.
        let players: &[&str] = match cfg!(feature = "mesh-export") {
            true => &["x86_64-pc-windows-msvc", "x86_64-unknown-linux-gnu"],
            false => &["x86_64-unknown-linux-gnu"],
        };
        if let Err(error) = orr_licenses::for_exported_players(players) {
            panic!("cannot collect the license notices for exported mesh games: {error}");
        }
    }
}
