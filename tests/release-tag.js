// Test for scripts/verify-release-tag.js metadata and tag consistency checks.
const { spawnSync } = require('node:child_process');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');

const repo = path.resolve(__dirname, '..');
const script = path.join(repo, 'scripts', 'verify-release-tag.js');
const cargoToml = fs.readFileSync(path.join(repo, 'Cargo.toml'), 'utf8');
const version = cargoToml.match(/^version\s*=\s*"([^"]+)"/m)[1];

function run(scriptPath, args, cwd) {
  return spawnSync(process.execPath, [scriptPath, ...args], {
    cwd,
    env: { ...process.env, GITHUB_REF_NAME: '' },
    encoding: 'utf8',
  });
}

const current = run(script, [`v${version}`], repo);
if (current.status !== 0) {
  throw new Error(`current tag check failed: ${current.stdout}${current.stderr}`);
}
if (!current.stdout.includes(`RELEASE_TAG_OK (v${version})`)) {
  throw new Error(`unexpected current tag output: ${current.stdout}`);
}

const wrongTag = run(script, ['v0.0.0'], repo);
if (wrongTag.status === 0) throw new Error('mismatched tag should fail');
if (!wrongTag.stderr.includes('does not match Cargo.toml')) {
  throw new Error(`unexpected mismatched tag error: ${wrongTag.stderr}`);
}

const missingTag = run(script, [], repo);
if (missingTag.status !== 2) throw new Error('missing tag should exit 2');

const temp = fs.mkdtempSync(path.join(os.tmpdir(), 'mote-tag-test-'));
try {
  fs.mkdirSync(path.join(temp, 'scripts'));
  const tempScript = path.join(temp, 'scripts', 'verify-release-tag.js');
  fs.copyFileSync(script, tempScript);
  fs.writeFileSync(path.join(temp, 'Cargo.toml'), '[package]\nversion = "1.2.3"\n');
  fs.writeFileSync(
    path.join(temp, 'Cargo.lock'),
    'version = 4\n\n[[package]]\nname = "mote"\nversion = "1.2.3"\n',
  );
  fs.writeFileSync(path.join(temp, 'CHANGELOG.md'), '# Changelog\n\n## 1.2.3 — test\n');

  const valid = run(tempScript, ['v1.2.3'], temp);
  if (valid.status !== 0 || !valid.stdout.includes('RELEASE_TAG_OK (v1.2.3)')) {
    throw new Error(`temp valid tag check failed: ${valid.stdout}${valid.stderr}`);
  }

  fs.writeFileSync(
    path.join(temp, 'Cargo.lock'),
    'version = 4\n\n[[package]]\nname = "mote"\nversion = "1.2.4"\n',
  );
  const badLock = run(tempScript, ['v1.2.3'], temp);
  if (badLock.status === 0 || !badLock.stderr.includes('Cargo.lock mote version')) {
    throw new Error(`lock mismatch should fail: ${badLock.stderr}`);
  }
  fs.writeFileSync(
    path.join(temp, 'Cargo.lock'),
    'version = 4\n\n[[package]]\nname = "mote"\nversion = "1.2.3"\n',
  );

  fs.writeFileSync(path.join(temp, 'CHANGELOG.md'), '# Changelog\n\n## 1.2.2 — old\n');
  const badChangelog = run(tempScript, ['v1.2.3'], temp);
  if (badChangelog.status === 0 || !badChangelog.stderr.includes('CHANGELOG.md is missing')) {
    throw new Error(`missing changelog section should fail: ${badChangelog.stderr}`);
  }
} finally {
  fs.rmSync(temp, { recursive: true, force: true });
}

console.log('RELEASE_TAG_TEST_OK');
