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

locked=$(cargo metadata --format-version 1 | jq -r '.packages[] | select(.name == "wasm-bindgen") | .version' | sort -u)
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
cargo check -p aqua --features host --target "$target"
cargo check -p aqua --features host --target "$target" --examples
cargo check -p aqua-gpu-webgpu --target "$target"

echo "== wasm-bindgen tests ($runner $installed) =="
cargo test -p aqua --features host --target "$target" --test web
