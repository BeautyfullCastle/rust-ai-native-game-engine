use std::{
    fs::{self, OpenOptions},
    io::Write,
    path::{Component, Path, PathBuf, Prefix},
};

#[path = "pe.rs"]
mod pe;
#[path = "process.rs"]
mod process;
pub(super) use pe::validate_pe;
pub(super) use process::run_bounded;

#[cfg(all(feature = "project-create", feature = "room-project"))]
use crate::windows_project::authoring::export_platform as platform;
#[cfg(not(all(feature = "project-create", feature = "room-project")))]
#[path = "../windows_room/platform.rs"]
mod platform;

const MAX_PATH_BYTES: usize = 4096;
const MAX_PATH_UNITS: usize = 32_760;
const MAX_COMPONENTS: usize = 64;
const MAX_COMPONENT_UNITS: usize = 255;
const MAX_PAYLOAD_BYTES: usize = 512 * 1024 * 1024;

pub(super) fn checked_path(path: &Path, expect_dir: bool) -> Result<PathBuf, String> {
    let text = path.to_str().ok_or("path must be Unicode")?;
    if text.len() > MAX_PATH_BYTES
        || text.contains('\0')
        || text.chars().any(char::is_control)
        || text
            .split(['\\', '/'])
            .any(|part| part == "." || part == "..")
    {
        return Err("path is too long or contains a control/traversal component".into());
    }
    let components: Vec<_> = path.components().collect();
    if components.len() < 3 || components.len() > MAX_COMPONENTS {
        return Err("path must be a bounded absolute Windows disk path".into());
    }
    let prefix = match components.first() {
        Some(Component::Prefix(prefix)) => prefix.kind(),
        _ => return Err("path must use a Windows disk prefix".into()),
    };
    if !matches!(prefix, Prefix::Disk(_) | Prefix::VerbatimDisk(_))
        || !matches!(components.get(1), Some(Component::RootDir))
        || !components[2..]
            .iter()
            .all(|component| matches!(component, Component::Normal(_)))
    {
        return Err("path must be an absolute disk path without traversal".into());
    }
    let mut current = PathBuf::new();
    for (index, component) in components.iter().enumerate() {
        match component {
            Component::Prefix(prefix) => {
                current.push(prefix.as_os_str());
                continue;
            }
            Component::RootDir => current.push(component.as_os_str()),
            Component::Normal(value) => {
                let value = value.to_str().ok_or("path component must be Unicode")?;
                validate_component(value)?;
                current.push(value);
            }
            _ => return Err("path contains a non-portable component".into()),
        }
        let metadata = fs::symlink_metadata(&current).map_err(|error| error.to_string())?;
        if platform::is_directory(&metadata) {
            if index + 1 == components.len() && !expect_dir {
                return Err("path must name a regular file".into());
            }
            continue;
        }
        if index + 1 != components.len() || expect_dir || !platform::is_regular(&metadata) {
            return Err("path must contain only existing non-reparse components".into());
        }
    }
    if !expect_dir {
        drop(platform::open_read(path)?);
    }
    let canonical = fs::canonicalize(path).map_err(|error| error.to_string())?;
    validate_canonical_length(&canonical)?;
    Ok(canonical)
}

pub(super) fn destination(
    output: &Path,
    project_root: &Path,
    runtime: &Path,
) -> Result<PathBuf, String> {
    let project_root = checked_path(project_root, true)?;
    let runtime = checked_path(runtime, false)?;
    let output = platform::destination(output)?;
    if paths_overlap(&output, &project_root) || paths_overlap(&output, &runtime) {
        return Err("output must not overlap the source project or runtime".into());
    }
    Ok(output)
}

pub(super) fn write_payload(stage: &Path, relative: &str, bytes: &[u8]) -> Result<(), String> {
    if bytes.len() > MAX_PAYLOAD_BYTES {
        return Err("payload exceeds the 512 MiB limit".into());
    }
    let components = portable_relative_components(relative)?;
    let stage = checked_path(stage, true)?;
    let mut current = stage.clone();
    for component in &components[..components.len() - 1] {
        current.push(component);
        match fs::create_dir(&current) {
            Ok(()) => {}
            Err(error) if error.kind() == std::io::ErrorKind::AlreadyExists => {
                let metadata = fs::symlink_metadata(&current).map_err(|error| error.to_string())?;
                if !platform::is_directory(&metadata) {
                    return Err("payload parent must be a non-reparse directory".into());
                }
            }
            Err(error) => return Err(error.to_string()),
        }
    }
    current.push(components.last().ok_or("payload path cannot be empty")?);
    let mut file = OpenOptions::new()
        .write(true)
        .create_new(true)
        .open(current)
        .map_err(|error| error.to_string())?;
    file.write_all(bytes).map_err(|error| error.to_string())
}

pub(super) fn publish(stage: &Path, output: &Path) -> Result<(), String> {
    let stage = checked_path(stage, true)?;
    platform::publish(&stage, output)
}

fn validate_component(component: &str) -> Result<(), String> {
    let units = component.encode_utf16().count();
    if component.is_empty()
        || units > MAX_COMPONENT_UNITS
        || component.ends_with(['.', ' '])
        || component.contains(':')
        || component.chars().any(char::is_control)
        || reserved_device_name(component)
    {
        return Err("path contains a reserved or non-portable component".into());
    }
    Ok(())
}

fn reserved_device_name(component: &str) -> bool {
    let stem = component
        .split('.')
        .next()
        .unwrap_or_default()
        .trim_end_matches(['.', ' ']);
    let upper = stem.to_ascii_uppercase();
    matches!(
        upper.as_str(),
        "CON" | "PRN" | "AUX" | "NUL" | "CONIN$" | "CONOUT$" | "CLOCK$"
    ) || ["COM", "LPT"].iter().any(|prefix| {
        let Some(suffix) = upper.strip_prefix(prefix) else {
            return false;
        };
        suffix.chars().count() == 1
            && suffix
                .chars()
                .next()
                .is_some_and(|character| matches!(character, '1'..='9' | '¹' | '²' | '³'))
    })
}

fn validate_canonical_length(path: &Path) -> Result<(), String> {
    let text = path.to_str().ok_or("canonical path must be Unicode")?;
    if text.len() > MAX_PATH_BYTES || text.encode_utf16().count() >= MAX_PATH_UNITS {
        return Err("canonical path exceeds Windows path limits".into());
    }
    Ok(())
}

fn portable_relative_components(relative: &str) -> Result<Vec<&str>, String> {
    if relative.is_empty()
        || relative.len() > MAX_PATH_BYTES
        || relative.starts_with('/')
        || relative.ends_with('/')
        || relative.contains('\\')
        || relative.contains('\0')
        || relative.chars().any(char::is_control)
    {
        return Err("payload path must be a bounded portable relative path".into());
    }
    let components: Vec<_> = relative.split('/').collect();
    if components.len() > MAX_COMPONENTS {
        return Err("payload path has too many components".into());
    }
    for component in &components {
        validate_component(component)?;
    }
    Ok(components)
}

fn paths_overlap(left: &Path, right: &Path) -> bool {
    let left = comparison_path(left);
    let right = comparison_path(right);
    is_within(&left, &right) || is_within(&right, &left)
}

fn comparison_path(path: &Path) -> String {
    path.to_string_lossy()
        .replace('/', "\\")
        .trim_end_matches('\\')
        .to_lowercase()
}

fn is_within(candidate: &str, parent: &str) -> bool {
    candidate == parent
        || candidate
            .strip_prefix(parent)
            .is_some_and(|suffix| suffix.starts_with('\\'))
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::{process::Command, time::Duration};

    fn valid_pe() -> Vec<u8> {
        let mut bytes = vec![0_u8; 0x400];
        bytes[..2].copy_from_slice(b"MZ");
        bytes[0x3c..0x40].copy_from_slice(&0x80_u32.to_le_bytes());
        bytes[0x80..0x84].copy_from_slice(b"PE\0\0");
        let file_header = 0x84;
        bytes[file_header..file_header + 2].copy_from_slice(&0x8664_u16.to_le_bytes());
        bytes[file_header + 2..file_header + 4].copy_from_slice(&1_u16.to_le_bytes());
        bytes[file_header + 16..file_header + 18].copy_from_slice(&0xf0_u16.to_le_bytes());
        bytes[file_header + 18..file_header + 20].copy_from_slice(&0x0002_u16.to_le_bytes());
        let optional = file_header + 20;
        bytes[optional..optional + 2].copy_from_slice(&0x20b_u16.to_le_bytes());
        bytes[optional + 16..optional + 20].copy_from_slice(&0x1000_u32.to_le_bytes());
        bytes[optional + 32..optional + 36].copy_from_slice(&0x1000_u32.to_le_bytes());
        bytes[optional + 36..optional + 40].copy_from_slice(&0x200_u32.to_le_bytes());
        bytes[optional + 56..optional + 60].copy_from_slice(&0x2000_u32.to_le_bytes());
        bytes[optional + 60..optional + 64].copy_from_slice(&0x200_u32.to_le_bytes());
        bytes[optional + 108..optional + 112].copy_from_slice(&16_u32.to_le_bytes());
        let section = optional + 0xf0;
        bytes[section + 8..section + 12].copy_from_slice(&0x100_u32.to_le_bytes());
        bytes[section + 12..section + 16].copy_from_slice(&0x1000_u32.to_le_bytes());
        bytes[section + 16..section + 20].copy_from_slice(&0x200_u32.to_le_bytes());
        bytes[section + 20..section + 24].copy_from_slice(&0x200_u32.to_le_bytes());
        bytes[section + 36..section + 40].copy_from_slice(&0x6000_0020_u32.to_le_bytes());
        bytes
    }

    #[test]
    fn validates_bounded_amd64_pe32_plus_executables() {
        assert!(validate_pe(&valid_pe()).is_ok());
        assert!(validate_pe(b"MZ").is_err());
    }

    #[test]
    fn rejects_dll_wrong_machine_truncation_and_overlapping_sections() {
        let mut dll = valid_pe();
        dll[0x80 + 4 + 18..0x80 + 4 + 20].copy_from_slice(&0x2002_u16.to_le_bytes());
        assert!(validate_pe(&dll).is_err());

        let mut wrong_machine = valid_pe();
        wrong_machine[0x84..0x86].copy_from_slice(&0x14c_u16.to_le_bytes());
        assert!(validate_pe(&wrong_machine).is_err());

        let mut truncated = valid_pe();
        truncated.truncate(0x300);
        assert!(validate_pe(&truncated).is_err());

        let mut overlapping = valid_pe();
        let section = 0x80 + 4 + 20 + 0xf0;
        overlapping[section + 20..section + 24].copy_from_slice(&0x000_u32.to_le_bytes());
        assert!(validate_pe(&overlapping).is_err());
    }

    #[test]
    fn command_timeout_and_output_overflow_are_bounded() {
        use std::time::Instant;

        let started = Instant::now();
        let timeout = run_bounded(
            Command::new("cmd.exe").args(["/C", "ping 127.0.0.1 -n 10 >NUL"]),
            Duration::from_millis(50),
            64,
        );
        assert!(timeout.is_err());
        assert!(started.elapsed() < Duration::from_secs(5));

        let started = Instant::now();
        let overflow = run_bounded(
            Command::new("cmd.exe").args(["/C", "for /L %i in (1,1,10000) do @echo x"]),
            Duration::from_secs(5),
            16,
        );
        assert!(overflow.is_err());
        assert!(started.elapsed() < Duration::from_secs(5));
    }

    #[test]
    fn validates_windows_existing_paths_and_no_clobber_payloads() {
        let temporary = tempfile::tempdir().unwrap();
        let root = temporary.path().canonicalize().unwrap();
        let existing = root.join("runtime.exe");
        fs::write(&existing, b"runtime").unwrap();
        assert_eq!(checked_path(&root, true).unwrap(), root);
        assert_eq!(checked_path(&existing, false).unwrap(), existing);
        assert!(checked_path(&root.join("missing"), true).is_err());
        assert!(checked_path(Path::new(r"\server\share\file"), false).is_err());

        let stage = root.join("stage");
        fs::create_dir(&stage).unwrap();
        write_payload(&stage, "nested/asset.bin", b"payload").unwrap();
        assert_eq!(
            fs::read(stage.join("nested/asset.bin")).unwrap(),
            b"payload"
        );
        assert!(write_payload(&stage, "nested/asset.bin", b"replacement").is_err());
        assert_eq!(
            fs::read(stage.join("nested/asset.bin")).unwrap(),
            b"payload"
        );
        for relative in ["../escape", "NUL/file", "asset:stream", "/rooted"] {
            assert!(write_payload(&stage, relative, b"bad").is_err());
        }
    }
}
