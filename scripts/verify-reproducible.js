#!/usr/bin/env node
// Verify release binary reproducibility by rebuilding in the same target path.
// Usage:
//   node scripts/verify-reproducible.js                # build twice fresh in an isolated path and compare
//   node scripts/verify-reproducible.js --target T     # compare existing build for T with a clean same-path rebuild
const crypto = require('node:crypto');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { spawnSync } = require('node:child_process');

const repo = path.resolve(__dirname, '..');

function usage() {
  console.error(
    [
      'Usage: node scripts/verify-reproducible.js [--target TARGET] [--keep]',
      '',
      'Options:',
      '  --target TARGET  Compare the existing build for TARGET with a clean rebuild',
      '  --keep           Keep temporary build directory in default mode',
      '  --help           Show this help',
    ].join('\n'),
  );
  process.exit(2);
}

function parseArgs(argv) {
  const options = { target: null, keep: false };
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index];
    if (arg === '--keep') options.keep = true;
    else if (arg === '--target') {
      index += 1;
      if (index >= argv.length) usage();
      options.target = argv[index];
    } else if (arg === '--help' || arg === '-h') usage();
    else usage();
  }
  return options;
}

function hostTarget() {
  const result = spawnSync('rustc', ['-vV'], { cwd: repo, encoding: 'utf8' });
  if (result.error) throw new Error(`rustc failed: ${result.error.message}`);
  if (result.status !== 0) throw new Error(`rustc failed: ${result.stderr.trim()}`);
  const match = result.stdout.match(/^host:\s*(\S+)\s*$/m);
  if (!match) throw new Error('rustc host target not found');
  return match[1];
}

function binaryName(target) {
  return target.includes('windows') ? 'mote.exe' : 'mote';
}

function sha256(file) {
  return crypto.createHash('sha256').update(fs.readFileSync(file)).digest('hex');
}

function releaseDir(targetDir, target, host) {
  return path.join(targetDir, ...(target === host ? [] : [target]), 'release');
}

function binaryPath(targetDir, target, host) {
  return path.join(releaseDir(targetDir, target, host), binaryName(target));
}

function build(targetDir, target, host) {
  const args = ['build', '--release', '--locked', '--target-dir', targetDir];
  if (target !== host) args.push('--target', target);
  const result = spawnSync('cargo', args, {
    cwd: repo,
    stdio: 'inherit',
    env: { ...process.env, CARGO_INCREMENTAL: '0' },
  });
  if (result.error) throw new Error(`cargo build failed: ${result.error.message}`);
  if (result.status !== 0) throw new Error(`cargo build exited with ${result.status}`);
  const binary = binaryPath(targetDir, target, host);
  if (!fs.existsSync(binary)) throw new Error(`rebuilt binary missing: ${binary}`);
  return binary;
}

function main() {
  const options = parseArgs(process.argv.slice(2));
  const host = hostTarget();
  const target = options.target || host;
  let tempDir = null;
  try {
    let expectedHash;
    let targetDir;
    let comparison;
    if (options.target) {
      targetDir = process.env.CARGO_TARGET_DIR
        ? path.resolve(process.env.CARGO_TARGET_DIR)
        : path.join(repo, 'target');
      const existing = binaryPath(targetDir, target, host);
      if (!fs.existsSync(existing)) throw new Error(`existing binary not found: ${existing}`);
      expectedHash = sha256(existing);
      fs.rmSync(releaseDir(targetDir, target, host), { recursive: true, force: true });
      comparison = 'existing-build';
    } else {
      tempDir = fs.mkdtempSync(path.join(os.tmpdir(), 'mote-repro-'));
      targetDir = path.join(tempDir, 'target');
      const first = build(targetDir, target, host);
      expectedHash = sha256(first);
      fs.rmSync(releaseDir(targetDir, target, host), { recursive: true, force: true });
      comparison = 'two-rebuilds';
    }
    const rebuilt = build(targetDir, target, host);
    const rebuiltHash = sha256(rebuilt);
    if (rebuiltHash !== expectedHash) {
      throw new Error(
        `reproducible build mismatch for ${target}: expected=${expectedHash}, rebuild=${rebuiltHash}`,
      );
    }
    console.log(
      JSON.stringify({
        ok: true,
        target,
        sha256: rebuiltHash,
        compared: comparison,
      }),
    );
  } finally {
    if (tempDir && !options.keep) {
      fs.rmSync(tempDir, { recursive: true, force: true });
    }
  }
}

try {
  main();
} catch (error) {
  console.error(error && error.message ? error.message : String(error));
  process.exit(1);
}
