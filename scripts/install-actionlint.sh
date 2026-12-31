#!/usr/bin/env bash
set -euo pipefail

version="1.7.12"
sha256="8aca8db96f1b94770f1b0d72b6dddcb1ebb8123cb3712530b08cc387b349a3d8"
url="https://github.com/rhysd/actionlint/releases/download/v${version}/actionlint_${version}_linux_amd64.tar.gz"

tmp_dir="$(mktemp -d)"
cleanup() {
  rm -rf "$tmp_dir"
}
trap cleanup EXIT

curl --proto '=https' --tlsv1.2 -fsSL "$url" -o "$tmp_dir/actionlint.tar.gz"
printf '%s  %s\n' "$sha256" "$tmp_dir/actionlint.tar.gz" | sha256sum -c -
tar -xzf "$tmp_dir/actionlint.tar.gz" -C "$tmp_dir"

install_dir="${HOME}/.local/bin"
mkdir -p "$install_dir"
install -m 755 "$tmp_dir/actionlint" "$install_dir/actionlint"
if [ -n "${GITHUB_PATH:-}" ]; then
  printf '%s\n' "$install_dir" >> "$GITHUB_PATH"
fi
echo "installed actionlint v${version} at ${install_dir}/actionlint"
