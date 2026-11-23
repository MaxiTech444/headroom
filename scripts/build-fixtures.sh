#!/usr/bin/env bash
# Build the fixture contracts and refresh contracts/fixtures/wasm/.
#
#   scripts/build-fixtures.sh          build and copy into contracts/fixtures/wasm/
#   scripts/build-fixtures.sh --check  build and fail if the committed WASM differs
#
# Certificates name these exact bytes by SHA-256, so --check is how CI proves
# the committed artifacts are what the sources build to.
set -euo pipefail
cd "$(dirname "$0")/../contracts/fixtures"
stellar contract build --quiet
status=0
for built in target/wasm32v1-none/release/*.wasm; do
  name="$(basename "$built")"
  committed="wasm/$name"
  if [[ "${1:-}" == "--check" ]]; then
    if ! cmp -s "$built" "$committed"; then
      echo "MISMATCH $name: built $(sha256sum "$built" | cut -d' ' -f1), committed $(sha256sum "$committed" 2>/dev/null | cut -d' ' -f1)"
      status=1
    else
      echo "ok       $name $(sha256sum "$built" | cut -d' ' -f1)"
    fi
  else
    cp "$built" "$committed"
    echo "wrote    $committed $(sha256sum "$built" | cut -d' ' -f1)"
  fi
done
exit "$status"
