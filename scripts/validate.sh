#!/usr/bin/env bash
set -euo pipefail
root=$(cd "$(dirname "$(readlink -f "$0")")/.." && pwd)
cd "$root"

usage() {
  echo "usage: scripts/validate.sh [--smoke]" >&2
  exit 2
}

smoke=false
case "$#:${1:-}" in
  0:) ;;
  1:--smoke) smoke=true ;;
  *) usage ;;
esac

case "$(uname -s)" in
  Linux) host=linux backend=aqua-gpu-vulkan ;;
  Darwin) host=macos backend=aqua-gpu-metal ;;
  *)
    echo "validate.sh runs on Linux and macOS; run scripts/validate.ps1 on Windows" >&2
    exit 2
    ;;
esac

export CARGO_BUILD_JOBS="${CARGO_BUILD_JOBS:-2}"
logs="${AQUA_VALIDATE_LOGS:-${TMPDIR:-/tmp}/aqua-validate}"
mkdir -p "$logs"
logs=$(mktemp -d "$logs/run.XXXXXXXX")

pass=0
fail=0
skip=0
last=PASS
report() {
  echo "[$2] $1${3:+ $3}"
  last=$2
  case "$2" in
    PASS) pass=$((pass + 1)) ;;
    FAIL) fail=$((fail + 1)) ;;
    SKIP) skip=$((skip + 1)) ;;
  esac
}

skipped_markers() {
  { grep -oE 'SKIP-[A-Z0-9-]+' "$1" || true; } | sort -u | tr '\n' ' ' | sed 's/ $//'
}

run() {
  local name=$1 log=$2
  shift 2
  if "$@" >"$log" 2>&1; then
    local markers
    markers=$(skipped_markers "$log")
    if [[ -n "$markers" ]]; then
      report "$name" SKIP "(environment missing: $markers; see $log)"
    elif [[ "$name" == "conformance $backend" ]] && ! grep -Eq 'test result: ok\. [1-9][0-9]* passed' "$log"; then
      report "$name" FAIL "(no conformance tests passed; see $log)"
    else
      report "$name" PASS
    fi
  elif grep -qE '^error\[E[0-9]+\]|error: could not compile' "$log"; then
    report "$name" FAIL "(does not compile; see $log)"
  else
    report "$name" FAIL "(see $log)"
  fi
}

metadata="$logs/metadata.json"
cargo metadata --no-deps --format-version 1 >"$metadata"
packages=$(jq -r '.packages[].name' "$metadata" | sort)
backend_tests=$(jq -r --arg backend "$backend" \
  '.packages[] | select(.name == $backend) | .targets[] | select(.kind == ["test"]) | .name' "$metadata" | sort)
grep -qx conformance <<<"$backend_tests" || {
  echo "validate.sh: $backend has no conformance test target" >&2
  exit 1
}

echo "== fmt =="
run "cargo fmt --check" "$logs/fmt.log" cargo fmt --check

echo "== compile every test target =="
run "cargo test --workspace --no-run" "$logs/compile.log" cargo test --workspace --no-run

if [[ "$last" != FAIL ]]; then
  echo "== $backend conformance against the reference rasterizer =="
  run "conformance $backend" "$logs/conformance-$backend.log" \
    cargo test -p "$backend" --test conformance -- --nocapture --test-threads=1

  echo "== package tests =="
  for package in $packages; do
    case "$package" in
      "$backend")
        selection=(--lib)
        while read -r target; do
          [[ "$target" == conformance ]] || selection+=(--test "$target")
        done <<<"$backend_tests"
        run "cargo test -p $package" "$logs/test-$package.log" \
          cargo test -p "$package" "${selection[@]}" -- --nocapture --test-threads=1
        ;;
      aqua-gpu-*)
        run "cargo test -p $package" "$logs/test-$package.log" \
          cargo test -p "$package" -- --nocapture --test-threads=1
        ;;
      *)
        run "cargo test -p $package" "$logs/test-$package.log" \
          cargo test -p "$package" -- --nocapture
        ;;
    esac
  done
else
  report "package tests and conformance" FAIL "(not run: the workspace does not compile; see $logs/compile.log)"
fi

echo "== clippy =="
run "cargo clippy --workspace --all-targets" "$logs/clippy.log" \
  cargo clippy --workspace --all-targets -- -D warnings

case "$host" in
  linux)
    echo "== windows cross-check =="
    if command -v x86_64-w64-mingw32-gcc >/dev/null 2>&1; then
      run "cargo check --target x86_64-pc-windows-gnu" "$logs/windows.log" \
        cargo check --workspace --all-targets --target x86_64-pc-windows-gnu
    else
      report "cargo check --target x86_64-pc-windows-gnu" SKIP "(x86_64-w64-mingw32-gcc is not on PATH)"
    fi
    ;;
  macos)
    echo "== iOS cross-check =="
    if rustup target list --installed | grep -qx aarch64-apple-ios; then
      run "cargo check --target aarch64-apple-ios" "$logs/ios.log" \
        cargo check --workspace --target aarch64-apple-ios
    else
      report "cargo check --target aarch64-apple-ios" SKIP "(rustup target add aarch64-apple-ios)"
    fi
    ;;
esac

echo "== web build and wasm-bindgen tests =="
if ! rustup target list --installed | grep -qx wasm32-unknown-unknown; then
  report "scripts/web-check.sh" SKIP "(rustup target add wasm32-unknown-unknown)"
elif ! command -v "${CARGO_TARGET_WASM32_UNKNOWN_UNKNOWN_RUNNER:-wasm-bindgen-test-runner}" >/dev/null 2>&1; then
  report "scripts/web-check.sh" SKIP "(wasm-bindgen-test-runner is not on PATH)"
else
  run "scripts/web-check.sh" "$logs/web.log" "$root/scripts/web-check.sh"
fi

if [[ "$smoke" == true ]]; then
  echo "== showcase smoke =="
  showcase="${CARGO_TARGET_DIR:-$root/target}/debug/examples/showcase"
  case "$host" in
    linux) launch=(env AQUA_REQUIRE_WAYLAND=1 "$root/tools/wayland-headless.sh" env AQUA_SMOKE_FRAMES=120 timeout 120 "$showcase") ;;
    macos) launch=(env AQUA_SMOKE_FRAMES=120 "$showcase") ;;
  esac
  if cargo build -p aqua --example showcase >"$logs/smoke.log" 2>&1; then
    run "showcase smoke" "$logs/smoke-run.log" "${launch[@]}"
  else
    report "showcase smoke" FAIL "(does not build; see $logs/smoke.log)"
  fi
fi

echo
echo "validate: $pass passed, $fail failed, $skip skipped (logs in $logs)"
[[ "$fail" -eq 0 ]]
