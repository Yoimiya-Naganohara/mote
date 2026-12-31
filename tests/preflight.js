// Integration test for scripts/preflight.js metadata validation and command plan.
const { spawnSync } = require('node:child_process');
const fs = require('node:fs');
const path = require('node:path');

const repo = path.resolve(__dirname, '..');
const script = path.join(repo, 'scripts', 'preflight.js');
const cargoToml = fs.readFileSync(path.join(repo, 'Cargo.toml'), 'utf8');
const version = cargoToml.match(/^version\s*=\s*"([^"]+)"/m)[1];

const result = spawnSync(process.execPath, [script, '--list'], {
  cwd: repo,
  encoding: 'utf8',
});
if (result.status !== 0) {
  throw new Error(`preflight --list failed: ${result.stdout}${result.stderr}`);
}
const plan = JSON.parse(result.stdout.trim());
if (plan.version !== version) {
  throw new Error(`preflight version mismatch: ${plan.version} != ${version}`);
}
const required = [
  'cargo fmt -- --check',
  'cargo clippy --locked --all-targets -- -D warnings',
  'cargo test --locked',
  'node scripts/generate-protocol-types.js --check',
  'node tests/workflow-pins.js',
  'node tests/repo-consistency.js',
  'node tests/audit-version-drift.js',
  'cargo build --release --locked',
  'release binary --version',
];
for (const command of required) {
  if (!plan.commands.includes(command)) {
    throw new Error(`preflight plan is missing: ${command}`);
  }
}
const quick = spawnSync(process.execPath, [script, '--list', '--skip-build'], {
  cwd: repo,
  encoding: 'utf8',
});
if (quick.status !== 0) throw new Error(`preflight --list --skip-build failed: ${quick.stderr}`);
const quickPlan = JSON.parse(quick.stdout.trim());
if (
  quickPlan.commands.includes('cargo build --release --locked') ||
  quickPlan.commands.includes('release binary --version')
) {
  throw new Error('--skip-build plan still contains release build steps');
}

console.log('PREFLIGHT_TEST_OK');
