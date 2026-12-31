// Integration test for scripts/verify-release.js with synthetic release artifacts.
const { spawnSync } = require('node:child_process');
const crypto = require('node:crypto');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');

const repo = path.resolve(__dirname, '..');
const verifier = path.join(repo, 'scripts', 'verify-release.js');
const version = '9.9.9';
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'mote-verify-release-test-'));
const artifactsDir = path.join(tmp, 'artifacts');
const stagesDir = path.join(tmp, 'stages');
fs.mkdirSync(artifactsDir, { recursive: true });
fs.mkdirSync(stagesDir, { recursive: true });

function assert(condition, message) {
  if (!condition) throw new Error(message);
}

function writeFile(file, content, mode) {
  fs.mkdirSync(path.dirname(file), { recursive: true });
  fs.writeFileSync(file, content);
  if (mode !== undefined) fs.chmodSync(file, mode);
}

function makeStage(folderName, binaryName, binaryContent) {
  const base = path.join(stagesDir, folderName);
  writeFile(path.join(base, 'README.md'), '# mote\n');
  writeFile(path.join(base, 'LICENSE'), 'MIT\n');
  writeFile(path.join(base, 'CHANGELOG.md'), '# changelog\n');
  writeFile(path.join(base, 'docs', 'serve-protocol.schema.json'), '{"$schema":"https://json-schema.org/draft/2020-12/schema"}\n');
  writeFile(path.join(base, 'examples', 'echo.tool.json'), '{"name":"echo"}\n');
  writeFile(path.join(base, binaryName), binaryContent, 0o755);
  return base;
}

function run(command, args, options = {}) {
  const result = spawnSync(command, args, { encoding: 'utf8', ...options });
  if (result.error) throw result.error;
  if (result.status !== 0) {
    throw new Error(`${command} failed: ${result.stderr || result.stdout}`);
  }
  return result;
}

function makeTarGz(target, binaryContent) {
  const folder = `mote-v${version}-${target}`;
  makeStage(folder, 'mote', binaryContent);
  const archive = path.join(artifactsDir, `${folder}.tar.gz`);
  run('tar', ['-czf', archive, '-C', stagesDir, folder]);
  return archive;
}

function makeZip(archive, stageBase) {
  if (process.platform === 'win32') {
    const quote = (value) => `'${String(value).replace(/'/g, "''")}'`;
    run('powershell.exe', [
      '-NoProfile',
      '-NonInteractive',
      '-Command',
      `Compress-Archive -Path ${quote(path.join(stageBase, '*'))} -DestinationPath ${quote(archive)} -Force`,
    ]);
    return;
  }
  const script = [
    'import os, sys, zipfile',
    'root = sys.argv[2]',
    "with zipfile.ZipFile(sys.argv[1], 'w', zipfile.ZIP_DEFLATED) as z:",
    '    for base, _, files in os.walk(root):',
    '        for name in files:',
    '            full = os.path.join(base, name)',
    "            z.write(full, os.path.relpath(full, root))",
  ].join('\n');
  run('python3', ['-c', script, archive, stageBase]);
}

function sha256File(file) {
  return crypto.createHash('sha256').update(fs.readFileSync(file)).digest('hex');
}

try {
  const linuxBinary =
    process.platform === 'linux'
      ? Buffer.from(`#!/bin/sh\necho "mote ${version}"\n`)
      : Buffer.from([0x7f, 0x45, 0x4c, 0x46, 0x02, 0x01, 0x01, 0x00]);
  const machoBinary = Buffer.concat([
    Buffer.from([0xcf, 0xfa, 0xed, 0xfe]),
    Buffer.alloc(32),
  ]);
  const windowsBinary = Buffer.alloc(256);
  windowsBinary.write('MZ', 0, 'ascii');
  windowsBinary.writeUInt32LE(128, 60);
  windowsBinary.write('PE\0\0', 128, 'latin1');
  windowsBinary.write(version, 140, 'ascii');

  const expectedNames = [];
  expectedNames.push(path.basename(makeTarGz('x86_64-unknown-linux-gnu', linuxBinary)));
  expectedNames.push(path.basename(makeTarGz('aarch64-apple-darwin', machoBinary)));
  expectedNames.push(path.basename(makeTarGz('x86_64-apple-darwin', machoBinary)));
  const windowsStage = makeStage('windows-stage', 'mote.exe', windowsBinary);
  const windowsArchive = path.join(artifactsDir, `mote-v${version}-x86_64-pc-windows-msvc.zip`);
  makeZip(windowsArchive, windowsStage);
  expectedNames.push(path.basename(windowsArchive));

  const sbomName = `mote-v${version}-sbom.cdx.json`;
  const sbomPath = path.join(artifactsDir, sbomName);
  fs.writeFileSync(
    sbomPath,
    `${JSON.stringify(
      {
        bomFormat: 'CycloneDX',
        specVersion: '1.5',
        version: 1,
        metadata: {
          component: { type: 'application', name: 'mote', version },
        },
        components: [],
        dependencies: [{ ref: `pkg:cargo/mote@${version}`, dependsOn: [] }],
      },
      null,
      2,
    )}\n`,
  );
  expectedNames.push(sbomName);

  const sumLines = [];
  for (const name of expectedNames) {
    const hash = sha256File(path.join(artifactsDir, name));
    sumLines.push(`${hash}  ${name}`);
    if (name !== sbomName) {
      fs.writeFileSync(path.join(artifactsDir, `${name}.sha256`), `${hash}  ${name}\n`);
    }
  }
  fs.writeFileSync(path.join(artifactsDir, 'SHA256SUMS'), `${sumLines.join('\n')}\n`);

  const fakeGh = path.join(tmp, 'fake-gh.js');
  fs.writeFileSync(
    fakeGh,
    [
      "const fs = require('node:fs');",
      'if (process.env.FAKE_GH_LOG) {',
      "  fs.appendFileSync(process.env.FAKE_GH_LOG, JSON.stringify(process.argv.slice(2)) + '\\n');",
      '}',
      "const failMatch = process.env.FAKE_GH_FAIL_MATCH || '';",
      "if (failMatch && process.argv.slice(2).some((value) => value.includes(failMatch))) {",
      "  console.error('fake gh verification failed');",
      '  process.exit(1);',
      '}',
      '',
    ].join('\n'),
  );

  const sidecarNames = expectedNames
    .filter((name) => name !== sbomName)
    .map((name) => `${name}.sha256`);
  const expectedAttested = [...expectedNames, ...sidecarNames, 'SHA256SUMS'];

  const ghLog = path.join(tmp, 'gh.log');
  const success = spawnSync(
    process.execPath,
    [verifier, artifactsDir, '--version', `v${version}`, '--repo', 'test/repo'],
    {
      cwd: repo,
      encoding: 'utf8',
      env: { ...process.env, MOTE_GH_BIN: fakeGh, FAKE_GH_LOG: ghLog },
    },
  );
  assert(success.status === 0, `verifier failed: ${success.stdout}${success.stderr}`);
  const summary = JSON.parse(success.stdout.trim());
  assert(summary.ok === true, `bad summary: ${success.stdout}`);
  assert(summary.version === version, `bad version: ${summary.version}`);
  assert(summary.checksums === 5, `bad checksum count: ${summary.checksums}`);
  assert(summary.attestations === expectedAttested.length, `bad attestation count: ${summary.attestations}`);
  assert(summary.smoke === true, 'smoke flag missing');

  const calls = fs
    .readFileSync(ghLog, 'utf8')
    .trim()
    .split(/\r?\n/)
    .map((line) => JSON.parse(line));
  assert(calls.length === expectedAttested.length, `expected ${expectedAttested.length} gh calls, got ${calls.length}`);
  const calledFiles = calls.map((args) => path.basename(args[2])).sort();
  assert(
    JSON.stringify(calledFiles) === JSON.stringify([...expectedAttested].sort()),
    `gh verify file list mismatch: ${JSON.stringify(calledFiles)}`,
  );
  for (const args of calls) {
    assert(args[0] === 'attestation' && args[1] === 'verify', `bad gh args: ${JSON.stringify(args)}`);
    assert(
      JSON.stringify(args.slice(3)) ===
        JSON.stringify([
          '--repo',
          'test/repo',
          '--signer-workflow',
          'test/repo/.github/workflows/release.yml',
        ]),
      `bad gh flags: ${JSON.stringify(args)}`,
    );
  }

  const extraDir = path.join(tmp, 'extra');
  fs.cpSync(artifactsDir, extraDir, { recursive: true });
  fs.writeFileSync(path.join(extraDir, 'UNVERIFIED.txt'), 'unexpected file\n');
  const extra = spawnSync(
    process.execPath,
    [verifier, extraDir, '--version', version, '--repo', 'test/repo'],
    {
      cwd: repo,
      encoding: 'utf8',
      env: { ...process.env, MOTE_GH_BIN: fakeGh },
    },
  );
  assert(extra.status !== 0, 'unexpected extra release file should fail verification');
  assert(
    extra.stderr.includes('unexpected unverified release file'),
    `bad extra-file error: ${extra.stderr}`,
  );

  const tamperedDir = path.join(tmp, 'tampered');
  fs.cpSync(artifactsDir, tamperedDir, { recursive: true });
  fs.appendFileSync(path.join(tamperedDir, expectedNames[0]), 'tampered');
  const tampered = spawnSync(
    process.execPath,
    [verifier, tamperedDir, '--version', version, '--repo', 'test/repo'],
    {
      cwd: repo,
      encoding: 'utf8',
      env: { ...process.env, MOTE_GH_BIN: fakeGh },
    },
  );
  assert(tampered.status !== 0, 'tampered archive should fail verification');
  assert(tampered.stderr.includes('checksum mismatch'), `bad tamper error: ${tampered.stderr}`);

  const badAttestation = spawnSync(
    process.execPath,
    [verifier, artifactsDir, '--version', version, '--repo', 'test/repo'],
    {
      cwd: repo,
      encoding: 'utf8',
      env: { ...process.env, MOTE_GH_BIN: fakeGh, FAKE_GH_FAIL_MATCH: '.cdx.json' },
    },
  );
  assert(badAttestation.status !== 0, 'failed SBOM attestation should fail verification');
  assert(
    badAttestation.stderr.includes('attestation verification failed'),
    `bad attestation error: ${badAttestation.stderr}`,
  );

  console.log('VERIFY_RELEASE_TEST_OK');
} finally {
  fs.rmSync(tmp, { recursive: true, force: true });
}
