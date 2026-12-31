#!/usr/bin/env node
// Verify that a release tag matches Cargo.toml, Cargo.lock and CHANGELOG.md.
// Usage: node scripts/verify-release-tag.js <tag>  (or GITHUB_REF_NAME)
const fs = require('node:fs');
const path = require('node:path');

const repo = path.resolve(__dirname, '..');

function readVersion() {
  const cargoToml = fs.readFileSync(path.join(repo, 'Cargo.toml'), 'utf8');
  const match = cargoToml.match(/^version\s*=\s*"([^"]+)"\s*$/m);
  if (!match) throw new Error('version not found in Cargo.toml');
  return match[1];
}

function readLockVersion() {
  const lock = fs.readFileSync(path.join(repo, 'Cargo.lock'), 'utf8').replace(/\r\n/g, '\n');
  const match = lock.match(/\[\[package\]\]\s+name = "mote"\s+version = "([^"]+)"/);
  if (!match) throw new Error('mote package version not found in Cargo.lock');
  return match[1];
}

function main() {
  const tag = String(process.argv[2] || process.env.GITHUB_REF_NAME || '').trim();
  if (!tag) {
    console.error('Usage: node scripts/verify-release-tag.js <tag>');
    process.exit(2);
  }
  const version = readVersion();
  const expectedTag = `v${version}`;
  if (tag !== expectedTag) {
    throw new Error(`release tag ${tag} does not match Cargo.toml version ${expectedTag}`);
  }
  const lockVersion = readLockVersion();
  if (lockVersion !== version) {
    throw new Error(
      `Cargo.lock mote version ${lockVersion} does not match Cargo.toml version ${version}`,
    );
  }
  const changelog = fs.readFileSync(path.join(repo, 'CHANGELOG.md'), 'utf8').replace(/\r\n/g, '\n');
  const escaped = version.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
  if (!new RegExp(`^## ${escaped}(?:\\s|$)`, 'm').test(changelog)) {
    throw new Error(`CHANGELOG.md is missing a section for ${version}`);
  }
  console.log(`RELEASE_TAG_OK (${tag})`);
}

try {
  main();
} catch (error) {
  console.error(error && error.message ? error.message : String(error));
  process.exit(1);
}
