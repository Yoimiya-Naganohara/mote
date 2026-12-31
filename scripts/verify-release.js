#!/usr/bin/env node
// Unified release artifact verification:
// - verifies SHA256SUMS and per-archive .sha256 files
// - validates the SBOM
// - verifies gh build provenance attestations for all archives and SBOM
// - extracts all archives and runs smoke/structure checks (Linux binary --version)
//
// Usage: node scripts/verify-release.js <artifact-dir> [--version TAG] [--repo OWNER/REPO]
const crypto = require('node:crypto');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { spawnSync } = require('node:child_process');

const repoRoot = path.resolve(__dirname, '..');

function usage() {
  console.error(
    [
      'Usage: node scripts/verify-release.js <artifact-dir> [options]',
      '',
      'Options:',
      '  --version TAG      Release tag or version (inferred from SBOM if omitted)',
      '  --repo OWNER/REPO  GitHub repository (default: Yoimiya-Naganohara/mote)',
      '  --help             Show this help',
      '',
      'Env: MOTE_REPO, MOTE_GH_BIN (override gh executable)',
    ].join('\n'),
  );
  process.exit(2);
}

function parseArgs(argv) {
  const options = {
    dir: null,
    version: null,
    repo: process.env.MOTE_REPO || 'Yoimiya-Naganohara/mote',
  };
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index];
    if (arg === '--help' || arg === '-h') usage();
    else if (arg === '--version' || arg === '--repo') {
      index += 1;
      if (index >= argv.length) usage();
      if (arg === '--version') options.version = argv[index];
      else options.repo = argv[index];
    } else if (arg.startsWith('-')) {
      usage();
    } else if (!options.dir) {
      options.dir = arg;
    } else {
      usage();
    }
  }
  if (!options.dir) usage();
  return options;
}

function normalizeVersion(value) {
  return value.trim().replace(/^v/, '');
}

function sha256(file) {
  return crypto.createHash('sha256').update(fs.readFileSync(file)).digest('hex');
}

function requireFile(file, label) {
  if (!fs.existsSync(file) || !fs.statSync(file).isFile() || fs.statSync(file).size === 0) {
    throw new Error(`${label} missing or empty: ${file}`);
  }
}

function readChecksums(dir) {
  const file = path.join(dir, 'SHA256SUMS');
  requireFile(file, 'checksum manifest');
  const sums = new Map();
  for (const rawLine of fs.readFileSync(file, 'utf8').split(/\r?\n/)) {
    if (!rawLine.trim()) continue;
    const match = rawLine.match(/^([0-9a-fA-F]{64})\s+\*?(.+)$/);
    if (!match) throw new Error(`invalid SHA256SUMS line: ${rawLine}`);
    const name = match[2].trim();
    if (!name || name !== path.basename(name)) {
      throw new Error(`invalid checksum filename: ${match[2]}`);
    }
    if (sums.has(name)) throw new Error(`duplicate checksum entry: ${name}`);
    sums.set(name, match[1].toLowerCase());
  }
  return sums;
}

function verifyChecksums(dir, sums) {
  for (const [name, expected] of sums) {
    const file = path.join(dir, name);
    requireFile(file, 'listed artifact');
    const actual = sha256(file);
    if (
      actual.length !== expected.length ||
      !crypto.timingSafeEqual(Buffer.from(actual), Buffer.from(expected))
    ) {
      throw new Error(`checksum mismatch for ${name}: expected ${expected}, got ${actual}`);
    }
  }
}

function inferVersion(sums) {
  const names = Array.from(sums.keys());
  const sbomName = names.find((name) => /^mote-v.+-sbom\.cdx\.json$/.test(name));
  if (!sbomName) throw new Error('cannot infer release version (pass --version)');
  return normalizeVersion(sbomName.replace(/^mote-v/, '').replace(/-sbom\.cdx\.json$/, ''));
}

function expectedArtifacts(version) {
  return [
    {
      target: 'x86_64-unknown-linux-gnu',
      name: `mote-v${version}-x86_64-unknown-linux-gnu.tar.gz`,
      ext: 'tar.gz',
      binary: 'mote',
      kind: 'linux',
    },
    {
      target: 'x86_64-pc-windows-msvc',
      name: `mote-v${version}-x86_64-pc-windows-msvc.zip`,
      ext: 'zip',
      binary: 'mote.exe',
      kind: 'windows',
    },
    {
      target: 'aarch64-apple-darwin',
      name: `mote-v${version}-aarch64-apple-darwin.tar.gz`,
      ext: 'tar.gz',
      binary: 'mote',
      kind: 'macos',
    },
    {
      target: 'x86_64-apple-darwin',
      name: `mote-v${version}-x86_64-apple-darwin.tar.gz`,
      ext: 'tar.gz',
      binary: 'mote',
      kind: 'macos',
    },
  ];
}

function verifyAttestation(file, repo, label) {
  const cleanRepo = repo.replace(/^\/+|\/+$/g, '');
  const ghBin = process.env.MOTE_GH_BIN || 'gh';
  const isScript = /\.(?:c?js|mjs)$/i.test(ghBin);
  const command = isScript ? process.execPath : ghBin;
  const args = isScript ? [ghBin] : [];
  args.push(
    'attestation',
    'verify',
    file,
    '--repo',
    cleanRepo,
    '--signer-workflow',
    `${cleanRepo}/.github/workflows/release.yml`,
  );
  const result = spawnSync(command, args, { encoding: 'utf8' });
  if (result.error) {
    throw new Error(
      `attestation verification failed for ${label}: ${result.error.message} (requires gh CLI)`,
    );
  }
  if (result.status !== 0) {
    const detail = (result.stderr || result.stdout || '').trim();
    throw new Error(
      `attestation verification failed for ${label}${detail ? `: ${detail}` : ''}`,
    );
  }
}

function extractArchive(archive, ext, destination) {
  let result;
  if (ext === 'zip' && process.platform === 'win32') {
    result = spawnSync('tar', ['-xf', archive, '-C', destination], { encoding: 'utf8' });
  } else if (ext === 'zip') {
    result = spawnSync('unzip', ['-q', archive, '-d', destination], {
      encoding: 'utf8',
    });
    if (result.error && result.error.code === 'ENOENT') {
      result = spawnSync('python3', ['-m', 'zipfile', '-e', archive, destination], {
        encoding: 'utf8',
      });
    }
  } else {
    const args = process.platform === 'win32' ? ['-xf', archive, '-C', destination] : ['-xzf', archive, '-C', destination];
    result = spawnSync('tar', args, { encoding: 'utf8' });
  }
  if (result.error) throw new Error(`extract failed for ${archive}: ${result.error.message}`);
  if (result.status !== 0) {
    throw new Error(
      `extract failed for ${archive}: ${(result.stderr || result.stdout || '').trim()}`,
    );
  }
}

function resolveBase(extractDir, version, target) {
  const top = path.join(extractDir, `mote-v${version}-${target}`);
  return fs.existsSync(top) ? top : extractDir;
}

function checkStructure(base) {
  for (const rel of [
    'README.md',
    'LICENSE',
    'CHANGELOG.md',
    'docs/serve-protocol.schema.json',
    'examples/echo.tool.json',
  ]) {
    const file = path.join(base, rel);
    if (!fs.existsSync(file) || fs.statSync(file).size === 0) {
      throw new Error(`release archive missing required file: ${rel}`);
    }
  }
}

function checkBinary(binary, artifact, version) {
  requireFile(binary, `binary ${artifact.name}`);
  if (artifact.kind === 'linux') {
    if (process.platform === 'linux') {
      if ((fs.statSync(binary).mode & 0o111) === 0) {
        throw new Error(`Linux binary is not executable: ${artifact.name}`);
      }
      const result = spawnSync(binary, ['--version'], { encoding: 'utf8' });
      if (result.error || result.status !== 0) {
        throw new Error(
          `Linux binary --version failed for ${artifact.name}: ${result.stderr || result.error}`,
        );
      }
      const output = (result.stdout || '').trim();
      if (output !== `mote ${version}`) {
        throw new Error(`Linux binary --version mismatch for ${artifact.name}: ${output}`);
      }
    } else {
      const magic = fs.readFileSync(binary).subarray(0, 4).toString('hex');
      if (magic !== '7f454c46') {
        throw new Error(`Linux binary is not ELF for ${artifact.name}`);
      }
    }
    return;
  }
  if (artifact.kind === 'windows') {
    const data = fs.readFileSync(binary);
    if (data.subarray(0, 2).toString('ascii') !== 'MZ') {
      throw new Error(`invalid PE MZ header for ${artifact.name}`);
    }
    const peOffset = data.readUInt32LE(60);
    if (data.subarray(peOffset, peOffset + 4).toString('hex') !== '50450000') {
      throw new Error(`invalid PE signature for ${artifact.name}`);
    }
    if (!data.includes(Buffer.from(version))) {
      throw new Error(`version string missing from ${artifact.name}`);
    }
    return;
  }
  const magic = fs.readFileSync(binary).subarray(0, 4).toString('hex');
  if (!['cffaedfe', 'cefaedfe', 'cafebabe', 'bebafeca'].includes(magic)) {
    throw new Error(`invalid Mach-O header for ${artifact.name} (${magic})`);
  }
}

function runSmoke(dir, version, artifacts) {
  const workDir = fs.mkdtempSync(path.join(os.tmpdir(), 'mote-verify-'));
  try {
    for (const artifact of artifacts) {
      const extractDir = path.join(workDir, artifact.target);
      fs.mkdirSync(extractDir, { recursive: true });
      extractArchive(path.join(dir, artifact.name), artifact.ext, extractDir);
      const base = resolveBase(extractDir, version, artifact.target);
      checkStructure(base);
      checkBinary(path.join(base, artifact.binary), artifact, version);
    }
  } finally {
    fs.rmSync(workDir, { recursive: true, force: true });
  }
}

function main() {
  const options = parseArgs(process.argv.slice(2));
  const dir = path.resolve(options.dir);
  if (!fs.existsSync(dir) || !fs.statSync(dir).isDirectory()) {
    throw new Error(`artifact directory not found: ${dir}`);
  }
  const sums = readChecksums(dir);
  const version = options.version
    ? normalizeVersion(options.version)
    : inferVersion(sums);
  const artifacts = expectedArtifacts(version);
  const sbomName = `mote-v${version}-sbom.cdx.json`;
  const expectedNames = [...artifacts.map((artifact) => artifact.name), sbomName];
  const sidecarNames = artifacts.map((artifact) => `${artifact.name}.sha256`);
  const attestedFiles = [
    ...artifacts.map((artifact) => artifact.name),
    ...sidecarNames,
    sbomName,
    'SHA256SUMS',
  ];
  const allowedFiles = new Set(attestedFiles);
  const unexpected = fs
    .readdirSync(dir, { withFileTypes: true })
    .map((entry) => entry.name)
    .filter((name) => !allowedFiles.has(name))
    .sort();
  if (unexpected.length > 0) {
    throw new Error(`unexpected unverified release file(s): ${unexpected.join(', ')}`);
  }
  for (const name of expectedNames) {
    if (!sums.has(name)) throw new Error(`SHA256SUMS is missing ${name}`);
  }
  verifyChecksums(dir, sums);
  for (const sidecar of sidecarNames) {
    const artifactName = sidecar.slice(0, -'.sha256'.length);
    const sidecarPath = path.join(dir, sidecar);
    requireFile(sidecarPath, 'archive checksum sidecar');
    const sidecarHash = (fs.readFileSync(sidecarPath, 'utf8').trim().split(/\s+/)[0] || '').toLowerCase();
    if (sidecarHash !== sums.get(artifactName)) {
      throw new Error(`sidecar checksum mismatch for ${artifactName}`);
    }
  }

  const sbomPath = path.join(dir, sbomName);
  const sbom = JSON.parse(fs.readFileSync(sbomPath, 'utf8'));
  if (
    sbom.bomFormat !== 'CycloneDX' ||
    sbom.specVersion !== '1.5' ||
    !sbom.metadata ||
    !sbom.metadata.component ||
    sbom.metadata.component.name !== 'mote' ||
    sbom.metadata.component.version !== version ||
    !Array.isArray(sbom.components)
  ) {
    throw new Error(`invalid SBOM: ${sbomName}`);
  }

  for (const name of attestedFiles) {
    verifyAttestation(path.join(dir, name), options.repo, name);
  }
  runSmoke(dir, version, artifacts);
  console.log(
    JSON.stringify({
      ok: true,
      version,
      checksums: expectedNames.length,
      attestations: attestedFiles.length,
      smoke: true,
    }),
  );
}

try {
  main();
} catch (error) {
  console.error(error && error.message ? error.message : String(error));
  process.exit(1);
}
