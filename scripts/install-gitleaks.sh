#!/usr/bin/env bash
set -euo pipefail

version="8.30.1"
sha256="551f6fc83ea457d62a0d98237cbad105af8d557003051f41f3e7ca7b3f2470eb"
url="https://github.com/gitleaks/gitleaks/releases/download/v${version}/gitleaks_${version}_linux_x64.tar.gz"

tmp_dir="$(mktemp -d)"
cleanup() {
  rm -rf "$tmp_dir"
}
trap cleanup EXIT

curl --proto '=https' --tlsv1.2 -fsSL "$url" -o "$tmp_dir/gitleaks.tar.gz"
printf '%s  %s\n' "$sha256" "$tmp_dir/gitleaks.tar.gz" | sha256sum -c -
tar -xzf "$tmp_dir/gitleaks.tar.gz" -C "$tmp_dir"

install_dir="${HOME}/.local/bin"
mkdir -p "$install_dir"
install -m 755 "$tmp_dir/gitleaks" "$install_dir/gitleaks"
if [ -n "${GITHUB_PATH:-}" ]; then
  printf '%s\n' "$install_dir" >> "$GITHUB_PATH"
fi
echo "installed gitleaks v${version} at ${install_dir}/gitleaks"
