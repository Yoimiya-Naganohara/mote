#!/usr/bin/env bash
set -euo pipefail

repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$repo"

if [ -n "$(git tag --points-at HEAD)" ]; then
  baseline="$(git describe --tags --abbrev=0 HEAD^)"
else
  baseline="$(git describe --tags --abbrev=0 HEAD)"
fi

echo "cargo-semver-checks baseline: $baseline"
cargo semver-checks --baseline-rev "$baseline"
