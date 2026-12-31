#!/usr/bin/env bash
set -euo pipefail

tag="${1:?usage: smoke-release.sh <tag> [artifact-dir]}"
artifact_dir="${2:-release-artifacts}"
version="${tag#v}"

if [ -z "$version" ]; then
  echo "smoke-release: empty version" >&2
  exit 1
fi
if [ "$(uname -s)" != "Linux" ]; then
  echo "smoke-release: executable smoke test requires a Linux host" >&2
  exit 1
fi

work_dir="$(mktemp -d)"
cleanup() {
  rm -rf "$work_dir"
}
trap cleanup EXIT

require_file() {
  if [ ! -s "$1" ]; then
    echo "smoke-release: missing or empty file: $1" >&2
    exit 1
  fi
}

targets=(
  "x86_64-unknown-linux-gnu"
  "x86_64-pc-windows-msvc"
  "aarch64-apple-darwin"
  "x86_64-apple-darwin"
)

for target in "${targets[@]}"; do
  case "$target" in
    *windows*)
      ext="zip"
      binary_name="mote.exe"
      ;;
    *)
      ext="tar.gz"
      binary_name="mote"
      ;;
  esac
  archive="$artifact_dir/mote-v${version}-${target}.${ext}"
  require_file "$archive"

  extract_dir="$work_dir/$target"
  mkdir -p "$extract_dir"
  if [ "$ext" = "zip" ]; then
    if command -v unzip >/dev/null 2>&1; then
      unzip -q "$archive" -d "$extract_dir"
    else
      python3 -m zipfile -e "$archive" "$extract_dir"
    fi
  else
    tar -xzf "$archive" -C "$extract_dir"
  fi

  base="$extract_dir/mote-v${version}-${target}"
  if [ ! -d "$base" ]; then
    base="$extract_dir"
  fi
  require_file "$base/README.md"
  require_file "$base/LICENSE"
  require_file "$base/CHANGELOG.md"
  require_file "$base/docs/serve-protocol.schema.json"
  require_file "$base/examples/echo.tool.json"

  binary="$base/$binary_name"
  require_file "$binary"
  case "$target" in
    x86_64-unknown-linux-gnu)
      [ -x "$binary" ] || {
        echo "smoke-release: Linux binary is not executable" >&2
        exit 1
      }
      output="$("$binary" --version)"
      if [ "$output" != "mote $version" ]; then
        echo "smoke-release: Linux --version mismatch: $output" >&2
        exit 1
      fi
      echo "smoke (linux): $output"
      ;;
    *windows*)
      magic="$(od -An -tx1 -N2 "$binary" | tr -d ' \n')"
      if [ "$magic" != "4d5a" ]; then
        echo "smoke-release: invalid PE MZ header for $target" >&2
        exit 1
      fi
      pe_offset="$(od -An -tu4 -j 60 -N 4 "$binary" | tr -d ' \n')"
      pe_sig="$(od -An -tx1 -j "$pe_offset" -N 4 "$binary" | tr -d ' \n')"
      if [ "$pe_sig" != "50450000" ]; then
        echo "smoke-release: invalid PE signature for $target" >&2
        exit 1
      fi
      if ! grep -aq "$version" "$binary"; then
        echo "smoke-release: version string missing from $target binary" >&2
        exit 1
      fi
      echo "smoke (windows): PE header + version $version"
      ;;
    *apple-darwin)
      magic="$(od -An -tx1 -N4 "$binary" | tr -d ' \n')"
      case "$magic" in
        cffaedfe | cefaedfe | cafebabe | bebafeca) ;;
        *)
          echo "smoke-release: invalid Mach-O header for $target ($magic)" >&2
          exit 1
          ;;
      esac
      echo "smoke (macos $target): Mach-O header"
      ;;
  esac
done

echo "RELEASE_SMOKE_OK"
