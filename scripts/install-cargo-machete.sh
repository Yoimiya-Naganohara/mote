#!/usr/bin/env bash
set -euo pipefail

version="0.10.1"
sha256="785d381985140ffa172246d82089adeb7f2eb9c774d961c48f77a4494023afb5"
url="https://github.com/bnjbvr/cargo-machete/releases/download/v${version}/cargo-machete-v${version}-x86_64-unknown-linux-musl.tar.gz"

tmp_dir="$(mktemp -d)"
cleanup() {
  rm -rf "$tmp_dir"
}
trap cleanup EXIT

curl --proto '=https' --tlsv1.2 -fsSL "$url" -o "$tmp_dir/cargo-machete.tar.gz"
printf '%s  %s\n' "$sha256" "$tmp_dir/cargo-machete.tar.gz" | sha256sum -c -
tar -xzf "$tmp_dir/cargo-machete.tar.gz" -C "$tmp_dir"

install_dir="${HOME}/.local/bin"
mkdir -p "$install_dir"
install -m 755 \
  "$tmp_dir/cargo-machete-v${version}-x86_64-unknown-linux-musl/cargo-machete" \
  "$install_dir/cargo-machete"
if [ -n "${GITHUB_PATH:-}" ]; then
  printf '%s\n' "$install_dir" >> "$GITHUB_PATH"
fi
echo "installed cargo-machete v${version} at ${install_dir}/cargo-machete"
