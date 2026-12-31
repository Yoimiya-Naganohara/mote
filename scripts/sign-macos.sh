#!/usr/bin/env bash
set -euo pipefail

binary="${1:?usage: sign-macos.sh [--no-timestamp] <binary>}"
no_timestamp=false
if [ "$binary" = "--no-timestamp" ]; then
  no_timestamp=true
  binary="${2:?usage: sign-macos.sh [--no-timestamp] <binary>}"
fi
if [ ! -f "$binary" ]; then
  echo "error: signing target not found: $binary" >&2
  exit 1
fi
identity="${MOTE_MACOS_SIGN_IDENTITY:-}"
if [ -z "$identity" ]; then
  echo "error: MOTE_MACOS_SIGN_IDENTITY is required" >&2
  exit 1
fi
if [ "$(uname -s)" != "Darwin" ]; then
  echo "error: macOS code signing requires a macOS host" >&2
  exit 1
fi

work_dir="$(mktemp -d)"
keychain_path=""
original_keychains=()
cleanup() {
  if [ -n "$keychain_path" ]; then
    if [ "${#original_keychains[@]}" -gt 0 ]; then
      security list-keychains -d user -s "${original_keychains[@]}" >/dev/null 2>&1 || true
    fi
    security delete-keychain "$keychain_path" >/dev/null 2>&1 || true
  fi
  rm -rf "$work_dir"
}
trap cleanup EXIT

if [ -n "${MOTE_MACOS_CERT_P12_BASE64:-}" ]; then
  if [ -z "${MOTE_MACOS_CERT_PASSWORD:-}" ] || [ -z "${MOTE_MACOS_KEYCHAIN_PASSWORD:-}" ]; then
    echo "error: MOTE_MACOS_CERT_PASSWORD and MOTE_MACOS_KEYCHAIN_PASSWORD are required with MOTE_MACOS_CERT_P12_BASE64" >&2
    exit 1
  fi
  while IFS= read -r line; do
    original_keychains+=("$(printf '%s' "$line" | sed -e 's/^[[:space:]]*"//' -e 's/"[[:space:]]*$//')")
  done < <(security list-keychains -d user)
  cert_path="$work_dir/cert.p12"
  printf '%s' "$MOTE_MACOS_CERT_P12_BASE64" | openssl base64 -d -A > "$cert_path"
  keychain_path="$work_dir/signing.keychain-db"
  security create-keychain -p "$MOTE_MACOS_KEYCHAIN_PASSWORD" "$keychain_path"
  security set-keychain-settings -lut 21600 "$keychain_path"
  security unlock-keychain -p "$MOTE_MACOS_KEYCHAIN_PASSWORD" "$keychain_path"
  security import "$cert_path" -P "$MOTE_MACOS_CERT_PASSWORD" -A -t cert -f pkcs12 -k "$keychain_path"
  security set-key-partition-list -S apple-tool:,apple:,codesign: -s -k "$MOTE_MACOS_KEYCHAIN_PASSWORD" "$keychain_path" >/dev/null
  if [ "${#original_keychains[@]}" -gt 0 ]; then
    security list-keychains -d user -s "$keychain_path" "${original_keychains[@]}"
  else
    security list-keychains -d user -s "$keychain_path"
  fi
fi

codesign_args=(--force --options runtime)
if [ "$no_timestamp" = false ]; then
  codesign_args+=(--timestamp)
fi
codesign_args+=(--sign "$identity" "$binary")
codesign "${codesign_args[@]}"
codesign --verify --strict --verbose=2 "$binary"
echo "signed (macOS): $binary"
