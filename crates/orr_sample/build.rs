//! Collects the license notices that the exporters put next to a player (`src/export_licenses.rs`).

fn main() {
    println!("cargo:rerun-if-changed=build.rs");
    #[cfg(feature = "project-export")]
    if let Err(error) = orr_licenses::for_exported_players(&[]) {
        panic!("cannot collect the license notices for exported games: {error}");
    }
}
