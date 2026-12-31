#!/usr/bin/env bash
set -euo pipefail

repo="$(cd "$(dirname "${BASH_SOURCE[0]}")/.." && pwd)"
work_dir="$(mktemp -d)"
cleanup() {
  rm -rf "$work_dir"
}
trap cleanup EXIT

rustc "$repo/tests/fixtures/signing-fixture.rs" -o "$work_dir/fixture"

cat > "$work_dir/openssl.cnf" <<'EOF'
[req]
distinguished_name = dn
x509_extensions = v3
prompt = no

[dn]
CN = Mote Test Signing

[v3]
keyUsage = critical, digitalSignature
extendedKeyUsage = critical, codeSigning
basicConstraints = critical, CA:FALSE
EOF

openssl req -x509 -newkey rsa:2048 -nodes \
  -keyout "$work_dir/key.pem" \
  -out "$work_dir/cert.pem" \
  -days 2 \
  -config "$work_dir/openssl.cnf" >/dev/null 2>&1
openssl pkcs12 -export \
  -inkey "$work_dir/key.pem" \
  -in "$work_dir/cert.pem" \
  -out "$work_dir/cert.p12" \
  -passout pass:certpass \
  -name "Mote Test Signing" >/dev/null 2>&1

export MOTE_MACOS_SIGN_IDENTITY="Mote Test Signing"
MOTE_MACOS_CERT_P12_BASE64="$(base64 < "$work_dir/cert.p12" | tr -d '\n')"
export MOTE_MACOS_CERT_P12_BASE64
export MOTE_MACOS_CERT_PASSWORD="certpass"
export MOTE_MACOS_KEYCHAIN_PASSWORD="keychainpass"

bash "$repo/scripts/sign-macos.sh" --no-timestamp "$work_dir/fixture"
codesign --verify --strict "$work_dir/fixture"
echo "signed fixture verified"

cp "$work_dir/fixture" "$work_dir/tampered"
printf 'X' | dd of="$work_dir/tampered" bs=1 seek=16 conv=notrunc 2>/dev/null
if codesign --verify --strict "$work_dir/tampered" >/dev/null 2>&1; then
  echo "error: tampered fixture should fail codesign verify" >&2
  exit 1
fi
echo "tampered fixture rejected"

if MOTE_MACOS_CERT_PASSWORD=wrong-password bash "$repo/scripts/sign-macos.sh" --no-timestamp "$work_dir/fixture" >/dev/null 2>&1; then
  echo "error: wrong cert password should fail" >&2
  exit 1
fi
echo "wrong PFX password rejected"
echo "SIGNING_MACOS_TEST_OK"
