// Integration test for scripts/install-extension.js.
const { execFileSync } = require('node:child_process');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');

const repo = path.resolve(__dirname, '..');
const installer = path.join(repo, 'scripts', 'install-extension.js');
const packageDir = path.join(repo, 'examples', 'packages', 'hello');
const home = fs.mkdtempSync(path.join(os.tmpdir(), 'mote-install-test-'));
const env = { ...process.env, MOTE_HOME: home };

function run(args) {
  const output = execFileSync(process.execPath, [installer, ...args], {
    env,
    encoding: 'utf8',
    stdio: ['ignore', 'pipe', 'pipe'],
  });
  return JSON.parse(output.trim());
}

try {
  const first = run(['install', packageDir]);
  if (!first.ok || !first.changed || first.version !== '1.0.0') {
    throw new Error(`bad install: ${JSON.stringify(first)}`);
  }
  const installedManifest = path.join(first.path, 'hello.tool.json');
  if (!fs.existsSync(installedManifest)) throw new Error('tool manifest not installed');

  const repeat = run(['install', packageDir]);
  if (repeat.changed || repeat.version !== '1.0.0') {
    throw new Error(`repeat install should not change: ${JSON.stringify(repeat)}`);
  }

  const upgradeDir = path.join(home, 'hello-upgrade');
  fs.cpSync(packageDir, upgradeDir, { recursive: true });
  const manifestPath = path.join(upgradeDir, 'mote-package.json');
  const manifest = JSON.parse(fs.readFileSync(manifestPath, 'utf8'));
  manifest.version = '1.1.0';
  fs.writeFileSync(manifestPath, JSON.stringify(manifest, null, 2));
  const upgraded = run(['install', upgradeDir]);
  if (!upgraded.changed || upgraded.previous_version !== '1.0.0' || upgraded.version !== '1.1.0') {
    throw new Error(`upgrade failed: ${JSON.stringify(upgraded)}`);
  }

  const listed = run(['list']);
  if (listed.packages.length !== 1 || listed.packages[0].version !== '1.1.0') {
    throw new Error(`bad list: ${JSON.stringify(listed)}`);
  }
  const removed = run(['remove', 'hello']);
  if (!removed.removed) throw new Error(`remove failed: ${JSON.stringify(removed)}`);
  const after = run(['list']);
  if (after.packages.length !== 0) throw new Error(`not removed: ${JSON.stringify(after)}`);

  const escaped = path.join(home, 'bad-package');
  fs.mkdirSync(escaped, { recursive: true });
  fs.writeFileSync(
    path.join(escaped, 'mote-package.json'),
    JSON.stringify({ name: 'bad', version: '1.0.0', files: ['../outside'] }),
  );
  let rejected = false;
  try {
    run(['install', escaped]);
  } catch {
    rejected = true;
  }
  if (!rejected) throw new Error('path traversal package was not rejected');

  console.log('INSTALL_EXTENSION_OK');
} finally {
  try {
    fs.rmSync(home, { recursive: true, force: true });
  } catch {}
}
