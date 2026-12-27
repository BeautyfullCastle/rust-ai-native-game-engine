//! Choosing the license of a dropped `.glb` without typing.

use std::sync::atomic::{AtomicUsize, Ordering};
use std::sync::mpsc::{channel, Sender};
use std::sync::{Arc, Mutex};

use egui::accesskit::Toggled;
use egui_kittest::kittest::NodeT;
use orr_editor::Chooser;

use super::import::{click, drop_outside, finish, packages, review, RED, REVIEWED};
use super::*;

const CHOOSE: &str = "Choose file\u{2026}";
const FIELD: &str = "License file";
const NEEDED: &str = "a text file that is not empty";
const FOLDER: &str = "내 모델 자료 모음";

/// A project whose model sits in a subfolder, with no license yet.
fn fixture() -> (tempfile::TempDir, PathBuf, PathBuf, App<'static>) {
    let dir = tempfile::tempdir().unwrap();
    let (root, scene) = project(dir.path());
    let folder = root.join(FOLDER);
    std::fs::create_dir_all(&folder).unwrap();
    let scenes = Path::new(env!("CARGO_MANIFEST_DIR")).join("../../scenes/view_yard3d");
    std::fs::copy(scenes.join("red.glb"), folder.join(RED)).unwrap();
    let h = open(&scene, std::env::var_os("ORR_DROP_SHOTS").is_some());
    (dir, root, folder, h)
}

fn write(path: &Path) -> PathBuf {
    std::fs::write(path, "Made by the author of this test.").unwrap();
    path.to_path_buf()
}

fn ask(h: &mut App) {
    let at = screen(h, FLOOR);
    drop_on(h, RED, at);
    assert!(says(h, "Import model"), "{}", message(h));
    wait_until_gone(h, "Looking for license files");
}

pub(super) fn wait_until_gone(h: &mut App, text: &str) {
    let end = Instant::now() + Duration::from_secs(10);
    h.step();
    while says(h, text) {
        assert!(Instant::now() < end, "still says {text}");
        std::thread::sleep(Duration::from_millis(5));
        h.step();
    }
    h.run_steps(2);
}

fn reviewed(h: &App) -> bool {
    h.get_by_label(REVIEWED).accesskit_node().toggled() == Some(Toggled::True)
}

fn license(h: &App) -> String {
    let field = h.get_by_role_and_label(Role::TextInput, FIELD);
    field.value().unwrap_or_default()
}

/// A file dialog that answers when the test says so.
fn chooser(h: &mut App) -> (Sender<Option<PathBuf>>, Arc<AtomicUsize>) {
    let (answer, answers) = channel();
    let answers = Mutex::new(answers);
    let calls = Arc::new(AtomicUsize::new(0));
    let counted = calls.clone();
    let choose: Chooser = Arc::new(move |_, _| {
        counted.fetch_add(1, Ordering::SeqCst);
        Ok(answers.lock().unwrap().recv().unwrap_or_default())
    });
    h.state_mut().import_hooks.choose_license = Some(choose);
    (answer, calls)
}

#[test]
fn found_files_are_listed_and_a_click_chooses_one() {
    let (_dir, root, folder, mut h) = fixture();
    let near = write(&folder.join("LICENSE"));
    write(&folder.join("COPYING.md"));
    write(&root.join("LICENSE.txt"));
    ask(&mut h);
    assert_eq!(license(&h), "", "three candidates, none preselected");
    assert!(says(&h, NEEDED) && !reviewed(&h));
    shot(&mut h, "license_candidates.png");

    review(&mut h);
    click(&mut h, "LICENSE.txt");
    assert_eq!(license(&h), root.join("LICENSE.txt").display().to_string());
    assert!(!reviewed(&h), "a new license needs a new acknowledgement");
    review(&mut h);
    click(&mut h, "LICENSE.txt");
    assert!(reviewed(&h), "the same file is not a change");
    click(&mut h, &format!("{FOLDER}{}LICENSE", std::path::MAIN_SEPARATOR));
    assert_eq!(license(&h), near.display().to_string());
    assert!(!reviewed(&h) && !says(&h, NEEDED));
    shot(&mut h, "license_chosen.png");

    review(&mut h);
    h.get_by_role_and_label(Role::TextInput, FIELD).focus();
    h.run_steps(2);
    h.get_by_role_and_label(Role::TextInput, FIELD).type_text("x");
    h.run_steps(2);
    assert!(!reviewed(&h), "typing changes the file too");
    click(&mut h, &format!("{FOLDER}{}LICENSE", std::path::MAIN_SEPARATOR));
    review(&mut h);
    click(&mut h, "Import and place");
    finish(&mut h);
    let names = packages(&root);
    assert_eq!(names.len(), 1, "{}", message(&h));
    // The rescan puts the installed model on top and moves the other rows.
    wait_for_row(&mut h, &format!("{} / model.glb", names[0]));

    // The license of the installed package is offered to the next model.
    ask(&mut h);
    assert!(says(&h, "Package model-"), "{}", message(&h));
}

#[test]
fn one_file_dialog_at_a_time_and_a_late_answer_is_dropped() {
    let (dir, root, _folder, mut h) = fixture();
    let terms = write(&dir.path().join("terms.txt"));
    let (answer, calls) = chooser(&mut h);
    ask(&mut h);
    assert!(says(&h, "No license file was found") && says(&h, NEEDED));
    shot(&mut h, "license_none.png");
    review(&mut h);
    click(&mut h, CHOOSE);
    click(&mut h, CHOOSE);
    assert!(says(&h, "Close the file dialog to go on"));
    // The dialog runs on its own thread, which may start late.
    let end = Instant::now() + Duration::from_secs(10);
    while calls.load(Ordering::SeqCst) == 0 && Instant::now() < end {
        std::thread::sleep(Duration::from_millis(1));
    }
    assert_eq!(calls.load(Ordering::SeqCst), 1);
    answer.send(None).unwrap();
    wait_until_gone(&mut h, "Close the file dialog");
    assert!(license(&h).is_empty() && reviewed(&h), "cancel changes nothing");

    click(&mut h, CHOOSE);
    answer.send(Some(terms.clone())).unwrap();
    wait_until_gone(&mut h, "Close the file dialog");
    assert_eq!(license(&h), terms.display().to_string());
    assert!(!reviewed(&h));

    // The form that asked is closed before the answer comes.
    click(&mut h, CHOOSE);
    click(&mut h, "Cancel");
    ask(&mut h);
    assert!(says(&h, "Close the file dialog to go on"), "still one dialog");
    answer.send(Some(terms)).unwrap();
    wait_until_gone(&mut h, "Close the file dialog");
    assert!(license(&h).is_empty());
    assert_eq!(calls.load(Ordering::SeqCst), 3);
    assert!(untouched(&h) && !root.join("orr.packages.lock.json").exists());
}

#[test]
fn a_text_file_dropped_from_outside_becomes_the_license() {
    let (dir, root, _folder, mut h) = fixture();
    let outside = dir.path().join("받은 파일 모음 (아주 긴 폴더 이름) ".repeat(3).trim_end());
    std::fs::create_dir_all(&outside).unwrap();
    let terms = write(&outside.join("이용 조건 안내문.txt"));
    let plain = write(&outside.join("LICENSE"));
    let other = write(&outside.join("notes.pdf"));
    ask(&mut h);

    for path in [&terms, &plain] {
        review(&mut h);
        drop_outside(&mut h, &[path]);
        assert_eq!(license(&h), path.display().to_string());
        assert!(!reviewed(&h));
    }
    drop_outside(&mut h, &[&terms]);
    review(&mut h);
    drop_outside(&mut h, &[&other]);
    assert!(says(&h, "Drop a .txt, .md or LICENSE file"));
    drop_outside(&mut h, &[&terms, &plain]);
    assert!(says(&h, "Drop one license file at a time"));
    assert_eq!(license(&h), terms.display().to_string());
    assert!(reviewed(&h), "a refused drop changes nothing");

    let dialog = h.get_by_role_and_label(Role::TextInput, FIELD).rect();
    assert!(dialog.width() <= 420.0, "a long path does not widen the dialog");
    shot(&mut h, "license_long_path.png");
    h.set_size(egui::vec2(380.0, 700.0));
    h.run_steps(3);
    let field = h.get_by_role_and_label(Role::TextInput, FIELD).rect();
    assert!(field.min.x >= 0.0 && field.max.x <= 380.0, "{field:?}");
    shot(&mut h, "license_narrow_window.png");
    assert!(untouched(&h) && !root.join("orr.packages.lock.json").exists());
}
