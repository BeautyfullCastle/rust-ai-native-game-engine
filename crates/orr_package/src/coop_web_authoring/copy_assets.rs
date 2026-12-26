//! Non-atomic generated-build copy. Trusted quiescent directories are required.
//! Copies bytes, not source modes/mtime. Unrelated output files are preserved.
use std::{ffi::OsString, path::PathBuf};
#[cfg(target_os = "linux")]
#[path = "copy_assets/linux.rs"]
mod platform;
#[cfg(windows)]
#[path = "copy_assets/windows.rs"]
mod platform;
use platform::copy;
#[cfg(test)]
use platform::{MAX_DEPTH, MAX_FILE};
struct Options {
    source: PathBuf,
    output: PathBuf,
    wasm: Option<PathBuf>,
}
pub(super) fn run_cli(args: impl IntoIterator<Item = OsString>) -> u8 {
    let args: Vec<_> = args.into_iter().take(8).collect();
    if args.len() == 1 && args[0] == "--help" {
        println!("orr_pkg copy-coop-web-assets --source-dir DIR --output DIR [--wasm TRUSTED_COMPILED_FILE]\nNon-atomic bytes-only generated-build overwrite; trusted quiescent directories. Preserves unrelated files and existing game.wasm unless --wasm supplied. Does not compile or execute WASM.");
        return 0;
    }
    let parsed = (|| {
        if !matches!(args.len(), 4 | 6) || args.iter().any(|a| a.as_encoded_bytes().len() > 4096) {
            return Err("expected --source-dir DIR --output DIR [--wasm FILE]".to_owned());
        }
        let (mut source, mut output, mut wasm) = (None, None, None);
        for pair in args.chunks_exact(2) {
            match pair[0].to_str() {
                Some("--source-dir") if source.is_none() => source = Some(PathBuf::from(&pair[1])),
                Some("--output") if output.is_none() => output = Some(PathBuf::from(&pair[1])),
                Some("--wasm") if wasm.is_none() => wasm = Some(PathBuf::from(&pair[1])),
                _ => return Err("unknown or duplicate copy option".into()),
            }
        }
        Ok(Options {
            source: source.ok_or("missing source-dir")?,
            output: output.ok_or("missing output")?,
            wasm,
        })
    })();
    match parsed {
        Err(e) => {
            eprintln!("copy usage: {e}");
            2
        }
        Ok(options) => match copy(options, |_, _| Ok(())) {
            Ok(()) => 0,
            Err(e) => {
                eprintln!("copy failed: {e}");
                1
            }
        },
    }
}
#[cfg(test)]
#[path = "copy_assets_tests.rs"]
mod tests;
