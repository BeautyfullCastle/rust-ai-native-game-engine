//! The Windows transport: real files, junctions, hard links and share-mode locks.
use super::*;
use std::{fs, fs::OpenOptions, os::windows::fs::OpenOptionsExt, path::Path};

/// A directory junction `link` that points to `target`. It needs no special privilege.
fn junction(link: &Path, target: &Path) {
    let output = Command::new("cmd")
        .args(["/C", "mklink", "/J"])
        .arg(link)
        .arg(target)
        .output()
        .unwrap();
    assert!(
        output.status.success(),
        "mklink failed: {}",
        String::from_utf8_lossy(&output.stderr)
    );
}

fn assert_refused(store: &SettingsStore) {
    assert_eq!(store.load().state, LoadState::ReadOnly);
    assert!(matches!(
        store.commit(&mouse()),
        CommitOutcome::NotPublished(_)
    ));
}

#[test]
fn discovery_uses_local_application_data_and_never_the_working_directory() {
    let (root, store) = sandbox();
    let local = root.path().join("local");
    let profile = root.path().join("user");
    let paths =
        SettingsPaths::from_environment_values(Some(local.as_os_str()), Some(profile.as_os_str()))
            .unwrap();
    assert_eq!(paths.directory(), local.join("orrery").join(PROFILE));
    let fallback = SettingsPaths::from_environment_values(
        Some(OsStr::new("relative")),
        Some(profile.as_os_str()),
    )
    .unwrap();
    assert_eq!(
        fallback.directory(),
        profile.join(r"AppData\Local\orrery").join(PROFILE)
    );
    for (data, home) in [(None, None), (Some("relative"), Some(r"\rooted"))] {
        assert!(
            SettingsPaths::from_environment_values(data.map(OsStr::new), home.map(OsStr::new))
                .is_err()
        );
    }
    assert!(!store.paths().directory().exists());
    assert_eq!(fs::read_dir(root.path()).unwrap().count(), 0);
}

#[test]
fn relative_network_stream_and_ambiguous_directories_are_refused() {
    for path in [
        "",
        ".",
        "relative",
        r"C:",
        r"C:\",
        r"C:relative",
        r"\\server\share\settings",
        r"C:\settings\..\other",
        r"C:\settings\stream:name",
        r"C:\settings\trailing.",
        r"C:\settings\trailing ",
        "C:\\settings\\nul\0byte",
    ] {
        assert!(SettingsPaths::from_directory(path).is_err(), "{path:?}");
    }
    assert!(SettingsPaths::from_directory(format!(r"C:\{}", "x".repeat(256))).is_err());
}

#[test]
fn korean_and_spaced_paths_commit_and_reload() {
    let root = tempfile::tempdir().unwrap();
    let directory = root.path().join("설정 폴더 하나").join("조작 설정");
    let store = SettingsStore::new(SettingsPaths::from_directory(&directory).unwrap());
    assert_eq!(store.load().state, LoadState::Missing);
    assert!(!root.path().join("설정 폴더 하나").exists());
    assert_eq!(store.commit(&mouse()), CommitOutcome::Published);
    assert_eq!(store.load().settings, mouse());
    let verbatim = SettingsStore::new(
        SettingsPaths::from_directory(directory.canonicalize().unwrap()).unwrap(),
    );
    assert_eq!(verbatim.load().settings, mouse());
}

#[test]
fn junction_directory_and_junction_ancestor_are_refused() {
    let (root, store) = sandbox();
    let outside = root.path().join("outside");
    fs::create_dir(&outside).unwrap();
    junction(store.paths().directory(), &outside);
    assert_refused(&store);
    let nested = SettingsStore::new(
        SettingsPaths::from_directory(store.paths().directory().join("nested")).unwrap(),
    );
    assert_refused(&nested);
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
    fs::remove_dir(store.paths().directory()).unwrap();
}

#[test]
fn junctions_and_folders_in_place_of_public_files_are_refused() {
    let (root, store) = sandbox();
    let outside = root.path().join("outside");
    fs::create_dir(&outside).unwrap();
    fs::create_dir(store.paths().directory()).unwrap();
    for name in [PRIMARY_NAME, BACKUP_NAME, LOCK_NAME] {
        let target = store.paths().directory().join(name);
        // Earlier refused commits keep the stable lock file.
        if target.exists() {
            fs::remove_file(&target).unwrap();
        }
        junction(&target, &outside);
        assert_refused(&store);
        fs::remove_dir(&target).unwrap();
        fs::create_dir(&target).unwrap();
        assert_refused(&store);
        fs::remove_dir(&target).unwrap();
    }
    assert_eq!(fs::read_dir(&outside).unwrap().count(), 0);
}

#[test]
fn hard_linked_public_files_are_never_read_or_replaced() {
    let (root, store) = sandbox();
    let other = root.path().join("other.json");
    fs::write(&other, bytes(&mouse())).unwrap();
    fs::create_dir(store.paths().directory()).unwrap();
    for name in [PRIMARY_NAME, BACKUP_NAME] {
        let target = store.paths().directory().join(name);
        fs::hard_link(&other, &target).unwrap();
        assert_refused(&store);
        assert_eq!(fs::read(&other).unwrap(), bytes(&mouse()));
        fs::remove_file(&target).unwrap();
    }
}

#[test]
fn held_lock_refuses_load_and_commit_without_blocking_or_writing() {
    let (_root, store) = sandbox();
    assert_eq!(store.commit(&mouse()), CommitOutcome::Published);
    let identity = file_identity(&store.paths().lock());
    let original = files(&store);
    let contender = OpenOptions::new()
        .read(true)
        .write(true)
        .share_mode(0)
        .open(store.paths().lock())
        .unwrap();
    let loaded = store.load();
    assert_eq!(loaded.state, LoadState::ReadOnly);
    assert!(loaded.notice.unwrap().contains("another writer"));
    let CommitOutcome::NotPublished(reason) = store.commit(&PlayerSettingsV1::default()) else {
        panic!("a held lock must refuse the commit");
    };
    assert!(reason.contains("settings are locked"), "{reason}");
    assert_eq!(files(&store), original);
    drop(contender);
    assert_eq!(
        store.commit(&PlayerSettingsV1::default()),
        CommitOutcome::Published
    );
    assert_eq!(file_identity(&store.paths().lock()), identity);
}

#[test]
fn second_writer_during_a_commit_is_refused() {
    let (_root, store) = sandbox();
    let mut during = None;
    let first = platform::commit(store.paths(), &mouse(), |point| {
        if point == "before-publication" {
            during = Some(store.commit(&PlayerSettingsV1::default()));
        }
        Ok(())
    });
    assert_eq!(first, CommitOutcome::Published);
    assert!(matches!(during, Some(CommitOutcome::NotPublished(_))));
    assert_eq!(store.load().settings, mouse());
}

#[test]
fn folder_and_lock_cannot_be_swapped_while_a_commit_holds_them() {
    let (root, store) = sandbox();
    put(&store, &bytes(&PlayerSettingsV1::default()), None);
    let moved = root.path().join("moved");
    let result = platform::commit(store.paths(), &mouse(), |point| {
        if point == "before-publication" {
            assert!(fs::rename(store.paths().directory(), &moved).is_err());
            assert!(fs::remove_file(store.paths().lock()).is_err());
        }
        Ok(())
    });
    assert_eq!(result, CommitOutcome::Published);
    assert_eq!(store.load().settings, mouse());
}
