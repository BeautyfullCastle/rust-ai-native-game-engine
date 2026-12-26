use std::fs;
use std::path::Path;
use std::sync::atomic::AtomicBool;

use super::preview::{MAX_FILE_BYTES, MAX_SIDE};
use super::scan::{scan_folder, Limits, LIMITS};
use super::*;

fn write(root: &Path, relative: &str, bytes: &[u8]) {
    let path = root.join(relative);
    fs::create_dir_all(path.parent().unwrap()).unwrap();
    fs::write(path, bytes).unwrap();
}

fn names(listing: &Listing) -> Vec<String> {
    listing
        .assets
        .iter()
        .map(|a| format!("{}:{}", a.folder, a.name))
        .collect()
}

fn scan(root: &Path, limits: Limits) -> Listing {
    scan_folder(root.to_path_buf(), limits, &AtomicBool::new(false)).unwrap()
}

fn write_png(path: &Path, width: u32, height: u32) {
    let mut encoder = png::Encoder::new(fs::File::create(path).unwrap(), width, height);
    encoder.set_color(png::ColorType::Rgb);
    encoder.set_depth(png::BitDepth::Eight);
    let mut writer = encoder.write_header().unwrap();
    writer
        .write_image_data(&vec![200; (width * height * 3) as usize])
        .unwrap();
}

#[test]
fn scan_groups_by_folder_and_skips_build_and_dot_folders() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("게임 프로젝트, 1");
    write(&root, "b.wgsl", b"x");
    write(&root, "A.png", b"x");
    write(&root, "소리 모음/효과 음.wav", b"xy");
    write(&root, "levels/level.yaml", b"# a\nschema: orr.scene/1\n");
    write(&root, "levels/other.yaml", b"kind: 1\n");
    write(&root, "main.rs", b"x");
    for skipped in ["target", ".git", "node_modules", ".cache"] {
        write(&root, &format!("{skipped}/hidden.png"), b"x");
    }
    let listing = scan(&root, LIMITS);
    assert_eq!(
        names(&listing),
        [
            ":A.png",
            ":b.wgsl",
            "levels:level.yaml",
            "levels:other.yaml",
            "소리 모음:효과 음.wav"
        ]
    );
    assert_eq!(listing.assets[2].kind, Kind::Scene);
    assert_eq!(listing.assets[3].kind, Kind::Data);
    assert_eq!(listing.assets[4].bytes, 2);
    assert!(listing.notes().is_empty());
}

#[test]
fn scan_reports_each_limit_it_hits() {
    let dir = tempfile::tempdir().unwrap();
    for name in ["1.png", "2.png", "3.png", "a/b/deep.png"] {
        write(dir.path(), name, b"x");
    }
    let few_files = scan(dir.path(), Limits { files: 2, ..LIMITS });
    assert_eq!(few_files.assets.len(), 2);
    assert!(few_files.file_limit_hit && !few_files.notes().is_empty());
    let shallow = scan(dir.path(), Limits { depth: 1, ..LIMITS });
    assert_eq!(shallow.assets.len(), 3);
    assert!(shallow.depth_limit_hit);
    let few_entries = scan(
        dir.path(),
        Limits {
            entries: 1,
            ..LIMITS
        },
    );
    assert!(few_entries.entry_limit_hit);
    let exact = scan(
        dir.path(),
        Limits {
            files: 4,
            depth: 2,
            ..LIMITS
        },
    );
    assert!(exact.notes().is_empty(), "{:?}", exact.notes());
}

#[cfg(windows)]
fn link_folder(target: &Path, link: &Path) -> bool {
    std::process::Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(link)
        .arg(target)
        .output()
        .is_ok_and(|output| output.status.success())
}

#[cfg(unix)]
fn link_folder(target: &Path, link: &Path) -> bool {
    std::os::unix::fs::symlink(target, link).is_ok()
}

#[test]
fn scan_does_not_follow_a_link_out_of_the_project() {
    let dir = tempfile::tempdir().unwrap();
    let root = dir.path().join("project");
    write(&root, "inside.png", b"x");
    write(dir.path(), "outside/secret.png", b"x");
    if !link_folder(&dir.path().join("outside"), &root.join("escape")) {
        eprintln!("no link could be created here: link case not covered");
        return;
    }
    assert_eq!(names(&scan(&root, LIMITS)), [":inside.png"]);
}

#[test]
fn the_project_manifest_sets_the_root_above_the_scene() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "orr.project.json", b"{}");
    write(dir.path(), "art/tile.png", b"x");
    write(dir.path(), "scenes/a.scene.yaml", b"x");
    let scene = dir.path().join("scenes/a.scene.yaml");
    let listing = scan_project(&scene, &Default::default(), &AtomicBool::new(false)).unwrap();
    assert_eq!(listing.root, dir.path());
    assert_eq!(listing.assets.len(), 3);
}

#[test]
fn a_scene_without_a_manifest_lists_its_own_folder() {
    let dir = tempfile::tempdir().unwrap();
    write(dir.path(), "scenes/a.scene.yaml", b"x");
    write(dir.path(), "elsewhere.png", b"x");
    let scene = dir.path().join("scenes/a.scene.yaml");
    let listing = scan_project(&scene, &Default::default(), &AtomicBool::new(false)).unwrap();
    assert_eq!(names(&listing), [":a.scene.yaml"]);
}

#[test]
fn a_png_is_previewed_at_a_bounded_size() {
    let dir = tempfile::tempdir().unwrap();
    let path = dir.path().join("그림 1.png");
    write_png(&path, 600, 300);
    let preview = load_preview(&path).unwrap();
    assert_eq!(preview.source, [600, 300]);
    assert_eq!(preview.size, [200, 100]);
    assert!(preview.size[0] <= MAX_SIDE);
    assert_eq!(preview.rgba.len(), 200 * 100 * 4);
    assert_eq!(&preview.rgba[..4], [200, 200, 200, 255]);
}

#[test]
fn broken_and_oversized_pngs_give_a_message() {
    let dir = tempfile::tempdir().unwrap();
    let broken = dir.path().join("broken.png");
    fs::write(&broken, b"\x89PNG\r\n\x1a\nnot really").unwrap();
    assert!(load_preview(&broken)
        .unwrap_err()
        .contains("cannot be read"));

    let cut = dir.path().join("cut.png");
    write_png(&cut, 64, 64);
    let bytes = fs::read(&cut).unwrap();
    fs::write(&cut, &bytes[..bytes.len() / 2]).unwrap();
    assert!(load_preview(&cut).is_err());

    let wide = dir.path().join("wide.png");
    let encoder = png::Encoder::new(fs::File::create(&wide).unwrap(), 100_000, 100_000);
    drop(encoder.write_header().unwrap());
    assert!(load_preview(&wide).unwrap_err().contains("pixels"));

    let heavy = dir.path().join("heavy.png");
    fs::File::create(&heavy)
        .unwrap()
        .set_len(MAX_FILE_BYTES + 1)
        .unwrap();
    assert!(load_preview(&heavy).unwrap_err().contains("MiB"));
}

#[cfg(windows)]
#[test]
fn explorer_gets_the_quoted_path_as_its_own_argument() {
    let path = Path::new(r"C:\게임 폴더\a,b.png");
    let command = super::reveal::explorer_command(path);
    assert_eq!(command.get_program(), "explorer.exe");
    let args: Vec<_> = command.get_args().collect();
    assert_eq!(args, ["/select,", "\"C:\\게임 폴더\\a,b.png\""]);
}
