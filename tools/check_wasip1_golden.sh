#!/usr/bin/env sh
# wasm32-wasip1 determinism check: runs the pinned checksums of crates/orr_wasm_bench/tests/checksums.rs
# and the tests of the sim crates (orr_fp, orr_ecs, orr_sim, orr_session, orr_physics,
# orr_physics3d, orr_terrain_physics3d, orr_games, which hold their own golden checksums) as wasm
# under wasmtime. The browser target has its own check
# (tools/check_wasm_golden.sh); this one covers the WASI target with a test harness.
#
# Needs: rustup target add wasm32-wasip1
#        wasmtime on PATH, in $HOME/.wasmtime/bin, or WASMTIME=/path/to/wasmtime (tested with 25.0.3).
# Env: WASI_SIMD=1 (build with simd128, separate target dir target/wasip1-simd),
#      ONLY_BENCH=1 (only the orr_wasm_bench checksums),
#      ORR_REQUIRE_WASMTIME=1 (missing wasmtime is a failure instead of a skip).
# Exit: 0 all passed, 1 a test failed, 2 skipped (no wasmtime or no wasm32-wasip1 target).
set -eu
cd "$(dirname "$0")/.."

skip() {
  echo "wasip1 check skipped: $1" >&2
  if [ "${ORR_REQUIRE_WASMTIME:-0}" = "1" ]; then exit 1; fi
  exit 2
}

WT="${WASMTIME:-}"
if [ -z "$WT" ]; then
  WT="$(command -v wasmtime || true)"
fi
if [ -z "$WT" ] && [ -x "$HOME/.wasmtime/bin/wasmtime" ]; then
  WT="$HOME/.wasmtime/bin/wasmtime"
fi
[ -n "$WT" ] && [ -x "$WT" ] || skip "wasmtime not found (set WASMTIME or put it on PATH)"
if command -v rustup >/dev/null 2>&1; then
  rustup target list --installed | grep -qx wasm32-wasip1 || skip "rustup target wasm32-wasip1 not installed"
fi
echo "wasmtime: $("$WT" --version)"

export CARGO_TARGET_WASM32_WASIP1_RUNNER="$WT"
if [ "${WASI_SIMD:-0}" = "1" ]; then
  export RUSTFLAGS="${RUSTFLAGS:-} -C target-feature=+simd128"
  export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-target/wasip1-simd}"
fi

echo "== orr_wasm_bench checksums (wasm32-wasip1)"
cargo test -p orr_wasm_bench --release --target wasm32-wasip1 --test checksums || exit 1

if [ "${ONLY_BENCH:-0}" != "1" ]; then
  echo "== sim crate tests (wasm32-wasip1)"
  cargo test --release --target wasm32-wasip1 --no-fail-fast \
    -p orr_fp -p orr_ecs -p orr_sim -p orr_session \
    -p orr_physics -p orr_physics3d -p orr_terrain_physics3d -p orr_games || exit 1
fi
echo "wasip1 check passed"
