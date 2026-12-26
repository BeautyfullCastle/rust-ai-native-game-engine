//! Embeds `windows.manifest` into `orr_editor.exe`.

fn main() {
    println!("cargo:rerun-if-changed=windows.manifest");
    let var = |name| std::env::var(name).unwrap_or_default();
    if var("CARGO_CFG_TARGET_OS") == "windows" && var("CARGO_CFG_TARGET_ENV") == "msvc" {
        println!("cargo:rustc-link-arg-bin=orr_editor=/MANIFEST:EMBED");
        println!("cargo:rustc-link-arg-bin=orr_editor=/MANIFESTINPUT:{}/windows.manifest", var("CARGO_MANIFEST_DIR"));
    }
}
