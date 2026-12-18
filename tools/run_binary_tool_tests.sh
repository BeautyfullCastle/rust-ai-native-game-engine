#!/usr/bin/env bash
# Build the trusted binaries that the removed GitHub Actions workflows used to
# provide, then run the tools/ self-tests that refuse to start without them.
#
#   bash tools/run_binary_tool_tests.sh <new-work-dir-outside-checkout> [package|room|collect|all]
#
# package (default): orr_pkg authoring commands, coop-defense web/offline,
#   audio bank, attack timing, deployment manifest, user-game bootstrap,
#   scene report (12 test files). Needs Node and the wasm32-unknown-unknown
#   target. Fetches the two pinned bootstrap engine commits if missing.
# room: Room controls attachment/export CPU reopen (builds orr_sample bins).
# collect: Collect delivery bundle under Unicode paths. Exports the HEAD commit
#   (git archive) to <work>, builds its examples/collect-delivery-game workspace
#   with ORR_STATIC_STANDALONE_BUILD_SHA=HEAD and runs the test and scene from
#   that copy, so uncommitted edits never count as HEAD evidence.
#
# Binaries go to <work>/target so the checkout's target/release/orr_pkg is not
# replaced (tools/build_coop_defense_web.sh rebuilds it with fewer features).
# ORR_BASELINE_PACKAGE_BIN defaults to the same orr_pkg; set it to a pre-change
# build to make the attack-timing differential meaningful.
set -euo pipefail

REPO=$(cd "$(dirname "$0")/.." && pwd -P)
WORK=${1:?usage: run_binary_tool_tests.sh <new-work-dir-outside-checkout> [package|room|collect|all]}
LANE=${2:-package}
case "$LANE" in package|room|collect|all) ;; *) echo "unknown lane: $LANE" >&2; exit 2 ;; esac
[ ! -e "$WORK" ] || { echo "work dir must not exist yet: $WORK" >&2; exit 2; }
WORK=$(realpath -m "$WORK")
case "$WORK/" in "$REPO"/*) echo "work dir must be outside the checkout" >&2; exit 2 ;; esac
mkdir -p "$WORK"

export PYTHONDONTWRITEBYTECODE=1
export CARGO_TARGET_DIR="$WORK/target"
BIN="$CARGO_TARGET_DIR/release"
failed=()
run() { # name, command...
  local name=$1; shift
  echo "== $name"
  if "$@"; then echo "PASS $name"; else echo "FAIL $name"; failed+=("$name"); fi
}

lane() { [ "$LANE" = all ] || [ "$LANE" = "$1" ]; }

if lane package; then
  command -v node >/dev/null || { echo "node is required" >&2; exit 2; }
  rustup target list --installed | grep -qx wasm32-unknown-unknown \
    || { echo "run: rustup target add wasm32-unknown-unknown" >&2; exit 2; }

  # Web build first: its script rebuilds orr_pkg with coop-web-authoring only.
  bash "$REPO/tools/build_coop_defense_web.sh" "$WORK/coopweb"
  cargo build --locked --release -p orr_package --bin orr_pkg --features \
    coop-native-authoring,bootstrap-authoring,deployment-authoring,audio-authoring,animation-authoring,sprite-authoring
  cargo build --locked --release -p orr_games --example coop_defense_scene_report --features coop-defense-scene
  cargo build --locked --release -p orr_asset_cook --example wav_audio_package

  for pin in user_game_bootstrap_source user_game_action_preview_source; do
    commit=$(python3 -c 'import json,sys;print(json.load(open(sys.argv[1]))["commit"])' "$REPO/tools/$pin.json")
    git -C "$REPO" cat-file -e "$commit^{commit}" 2>/dev/null \
      || git -C "$REPO" fetch -q --depth 1 origin "$commit"
    mkdir -p "$WORK/$pin"
    git -C "$REPO" archive "$commit" | tar -x -C "$WORK/$pin"
  done
  mkdir -p "$WORK/attack-timing-evidence"

  export ORR_PKG_BIN="$BIN/orr_pkg" ORR_RUST_PACKAGE_BIN="$BIN/orr_pkg"
  export ORR_BASELINE_PACKAGE_BIN="${ORR_BASELINE_PACKAGE_BIN:-$BIN/orr_pkg}"
  export ORR_COOP_WEB_BUILD_DIR="$WORK/coopweb" ORR_NODE_BIN="$(command -v node)"
  export ORR_WAV_IMPORTER="$BIN/examples/wav_audio_package"
  export ORR_SCENE_REPORT_BIN="$BIN/examples/coop_defense_scene_report"
  export ORR_ATTACK_TIMING_EVIDENCE_DIR="$WORK/attack-timing-evidence"
  export ORR_BOOTSTRAP_ENGINE_SOURCE="$WORK/user_game_bootstrap_source"
  export ORR_BOOTSTRAP_ACTION_ENGINE_SOURCE="$WORK/user_game_action_preview_source"

  cd "$REPO/tools"
  for t in test_rust_coop_offline test_rust_coop_web_scene test_rust_coop_workflow \
           test_rust_coop_web_animation test_rust_coop_audio_bank test_rust_coop_attack_timing \
           test_create_coop_defense_audio_bank_from_wav test_rust_deployment_manifest \
           test_rust_user_game_bootstrap test_bootstrap_user_game test_coop_defense_scene_report; do
    run "$t" python3 -B -m unittest "$t"
  done
  cd "$REPO"
  run test_deployment_manifest python3 -B -m unittest tools.test_deployment_manifest
fi

if lane room; then
  cargo build --locked --release -p orr_sample --features room-controls-attach,project-create --bins
  run test_attach_room_controls python3 -B "$REPO/tools/test_attach_room_controls.py" --binary-dir "$BIN"
fi

if lane collect; then
  # Build and test an exported copy of the HEAD commit, not the working tree,
  # so uncommitted edits can never be recorded under the HEAD SHA (#613).
  sha=$(git -C "$REPO" rev-parse --verify 'HEAD^{commit}')
  SRC="$WORK/collect-source-$sha"
  mkdir -p "$SRC"
  git -C "$REPO" archive "$sha" | tar -x -C "$SRC"
  if [ -n "$(git -C "$REPO" status --porcelain --untracked-files=normal)" ]; then
    echo "note: working tree differs from HEAD; collect lane uses the committed tree $sha only"
  fi
  ORR_STATIC_STANDALONE_BUILD_SHA=$sha cargo build --locked --release \
    --manifest-path "$SRC/examples/collect-delivery-game/Cargo.toml" \
    --bin collect-delivery-player --bin collect-delivery-bundle
  run test_collect_delivery_unicode_distribution python3 -B \
    "$SRC/tools/test_collect_delivery_unicode_distribution.py" \
    --bundle "$BIN/collect-delivery-bundle" --player "$BIN/collect-delivery-player" \
    --source-sha "$sha" --scene "$SRC/examples/collect-delivery-game/scenes/collect-delivery.scene.yaml" \
    --evidence "$WORK/collect-evidence"
fi

if [ ${#failed[@]} -ne 0 ]; then echo "FAILED: ${failed[*]}"; exit 1; fi
echo "ALL PASSED ($LANE)"
