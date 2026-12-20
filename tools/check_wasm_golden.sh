#!/usr/bin/env sh
# Browser (wasm32-unknown-unknown) determinism check: builds crates/orr_wasm_bench for the browser
# and compares every pinned checksum of crates/orr_wasm_bench/tests/checksums.rs in headless
# Chromium (tools/wasm_golden.cjs). Also runs the same test natively, so both ends are checked
# against one table.
#
# Needs: rustup target add wasm32-unknown-unknown
#        cargo install wasm-bindgen-cli --version <the wasm-bindgen version in Cargo.lock> --locked
#        Node + Playwright with Chromium.
# Env: WASM_PROFILE (cargo profile, default release), WEB_SIMD=1 (build with simd128),
#      ORR_REQUIRE_BROWSER=1 (missing Playwright is a failure instead of a skip).
set -eu
cd "$(dirname "$0")/.."
PROFILE="${WASM_PROFILE:-release}"
WASM_RUSTFLAGS="${RUSTFLAGS:-}"
if [ "${WEB_SIMD:-0}" = "1" ]; then
  WASM_RUSTFLAGS="$WASM_RUSTFLAGS -C target-feature=+simd128"
fi

echo "== native"
cargo test -p orr_wasm_bench --release --test checksums

echo "== wasm32-unknown-unknown (headless Chromium)"
RUSTFLAGS="$WASM_RUSTFLAGS" cargo build -p orr_wasm_bench --profile "$PROFILE" --target wasm32-unknown-unknown --lib
wasm-bindgen --target web --out-dir crates/orr_wasm_bench/web/pkg "target/wasm32-unknown-unknown/$PROFILE/orr_wasm_bench.wasm"
node tools/wasm_golden.cjs
