#!/usr/bin/env bash
set -euo pipefail

version="0.52.0"
sha256="4fc67b86b97db25d0bb8b0b0b90210cdf59289c19af5b2ab75e1f6b6c2afc771"
url="https://github.com/obi1kenobi/cargo-semver-checks/releases/download/v${version}/cargo-semver-checks-x86_64-unknown-linux-musl.tar.gz"

tmp_dir="$(mktemp -d)"
cleanup() {
  rm -rf "$tmp_dir"
}
trap cleanup EXIT

curl --proto '=https' --tlsv1.2 -fsSL "$url" -o "$tmp_dir/cargo-semver-checks.tar.gz"
printf '%s  %s\n' "$sha256" "$tmp_dir/cargo-semver-checks.tar.gz" | sha256sum -c -
tar -xzf "$tmp_dir/cargo-semver-checks.tar.gz" -C "$tmp_dir"

install_dir="${HOME}/.local/bin"
mkdir -p "$install_dir"
install -m 755 "$tmp_dir/cargo-semver-checks" "$install_dir/cargo-semver-checks"
if [ -n "${GITHUB_PATH:-}" ]; then
  printf '%s\n' "$install_dir" >> "$GITHUB_PATH"
fi
echo "installed cargo-semver-checks v${version} at ${install_dir}/cargo-semver-checks"
