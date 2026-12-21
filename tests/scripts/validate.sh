#!/usr/bin/env bash
set -euo pipefail

case "${0##*/}" in
  rustup) exit 0 ;;
  cargo)
    case "$*" in
      "metadata --no-deps --format-version 1")
        printf '{"packages":[{"name":"%s","targets":[{"kind":["test"],"name":"conformance"},{"kind":["test"],"name":"window"}]}]}\n' "$backend"
        if [[ "$scenario" == metadata ]]; then echo 'cargo metadata failed' >&2; exit 1; fi
        ;;
      "test --workspace --no-run")
        if [[ "$scenario" == compile ]]; then echo 'error[E0001]: invalid build' >&2; exit 101; fi
        ;;
      "test -p $backend --test conformance -- --nocapture --test-threads=1")
        case "$scenario" in
          empty) echo 'test result: ok. 0 passed; 0 failed' ;;
          unavailable) echo 'SKIP-NO-ADAPTER' >&2 ;;
          *) echo 'test result: ok. 2 passed; 0 failed' ;;
        esac
        ;;
      "test -p $backend --lib --test window -- --nocapture --test-threads=1") ;;
      "test "*) echo "unexpected test selection: $*" >&2; exit 1 ;;
    esac
    exit 0
    ;;
esac

root=$(cd "$(dirname "$0")/../.." && pwd)
out=$(mktemp -d)
trap 'rm -rf "$out"' EXIT
export AQUA_VALIDATE_LOGS="$out/logs"
mkdir "$AQUA_VALIDATE_LOGS"
touch "$AQUA_VALIDATE_LOGS/previous"
ln -s "$root/tests/scripts/validate.sh" "$out/cargo"
ln -s "$root/tests/scripts/validate.sh" "$out/rustup"
export PATH="$out:$PATH"

check() {
  local expected=$2 marker=$3 status=0
  export scenario=$1
  "${validate[@]}" >"$out/result" 2>&1 || status=$?
  if [[ $status != "$expected" || ! -f "$AQUA_VALIDATE_LOGS/previous" ]] ||
    ! grep -Fq "$marker" "$out/result" || grep -q 'MethodInvocationException' "$out/result"; then
    cat "$out/result" >&2
    echo "$backend $scenario expected exit $expected, received $status" >&2
    exit 1
  fi
}

exercise() {
  check success 0 "[PASS] conformance $backend"
  check unavailable 0 "[SKIP] conformance $backend"
  check empty 1 "[FAIL] conformance $backend"
  check compile 1 "does not compile"
  check metadata 1 "cargo metadata failed"
}

case "$(uname -s)" in
  Linux) export backend=aqua-gpu-vulkan ;;
  Darwin) export backend=aqua-gpu-metal ;;
esac
validate=("$root/scripts/validate.sh")
exercise
if command -v pwsh >/dev/null 2>&1; then
  export backend=aqua-gpu-d3d11
  validate=(pwsh -NoProfile -NonInteractive -File "$root/scripts/validate.ps1")
  exercise
fi
