#!/usr/bin/env bash
# Positive-count Room key checkpoint CPU gates (docs/room-key-checkpoint.md).
set -euo pipefail
mode=${1:?usage: check-room-checkpoint.sh contracts}
# Only the CPU contracts were restored from archive/su/room-studio-presentation;
# the archived GPU capture, source-hidden export and syscall gates were not.
case "$mode" in contracts) ;; *) exit 2;; esac
cd "$(dirname "${BASH_SOURCE[0]}")/.."
base=${ORR_CHECKPOINT_EVIDENCE:-target/room-checkpoint-evidence}
mkdir -p "$base"
evidence=$(mktemp -d "$base/$mode.XXXXXXXX")
evidence=$(cd "$evidence" && pwd)
git rev-parse HEAD > "$evidence/source-revision.txt"
run() { local name=$1; shift; timeout --kill-after=30s 40m "$@" 2>&1 | tee "$evidence/$name.log"; }
tests() {
 local name=$1 passed=$2 ignored=$3; shift 3
 run "$name" "$@"
 grep -Eq "^test result: ok\\. ${passed} passed; 0 failed; ${ignored} ignored;" "$evidence/$name.log" || { echo "Missing positive test count for $name" >&2; exit 1; }
}
features=room-checkpoint,project-create,project-export
 tests room-goldens 13 0 cargo test --release --locked -p orr_games --features room-escape --lib room_escape_game::tests::
 tests package-checkpoint 1 0 cargo test --release --locked -p orr_package --lib schema_four
 tests default-off 2 0 cargo test --release --locked -p orr_sample --features room-project --lib room_project::checkpoint_tests::
 tests metadata-only-window-rejected 1 0 cargo test --release --locked -p orr_sample --features room-ui,project-create --lib room_project::checkpoint_tests::metadata_only_admission_preserves_legacy_scene_and_owns_checkpoint -- --exact
 tests store 17 0 cargo test --release --locked -p orr_sample --features "$features" --lib room_checkpoint_store::tests::
 tests host-processes 8 2 cargo test --release --locked -p orr_sample --features "$features" --lib room_app::room_checkpoint_acceptance_tests:: -- --nocapture
 tests semantic-rules 1 0 cargo test --release --locked -p orr_sample --features "$features" --lib room_checkpoint::tests::
 tests admitted-profile 3 0 cargo test --release --locked -p orr_sample --features "$features" --lib room_project::checkpoint_tests::
 tests creator 1 0 cargo test --release --locked -p orr_sample --features "$features" --lib project_create::checkpoint_tests::
 tests editor-widgets 6 0 cargo test --release --locked -p orr_editor --features room-checkpoint,project-create --lib room_checkpoint_panel::tests::
 run strict-clippy cargo clippy --release --locked -p orr_sample -p orr_editor -p orr_package --features orr_sample/room-checkpoint,orr_sample/project-create,orr_sample/project-export,orr_editor/room-checkpoint,orr_editor/project-create --all-targets -- -D warnings
echo "PASS $mode: $evidence"
