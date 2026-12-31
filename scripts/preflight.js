#!/usr/bin/env node
// Unified local pre-release checks.
// Usage:
//   node scripts/preflight.js                 # full checks + release build + binary version check
//   node scripts/preflight.js --skip-build    # skip release build/binary check
//   node scripts/preflight.js --list          # validate metadata and print planned commands as JSON
const fs = require('node:fs');
const path = require('node:path');
const { spawnSync } = require('node:child_process');

const repo = path.resolve(__dirname, '..');

function usage() {
  console.error(
    [
      'Usage: node scripts/preflight.js [--skip-build] [--list]',
      '',
      'Options:',
      '  --skip-build  Skip cargo build --release --locked and binary --version check',
      '  --list        Validate metadata and print planned commands as JSON',
      '  --help        Show this help',
    ].join('\n'),
  );
  process.exit(2);
}

function parseArgs(argv) {
  const options = { skipBuild: false, list: false };
  for (const arg of argv) {
    if (arg === '--skip-build') options.skipBuild = true;
    else if (arg === '--list') options.list = true;
    else if (arg === '--help' || arg === '-h') usage();
    else usage();
  }
  return options;
}

function readVersion() {
  const cargoToml = fs.readFileSync(path.join(repo, 'Cargo.toml'), 'utf8');
  const match = cargoToml.match(/^version\s*=\s*"([^"]+)"/m);
  if (!match) throw new Error('version not found in Cargo.toml');
  return match[1];
}

function validateMetadata(version) {
  const lock = fs.readFileSync(path.join(repo, 'Cargo.lock'), 'utf8').replace(/\r\n/g, '\n');
  const lockMatch = lock.match(/\[\[package\]\]\s+name = "mote"\s+version = "([^"]+)"/);
  if (!lockMatch || lockMatch[1] !== version) {
    throw new Error(
      `Cargo.lock mote version mismatch: expected ${version}, got ${lockMatch ? lockMatch[1] : 'missing'}`,
    );
  }
  const changelog = fs.readFileSync(path.join(repo, 'CHANGELOG.md'), 'utf8').replace(/\r\n/g, '\n');
  const escaped = version.replace(/[.*+?^${}()|[\]\\]/g, '\\$&');
  if (!new RegExp(`^## ${escaped}(?:\\s|$)`, 'm').test(changelog)) {
    throw new Error(`CHANGELOG.md is missing a section for ${version}`);
  }
}

function planSteps(skipBuild) {
  const node = process.execPath;
  const steps = [
    { label: 'cargo fmt -- --check', command: 'cargo', args: ['fmt', '--', '--check'] },
    {
      label: 'cargo clippy --locked --all-targets -- -D warnings',
      command: 'cargo',
      args: ['clippy', '--locked', '--all-targets', '--', '-D', 'warnings'],
    },
    { label: 'cargo test --locked', command: 'cargo', args: ['test', '--locked'] },
    {
      label: 'node scripts/generate-protocol-types.js --check',
      command: node,
      args: ['scripts/generate-protocol-types.js', '--check'],
    },
    {
      label: 'node tests/workflow-pins.js',
      command: node,
      args: ['tests/workflow-pins.js'],
    },
    {
      label: 'node tests/repo-consistency.js',
      command: node,
      args: ['tests/repo-consistency.js'],
    },
    {
      label: 'node tests/audit-version-drift.js',
      command: node,
      args: ['tests/audit-version-drift.js'],
    },
  ];
  if (!skipBuild) {
    steps.push(
      { label: 'cargo build --release --locked', command: 'cargo', args: ['build', '--release', '--locked'] },
      { label: 'release binary --version', command: null, args: [] },
    );
  }
  return steps;
}

function runStep(step, version) {
  console.log(`\n==> ${step.label}`);
  if (step.command === null) {
    const targetDir = process.env.CARGO_TARGET_DIR || path.join(repo, 'target');
    const binary = path.join(
      targetDir,
      'release',
      process.platform === 'win32' ? 'mote.exe' : 'mote',
    );
    const result = spawnSync(binary, ['--version'], { cwd: repo, encoding: 'utf8' });
    if (result.error) throw new Error(`release binary failed: ${result.error.message}`);
    if (result.status !== 0) {
      throw new Error(`release binary --version exited with ${result.status}`);
    }
    const output = (result.stdout || '').trim();
    if (output !== `mote ${version}`) {
      throw new Error(`release binary --version mismatch: expected mote ${version}, got ${output}`);
    }
    console.log(output);
    return;
  }
  const result = spawnSync(step.command, step.args, { cwd: repo, stdio: 'inherit' });
  if (result.error) throw new Error(`${step.label} failed: ${result.error.message}`);
  if (result.status !== 0) throw new Error(`${step.label} exited with ${result.status}`);
}

function main() {
  const options = parseArgs(process.argv.slice(2));
  const version = readVersion();
  validateMetadata(version);
  const steps = planSteps(options.skipBuild);
  if (options.list) {
    console.log(
      JSON.stringify({
        version,
        commands: steps.map((step) => step.label),
      }),
    );
    return;
  }
  for (const step of steps) {
    runStep(step, version);
  }
  console.log(`\nPREFLIGHT_OK (${version})`);
}

try {
  main();
} catch (error) {
  console.error(error && error.message ? error.message : String(error));
  process.exit(1);
}
