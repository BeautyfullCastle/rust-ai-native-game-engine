//! Collects the license notices that the bundle exporters put next to a player (`src/notices.rs`).

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    // Bundles exist only on Linux x86-64.
    #[cfg(feature = "authored-bundle")]
    {
        let target = |name: &str| std::env::var(format!("CARGO_CFG_TARGET_{name}")).unwrap_or_default();
        if target("OS") == "linux" && target("ARCH") == "x86_64" {
            if let Err(error) = orr_licenses::for_exported_players(&[]) {
                panic!("cannot collect the license notices for navigation bundles: {error}");
            }
        }
    }
}
