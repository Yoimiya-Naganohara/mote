#!/usr/bin/env node
// Download, verify and install a mote release binary for the current platform.
// Usage:
//   node scripts/install.js [--version vX.Y.Z] [--dir DIR] [--force]
//                           [--repo OWNER/REPO] [--api-base URL] [--download-base URL]
const crypto = require('node:crypto');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { spawnSync } = require('node:child_process');

function usage() {
  console.error(
    [
      'Usage: node scripts/install.js [options]',
      '',
      'Options:',
      '  --version TAG       Release tag (default: latest GitHub release)',
      '  --dir DIR           Install directory (default: <home>/bin)',
      '  --force             Overwrite an existing installed binary',
      '  --verify-attestation Verify the archive (and SBOM when requested) with `gh attestation verify`',
      '  --sbom-dir DIR      Also download the release SBOM into DIR',
      '  --repo OWNER/REPO   GitHub repository (default: Yoimiya-Naganohara/mote)',
      '  --api-base URL      GitHub API base (default: https://api.github.com)',
      '  --download-base URL GitHub download base (default: https://github.com)',
      '  --help              Show this help',
      '',
      'Env: MOTE_VERSION, MOTE_INSTALL_DIR, MOTE_SBOM_DIR, MOTE_REPO, MOTE_API_BASE,',
      '     MOTE_DOWNLOAD_BASE, MOTE_VERIFY_ATTESTATION (1/true), MOTE_GH_BIN (override gh)',
    ].join('\n'),
  );
  process.exit(2);
}

function parseArgs(argv) {
  const options = {
    version: process.env.MOTE_VERSION || null,
    dir: process.env.MOTE_INSTALL_DIR || null,
    sbomDir: process.env.MOTE_SBOM_DIR || null,
    force: false,
    verifyAttestation: /^(1|true|yes)$/i.test((process.env.MOTE_VERIFY_ATTESTATION || '').trim()),
    repo: process.env.MOTE_REPO || 'Yoimiya-Naganohara/mote',
    apiBase: process.env.MOTE_API_BASE || 'https://api.github.com',
    downloadBase: process.env.MOTE_DOWNLOAD_BASE || 'https://github.com',
  };
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index];
    if (arg === '--force') options.force = true;
    else if (arg === '--verify-attestation') options.verifyAttestation = true;
    else if (arg === '--help' || arg === '-h') usage();
    else if (arg === '--version' || arg === '--dir' || arg === '--sbom-dir' || arg === '--repo' || arg === '--api-base' || arg === '--download-base') {
      index += 1;
      if (index >= argv.length) usage();
      const value = argv[index];
      if (arg === '--version') options.version = value;
      else if (arg === '--dir') options.dir = value;
      else if (arg === '--sbom-dir') options.sbomDir = value;
      else if (arg === '--repo') options.repo = value;
      else if (arg === '--api-base') options.apiBase = value;
      else if (arg === '--download-base') options.downloadBase = value;
    } else {
      usage();
    }
  }
  return options;
}

function moteHome() {
  if (process.env.MOTE_HOME && process.env.MOTE_HOME.trim()) return process.env.MOTE_HOME.trim();
  if (process.env.TINY_AGENT_HOME && process.env.TINY_AGENT_HOME.trim()) {
    return process.env.TINY_AGENT_HOME.trim();
  }
  const home = os.homedir();
  const current = path.join(home, '.mote');
  const legacy = path.join(home, '.tiny-agent');
  if (!fs.existsSync(current) && fs.existsSync(legacy)) return legacy;
  return current;
}

function platformTarget() {
  const platform = process.platform;
  const arch = process.arch;
  if (platform === 'win32' && arch === 'x64') {
    return { target: 'x86_64-pc-windows-msvc', extension: 'zip', binary: 'mote.exe' };
  }
  if (platform === 'linux' && arch === 'x64') {
    return { target: 'x86_64-unknown-linux-gnu', extension: 'tar.gz', binary: 'mote' };
  }
  if (platform === 'darwin' && arch === 'arm64') {
    return { target: 'aarch64-apple-darwin', extension: 'tar.gz', binary: 'mote' };
  }
  if (platform === 'darwin' && arch === 'x64') {
    return { target: 'x86_64-apple-darwin', extension: 'tar.gz', binary: 'mote' };
  }
  throw new Error(`unsupported platform: ${platform}/${arch}`);
}

function normalizeTag(version) {
  const trimmed = version.trim();
  return trimmed.startsWith('v') ? trimmed : `v${trimmed}`;
}

async function fetchBuffer(url, label) {
  const response = await fetch(url, {
    headers: { 'user-agent': 'mote-install', accept: 'application/octet-stream, */*' },
    redirect: 'follow',
  });
  if (!response.ok) {
    throw new Error(`download ${label} failed: HTTP ${response.status}`);
  }
  return Buffer.from(await response.arrayBuffer());
}

async function resolveAsset(options, target, assetName) {
  if (options.version) {
    const tag = normalizeTag(options.version);
    const base = options.downloadBase.replace(/\/+$/, '');
    const repo = options.repo.replace(/^\/+|\/+$/g, '');
    return {
      tag,
      url: `${base}/${repo}/releases/download/${encodeURIComponent(tag)}/${assetName}`,
    };
  }
  const apiBase = options.apiBase.replace(/\/+$/, '');
  const repo = options.repo.replace(/^\/+|\/+$/g, '');
  const response = await fetch(`${apiBase}/repos/${repo}/releases/latest`, {
    headers: {
      'user-agent': 'mote-install',
      accept: 'application/vnd.github+json',
    },
    redirect: 'follow',
  });
  if (!response.ok) {
    throw new Error(`resolve latest release failed: HTTP ${response.status}`);
  }
  const release = await response.json();
  const tag = release.tag_name;
  if (typeof tag !== 'string' || !tag.trim()) {
    throw new Error('latest release response has no tag_name');
  }
  const asset = (release.assets || []).find((entry) => entry.name === assetName);
  if (!asset || typeof asset.browser_download_url !== 'string') {
    throw new Error(`release ${tag} has no asset ${assetName}`);
  }
  return { tag: normalizeTag(tag), url: asset.browser_download_url };
}

function siblingAssetUrl(assetUrl, name) {
  const index = assetUrl.lastIndexOf('/');
  return `${index >= 0 ? assetUrl.slice(0, index + 1) : ''}${name}`;
}

function verifyChecksum(data, checksumText, assetName) {
  const expected = (checksumText.trim().split(/\s+/)[0] || '').toLowerCase();
  if (!/^[0-9a-f]{64}$/.test(expected)) {
    throw new Error(`invalid sha256 file for ${assetName}`);
  }
  const actual = crypto.createHash('sha256').update(data).digest('hex');
  if (
    actual.length !== expected.length ||
    !crypto.timingSafeEqual(Buffer.from(actual), Buffer.from(expected))
  ) {
    throw new Error(`checksum mismatch for ${assetName}: expected ${expected}, got ${actual}`);
  }
}

function verifyAttestation(archivePath, repo, assetName) {
  const cleanRepo = repo.replace(/^\/+|\/+$/g, '');
  const ghBin = process.env.MOTE_GH_BIN || 'gh';
  const isScript = /\.(?:c?js|mjs)$/i.test(ghBin);
  const command = isScript ? process.execPath : ghBin;
  const args = isScript ? [ghBin] : [];
  args.push(
    'attestation',
    'verify',
    archivePath,
    '--repo',
    cleanRepo,
    '--signer-workflow',
    `${cleanRepo}/.github/workflows/release.yml`,
  );
  const result = spawnSync(command, args, { stdio: 'inherit' });
  if (result.error) {
    throw new Error(
      `attestation verification failed for ${assetName}: ${result.error.message} (requires gh CLI)`,
    );
  }
  if (result.status !== 0) {
    throw new Error(`attestation verification failed for ${assetName}`);
  }
}

function extractArchive(archivePath, extension, destination) {
  const args =
    process.platform === 'win32'
      ? ['-xf', archivePath, '-C', destination]
      : extension === 'zip'
        ? ['-xf', archivePath, '-C', destination]
        : ['-xzf', archivePath, '-C', destination];
  const result = spawnSync('tar', args, { stdio: 'inherit' });
  if (result.error) throw new Error(`extract failed: ${result.error.message}`);
  if (result.status !== 0) throw new Error(`extract failed with exit code ${result.status}`);
}

function findBinary(root, name) {
  const stack = [root];
  while (stack.length > 0) {
    const current = stack.pop();
    for (const entry of fs.readdirSync(current, { withFileTypes: true })) {
      const full = path.join(current, entry.name);
      if (entry.isDirectory()) stack.push(full);
      else if (entry.isFile() && entry.name === name) return full;
    }
  }
  return null;
}

async function main() {
  const options = parseArgs(process.argv.slice(2));
  const target = platformTarget();
  const installDir = options.dir ? path.resolve(options.dir) : path.join(moteHome(), 'bin');
  const destination = path.join(installDir, target.binary);
  if (fs.existsSync(destination) && !options.force) {
    throw new Error(`${destination} already exists; pass --force to overwrite`);
  }

  let tag = options.version ? normalizeTag(options.version) : null;
  const assetNameFor = (releaseTag) => {
    const version = releaseTag.replace(/^v/, '');
    return `mote-v${version}-${target.target}.${target.extension}`;
  };
  let asset;
  if (tag) {
    asset = await resolveAsset(options, target, assetNameFor(tag));
  } else {
    const apiBase = options.apiBase.replace(/\/+$/, '');
    const repo = options.repo.replace(/^\/+|\/+$/g, '');
    const response = await fetch(`${apiBase}/repos/${repo}/releases/latest`, {
      headers: {
        'user-agent': 'mote-install',
        accept: 'application/vnd.github+json',
      },
      redirect: 'follow',
    });
    if (!response.ok) {
      throw new Error(`resolve latest release failed: HTTP ${response.status}`);
    }
    const release = await response.json();
    const releaseTag = release.tag_name;
    if (typeof releaseTag !== 'string' || !releaseTag.trim()) {
      throw new Error('latest release response has no tag_name');
    }
    tag = normalizeTag(releaseTag);
    const assetName = assetNameFor(tag);
    const found = (release.assets || []).find((entry) => entry.name === assetName);
    if (!found || typeof found.browser_download_url !== 'string') {
      throw new Error(`release ${tag} has no asset ${assetName}`);
    }
    asset = { tag, url: found.browser_download_url };
  }

  const assetName = assetNameFor(asset.tag);
  const archive = await fetchBuffer(asset.url, assetName);
  const checksum = await fetchBuffer(`${asset.url}.sha256`, `${assetName}.sha256`);
  verifyChecksum(archive, checksum.toString('utf8'), assetName);
  const version = asset.tag.replace(/^v/, '');
  const sbomName = `mote-v${version}-sbom.cdx.json`;
  const sbomDest = options.sbomDir
    ? path.join(path.resolve(options.sbomDir), sbomName)
    : null;
  const sbom = sbomDest
    ? await fetchBuffer(siblingAssetUrl(asset.url, sbomName), sbomName)
    : null;

  const tempDir = fs.mkdtempSync(path.join(os.tmpdir(), 'mote-install-'));
  try {
    const archivePath = path.join(tempDir, assetName);
    const sbomPath = sbom ? path.join(tempDir, sbomName) : null;
    const extractDir = path.join(tempDir, 'extract');
    fs.mkdirSync(extractDir);
    fs.writeFileSync(archivePath, archive);
    if (sbomPath) fs.writeFileSync(sbomPath, sbom);
    if (options.verifyAttestation) {
      verifyAttestation(archivePath, options.repo, assetName);
      if (sbomPath) verifyAttestation(sbomPath, options.repo, sbomName);
    }
    extractArchive(archivePath, target.extension, extractDir);
    const binary = findBinary(extractDir, target.binary);
    if (!binary) throw new Error(`archive did not contain ${target.binary}`);

    fs.mkdirSync(installDir, { recursive: true });
    const stage = `${destination}.tmp-${process.pid}`;
    fs.copyFileSync(binary, stage);
    if (process.platform !== 'win32') fs.chmodSync(stage, 0o755);
    if (fs.existsSync(destination)) {
      if (!options.force) throw new Error(`${destination} already exists; pass --force to overwrite`);
      fs.rmSync(destination, { force: true });
    }
    fs.renameSync(stage, destination);
    if (sbomDest && sbomPath) {
      fs.mkdirSync(path.dirname(sbomDest), { recursive: true });
      const sbomStage = `${sbomDest}.tmp-${process.pid}`;
      fs.copyFileSync(sbomPath, sbomStage);
      if (fs.existsSync(sbomDest)) fs.rmSync(sbomDest, { force: true });
      fs.renameSync(sbomStage, sbomDest);
    }
    const result = { ok: true, version: asset.tag, path: destination };
    if (sbomDest) result.sbom = sbomDest;
    console.log(JSON.stringify(result));
  } finally {
    fs.rmSync(tempDir, { recursive: true, force: true });
  }
}

main().catch((error) => {
  console.error(error.message || String(error));
  process.exit(1);
});
