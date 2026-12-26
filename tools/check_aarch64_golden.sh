#!/usr/bin/env sh
# ARM64 determinism check on an x86-64 Linux machine (docs/mobile.md).
#   1. Library builds of the sim crates and orr_games for aarch64-linux-android and aarch64-apple-ios
#      (no NDK, no Xcode, no linker: rlib builds only).
#   2. The tests of the sim crates (they hold their own golden checksums), the physics crates'
#      goldens (2D, 3D, terrain) and the orr_wasm_bench pinned checksums, built for
#      aarch64-unknown-linux-musl with rust-lld and run under qemu-aarch64 (user mode). No NDK needed.
#   3. Only when ANDROID_NDK_BIN is set (the NDK's toolchains/llvm/prebuilt/linux-x86_64/bin): the same
#      golden list as docs/mobile.md, built for aarch64-linux-android (static bionic) and run under qemu.
#
# Needs: rustup target add aarch64-linux-android aarch64-apple-ios aarch64-unknown-linux-musl
#        qemu-aarch64 on PATH (apt install qemu-user), or QEMU_AARCH64=/path/to/qemu-aarch64.
# Env: ONLY_BUILD=1 (step 1 only), ORR_REQUIRE_QEMU=1 (missing qemu or target is a failure, not a skip).
# Exit: 0 all passed, 1 a build or test failed, 2 skipped (no qemu or a target missing).
# Separate target dir (target/aarch64-check) so the host build cache is not touched.
set -eu
cd "$(dirname "$0")/.."

skip() {
  echo "aarch64 check skipped: $1" >&2
  if [ "${ORR_REQUIRE_QEMU:-0}" = "1" ]; then exit 1; fi
  exit 2
}

if command -v rustup >/dev/null 2>&1; then
  installed="$(rustup target list --installed)"
  for t in aarch64-linux-android aarch64-apple-ios aarch64-unknown-linux-musl; do
    echo "$installed" | grep -qx "$t" || skip "rustup target $t not installed"
  done
fi
QEMU="${QEMU_AARCH64:-$(command -v qemu-aarch64 || true)}"
if [ "${ONLY_BUILD:-0}" != "1" ]; then
  [ -n "$QEMU" ] && [ -x "$QEMU" ] || skip "qemu-aarch64 not found (apt install qemu-user, or set QEMU_AARCH64)"
  echo "qemu: $("$QEMU" --version | head -n 1)"
fi

export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-target/aarch64-check}"
LIBS="-p orr_fp -p orr_ecs -p orr_sim -p orr_proto -p orr_session -p orr_testgame -p orr_physics -p orr_physics3d -p orr_terrain_physics3d -p orr_games"

for t in aarch64-linux-android aarch64-apple-ios; do
  echo "== library build ($t)"
  # shellcheck disable=SC2086
  cargo build --release --target "$t" $LIBS --lib || exit 1
done
if [ "${ONLY_BUILD:-0}" = "1" ]; then
  echo "aarch64 library builds passed"
  exit 0
fi

echo "== sim crate tests and goldens (aarch64-unknown-linux-musl under qemu)"
export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_LINKER=rust-lld
export CARGO_TARGET_AARCH64_UNKNOWN_LINUX_MUSL_RUNNER="$QEMU"
cargo test --release --target aarch64-unknown-linux-musl --no-fail-fast \
  -p orr_fp -p orr_ecs -p orr_sim -p orr_session -p orr_physics -p orr_physics3d \
  -p orr_terrain_physics3d -p orr_games -p orr_wasm_bench \
  || exit 1

if [ -n "${ANDROID_NDK_BIN:-}" ]; then
  echo "== goldens (aarch64-linux-android, static bionic under qemu)"
  export CARGO_TARGET_AARCH64_LINUX_ANDROID_LINKER="$ANDROID_NDK_BIN/aarch64-linux-android24-clang"
  export CARGO_TARGET_AARCH64_LINUX_ANDROID_RUNNER="$QEMU"
  export CARGO_TARGET_AARCH64_LINUX_ANDROID_RUSTFLAGS="-C target-feature=+crt-static"
  export CC_aarch64_linux_android="$ANDROID_NDK_BIN/aarch64-linux-android24-clang"
  export AR_aarch64_linux_android="$ANDROID_NDK_BIN/llvm-ar"
  a="cargo test --release --target aarch64-linux-android"
  # --test-threads=1: a static bionic binary under qemu-user can hang with the threaded harness.
  $a -p orr_fp --tests -- --test-threads=1 || exit 1
  $a -p orr_session --test arena -- golden --test-threads=1 || exit 1
  $a -p orr_physics --test physics -- golden --test-threads=1 || exit 1
  $a -p orr_physics3d --test golden -- golden --test-threads=1 || exit 1
  $a -p orr_games --test golden -- --test-threads=1 || exit 1
  $a -p orr_wasm_bench --test checksums -- --test-threads=1 || exit 1
else
  echo "(ANDROID_NDK_BIN not set: bionic test run skipped; musl run above covers the aarch64 code generation)"
fi
echo "aarch64 check passed"
