#!/usr/bin/env bash
set -euo pipefail
root=$(cd "$(dirname "$(readlink -f "$0")")/.." && pwd)
cd "$root"

browser=false
case "$#:${1:-}" in
  0:)
    for driver in CHROMEDRIVER GECKODRIVER MSEDGEDRIVER SAFARIDRIVER; do
      remote="${driver}_REMOTE"
      if [[ -n "${!driver:-}" || -n "${!remote:-}" ]]; then
        browser=true
        break
      fi
    done
    ;;
  1:--browser) browser=true ;;
  *)
    echo "usage: scripts/web-check.sh [--browser]" >&2
    exit 2
    ;;
esac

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
trap 'unlink "$results"' EXIT

run_wasm_suite() {
  cargo test --locked --target "$target" "$@" 2>&1 | tee "$results"
  if ! grep -Eq 'test result: ok\. [1-9][0-9]* passed' "$results"; then
    echo "web-check: no wasm-bindgen tests passed for $*" >&2
    exit 1
  fi
}

run_wasm_suite -p aqua --features host --test web
if [[ "$browser" == false ]]; then
  cargo check --locked --target "$target" -p aqua --features host,testing --test web-fields
  cargo check --locked --target "$target" -p aqua-gpu-webgpu --test surface --test link --test webgl --test conformance
  echo "SKIP-BROWSER: configure a WebDriver or use scripts/web-check.sh --browser to run the browser tests" >&2
  exit 0
fi

echo "== browser input and rendering =="
run_wasm_suite -p aqua --features host,testing --test web-fields
for suite in surface link webgl conformance; do
  run_wasm_suite -p aqua-gpu-webgpu --test "$suite"
done
