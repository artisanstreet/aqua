#!/usr/bin/env bash
set -euo pipefail
root=$(cd "$(dirname "$(readlink -f "$0")")/.." && pwd)
cd "$root"

target=wasm32-unknown-unknown
runner=${CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUNNER:-wasm-bindgen-test-runner}
export CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUNNER="$runner"

if ! rustup target list --installed | grep -qx "$target"; then
  echo "web-check: rustup target add $target" >&2
  exit 1
fi

locked=$(cargo metadata --locked --format-version 1 | jq -r '.packages[] | select(.name == "wasm-bindgen") | .version' | sort -u)
if ! command -v "$runner" >/dev/null 2>&1; then
  echo "web-check: $runner is not on PATH; cargo install wasm-bindgen-cli --version $locked --locked" >&2
  exit 1
fi
installed=$("$runner" --version | awk '{print $2}')
if [[ "$installed" != "$locked" ]]; then
  echo "web-check: $runner is $installed but Cargo.lock pins wasm-bindgen $locked; cargo install wasm-bindgen-cli --version $locked --locked" >&2
  exit 1
fi

echo "== browser build =="
cargo check --locked -p aqua --features host --target "$target"
cargo check --locked -p aqua --features host --target "$target" --examples
cargo check --locked -p aqua-gpu-webgpu --target "$target"

echo "== wasm-bindgen tests ($runner $installed) =="
results=$(mktemp)
trap 'rm -f "$results"' EXIT
cargo test --locked -p aqua --features host --target "$target" --test web 2>&1 | tee "$results"
if ! grep -Eq 'test result: ok\. [1-9][0-9]* passed' "$results"; then
  echo "web-check: no wasm-bindgen tests passed" >&2
  exit 1
fi
