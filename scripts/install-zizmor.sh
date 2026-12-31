#!/usr/bin/env bash
set -euo pipefail

version="1.34.0"
sha256="00033f081cb32597a3b65c1eb127d463fa2ea3a568ff3f0c0a0b7eeb4c0fed50"
url="https://github.com/zizmorcore/zizmor/releases/download/v${version}/zizmor-x86_64-unknown-linux-gnu.tar.gz"

tmp_dir="$(mktemp -d)"
cleanup() {
  rm -rf "$tmp_dir"
}
trap cleanup EXIT

curl --proto '=https' --tlsv1.2 -fsSL "$url" -o "$tmp_dir/zizmor.tar.gz"
printf '%s  %s\n' "$sha256" "$tmp_dir/zizmor.tar.gz" | sha256sum -c -
tar -xzf "$tmp_dir/zizmor.tar.gz" -C "$tmp_dir"

install_dir="${HOME}/.local/bin"
mkdir -p "$install_dir"
install -m 755 "$tmp_dir/zizmor" "$install_dir/zizmor"
if [ -n "${GITHUB_PATH:-}" ]; then
  printf '%s\n' "$install_dir" >> "$GITHUB_PATH"
fi
echo "installed zizmor v${version} at ${install_dir}/zizmor"
