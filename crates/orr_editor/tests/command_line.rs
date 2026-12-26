//! The editor binary as another program's child: answers on the pipes, exit codes, and no start that waits.
#![allow(clippy::disallowed_types)]

use std::process::{Command, Output, Stdio};
use std::time::{Duration, Instant};

/// Runs with pipes and kills after a minute: a message box or a window would wait for someone.
fn run(args: &[&str]) -> Output {
    let mut child = Command::new(env!("CARGO_BIN_EXE_orr_editor"))
        .args(args)
        .stdin(Stdio::null())
        .stdout(Stdio::piped())
        .stderr(Stdio::piped())
        .spawn()
        .unwrap();
    let deadline = Instant::now() + Duration::from_secs(60);
    while child.try_wait().unwrap().is_none() {
        if Instant::now() > deadline {
            child.kill().unwrap();
            panic!("orr_editor {args:?} did not end");
        }
        std::thread::sleep(Duration::from_millis(20));
    }
    child.wait_with_output().unwrap()
}

fn stderr(output: &Output) -> String {
    String::from_utf8_lossy(&output.stderr).into_owned()
}

#[test]
fn help_comes_through_a_pipe_with_exit_code_zero() {
    let output = run(&["--help"]);
    assert_eq!(output.status.code(), Some(0));
    assert!(stderr(&output).contains(orr_editor::cli::USAGE), "{}", stderr(&output));
}

#[test]
fn an_unknown_option_exits_with_two_and_says_which() {
    let output = run(&["--no-such-option"]);
    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("unknown argument '--no-such-option'"), "{}", stderr(&output));
}

#[test]
fn a_missing_scene_file_exits_with_two_and_names_it() {
    let dir = tempfile::tempdir().unwrap();
    let scene = dir.path().join("missing.scene.yaml");
    let output = run(&["--scene", scene.to_str().unwrap()]);
    assert_eq!(output.status.code(), Some(2));
    assert!(stderr(&output).contains("missing.scene.yaml"), "{}", stderr(&output));
}
