#!/usr/bin/env bash
# Compile and test the default-off Linux authoring features. The workspace CI job
# builds default features only, so a break in a `linux.rs` module does not show there.
set -euo pipefail
cd "$(dirname "${BASH_SOURCE[0]}")/.."
if [[ "$(uname -s)" != Linux ]]; then
  echo 'Linux is required for this check.' >&2
  exit 2
fi
package_features=(
  model-authoring animation-authoring sprite-authoring audio-authoring
  coop-web-authoring coop-native-authoring bootstrap-authoring deployment-authoring
)
# Each feature alone: a module that only another feature enables must not be needed.
for feature in "${package_features[@]}"; do
  echo "== orr_package --features $feature"
  cargo clippy --locked --no-deps -p orr_package --all-targets --features "$feature" -- -D warnings
done
# This example has its own workspace and lock file; engine dependency changes leave it stale.
echo '== collect-delivery-game lock file'
cargo metadata --locked --format-version 1 --manifest-path examples/collect-delivery-game/Cargo.toml >/dev/null
echo '== orr_static_starter bundle'
cargo clippy --locked --no-deps -p orr_static_starter --no-default-features --features bundle --lib --bins -- -D warnings
cargo clippy --locked --no-deps -p orr_static_starter --no-default-features --features bundle,standalone --all-targets -- -D warnings
all=$(IFS=,; echo "${package_features[*]}")
cargo test --locked -p orr_package --no-fail-fast --features "$all"
cargo test --locked -p orr_static_starter --no-default-features --features bundle,standalone --no-fail-fast
echo 'Linux authoring features: passed'
