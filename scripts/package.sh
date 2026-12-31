#!/usr/bin/env bash
set -euo pipefail

repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
cd "$repo"

version="$(sed -n 's/^version = "\([^"]*\)"/\1/p' Cargo.toml | head -n 1)"
if [ -z "$version" ]; then
  echo "version not found in Cargo.toml" >&2
  exit 1
fi

work_dir="$(mktemp -d)"
keychain_path=""
cleanup() {
  if [ -n "$keychain_path" ]; then
    security delete-keychain "$keychain_path" >/dev/null 2>&1 || true
  fi
  rm -rf "$work_dir"
}
trap cleanup EXIT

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

is_macos_target=false
case "$target" in
  *-apple-darwin) is_macos_target=true ;;
esac
if [ "$is_macos_target" = true ]; then
  if [ -n "${MOTE_MACOS_SIGN_IDENTITY:-}" ]; then
    if [ "$(uname -s)" != "Darwin" ]; then
      echo "error: macOS code signing requires a macOS host" >&2
      exit 1
    fi
    if [ -n "${MOTE_MACOS_CERT_P12_BASE64:-}" ]; then
      if [ -z "${MOTE_MACOS_CERT_PASSWORD:-}" ] || [ -z "${MOTE_MACOS_KEYCHAIN_PASSWORD:-}" ]; then
        echo "error: MOTE_MACOS_CERT_PASSWORD and MOTE_MACOS_KEYCHAIN_PASSWORD are required with MOTE_MACOS_CERT_P12_BASE64" >&2
        exit 1
      fi
      cert_path="$work_dir/cert.p12"
      printf '%s' "$MOTE_MACOS_CERT_P12_BASE64" | openssl base64 -d -A > "$cert_path"
      keychain_path="$work_dir/signing.keychain-db"
      security create-keychain -p "$MOTE_MACOS_KEYCHAIN_PASSWORD" "$keychain_path"
      security set-keychain-settings -lut 21600 "$keychain_path"
      security unlock-keychain -p "$MOTE_MACOS_KEYCHAIN_PASSWORD" "$keychain_path"
      security import "$cert_path" -P "$MOTE_MACOS_CERT_PASSWORD" -A -t cert -f pkcs12 -k "$keychain_path"
      security set-key-partition-list -S apple-tool:,apple:,codesign: -s -k "$MOTE_MACOS_KEYCHAIN_PASSWORD" "$keychain_path" >/dev/null
    fi
    if [ -n "$keychain_path" ]; then
      codesign --force --options runtime --timestamp --keychain "$keychain_path" --sign "$MOTE_MACOS_SIGN_IDENTITY" "$stage/mote"
    else
      codesign --force --options runtime --timestamp --sign "$MOTE_MACOS_SIGN_IDENTITY" "$stage/mote"
    fi
    codesign --verify --strict --verbose=2 "$stage/mote"
    echo "signed (macOS): $stage/mote"
  else
    echo "code signing (macOS): skipped (MOTE_MACOS_SIGN_IDENTITY not set)"
  fi
  if [ -n "${MOTE_MACOS_NOTARY_APPLE_ID:-}" ] || [ -n "${MOTE_MACOS_NOTARY_TEAM_ID:-}" ] || [ -n "${MOTE_MACOS_NOTARY_PASSWORD:-}" ]; then
    if [ -z "${MOTE_MACOS_NOTARY_APPLE_ID:-}" ] || [ -z "${MOTE_MACOS_NOTARY_TEAM_ID:-}" ] || [ -z "${MOTE_MACOS_NOTARY_PASSWORD:-}" ]; then
      echo "error: set MOTE_MACOS_NOTARY_APPLE_ID, MOTE_MACOS_NOTARY_TEAM_ID and MOTE_MACOS_NOTARY_PASSWORD together" >&2
      exit 1
    fi
    if [ -z "${MOTE_MACOS_SIGN_IDENTITY:-}" ]; then
      echo "error: macOS notarization requires MOTE_MACOS_SIGN_IDENTITY" >&2
      exit 1
    fi
    if [ "$(uname -s)" != "Darwin" ]; then
      echo "error: macOS notarization requires a macOS host" >&2
      exit 1
    fi
    notary_zip="$work_dir/notarize.zip"
    (cd "$stage" && ditto -c -k mote "$notary_zip")
    xcrun notarytool submit "$notary_zip" \
      --apple-id "$MOTE_MACOS_NOTARY_APPLE_ID" \
      --team-id "$MOTE_MACOS_NOTARY_TEAM_ID" \
      --password "$MOTE_MACOS_NOTARY_PASSWORD" \
      --wait
    echo "notarized (macOS): $stage/mote"
  fi
fi

archive="mote-v${version}-${target}.tar.gz"
rm -f "$archive" "${archive}.sha256" "$dist/$archive" "$dist/${archive}.sha256"
(cd "$dist" && tar -czf "$archive" "$(basename "$stage")")
if command -v sha256sum >/dev/null 2>&1; then
  (cd "$dist" && sha256sum "$archive" > "${archive}.sha256")
elif command -v shasum >/dev/null 2>&1; then
  (cd "$dist" && shasum -a 256 "$archive" > "${archive}.sha256")
fi
rm -rf "$stage"
if [ "$is_macos_target" = true ]; then
  if [ "$target" = "$host" ] && [ "$(uname -s)" = "Darwin" ]; then
    smoke_dir="$work_dir/macos-smoke"
    mkdir -p "$smoke_dir"
    tar -xzf "$dist/$archive" -C "$smoke_dir"
    smoke_bin="$smoke_dir/$(basename "$stage")/mote"
    if [ ! -x "$smoke_bin" ]; then
      echo "error: macOS smoke test binary missing or not executable: $smoke_bin" >&2
      exit 1
    fi
    smoke_version="$("$smoke_bin" --version)"
    if [ "$smoke_version" != "mote $version" ]; then
      echo "error: macOS smoke test version mismatch: $smoke_version" >&2
      exit 1
    fi
    echo "smoke test (macOS $target): $smoke_version"
  elif [ "$target" != "$host" ]; then
    echo "smoke test (macOS $target): skipped (cross-compiled target)"
  fi
fi
echo "packaged: $dist/$archive"
