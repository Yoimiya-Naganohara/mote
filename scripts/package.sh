#!/usr/bin/env bash
set -euo pipefail

repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$repo"

version="$(sed -n 's/^version = "\([^"]*\)"/\1/p' Cargo.toml | head -n 1)"
if [ -z "$version" ]; then
  echo "version not found in Cargo.toml" >&2
  exit 1
fi

target_dir="${CARGO_TARGET_DIR:-target}"
host="$(rustc -vV | awk '/^host:/{print $2}')"
target="${MOTE_TARGET:-$host}"
if [ "$target" = "$host" ]; then
  cargo build --release
  bin="$target_dir/release/mote"
else
  cargo build --release --target "$target"
  bin="$target_dir/$target/release/mote"
fi
dist="dist"
stage="$dist/mote-v${version}-${target}"
rm -rf "$stage"
mkdir -p "$stage"
cp "$bin" "$stage/"
cp README.md LICENSE CHANGELOG.md "$stage/"
cp -R examples docs "$stage/"

archive="mote-v${version}-${target}.tar.gz"
rm -f "$archive" "${archive}.sha256" "$dist/$archive" "$dist/${archive}.sha256"
(cd "$dist" && tar -czf "$archive" "$(basename "$stage")")
if command -v sha256sum >/dev/null 2>&1; then
  (cd "$dist" && sha256sum "$archive" > "${archive}.sha256")
elif command -v shasum >/dev/null 2>&1; then
  (cd "$dist" && shasum -a 256 "$archive" > "${archive}.sha256")
fi
rm -rf "$stage"
echo "packaged: $dist/$archive"
