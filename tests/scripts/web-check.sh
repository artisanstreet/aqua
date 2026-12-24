#!/usr/bin/env bash
set -euo pipefail
root=$(cd "$(dirname "$0")/../.." && pwd)
results=$(mktemp)
trap 'rm -f "$results"' EXIT

unset WASM_BINDGEN_USE_BROWSER WASM_BINDGEN_TEST_ONLY_NODE WASM_BINDGEN_TEST_ONLY_WEB
if WASM_BINDGEN_TEST_ONLY_WEB=1 "$root/scripts/web-check.sh" >"$results" 2>&1 ||
  ! grep -Fq 'web-check: no wasm-bindgen tests passed' "$results"; then
  cat "$results" >&2
  exit 1
fi
"$root/scripts/web-check.sh"
