#!/usr/bin/env node
// Audit pinned dependency/tool versions against upstream releases and Cargo.lock updates.
// Usage: node scripts/audit-version-drift.js [--output FILE]
const fs = require('node:fs');
const path = require('node:path');
const { spawnSync } = require('node:child_process');

const repo = path.resolve(__dirname, '..');
const GITHUB_API = 'https://api.github.com';
const CRATES_API = 'https://crates.io/api/v1/crates';
const NODE_INDEX = 'https://nodejs.org/dist/index.json';

const installerTools = [
  { file: 'scripts/install-actionlint.sh', label: 'actionlint', repo: 'rhysd/actionlint' },
  { file: 'scripts/install-zizmor.sh', label: 'zizmor', repo: 'zizmorcore/zizmor' },
  { file: 'scripts/install-gitleaks.sh', label: 'gitleaks', repo: 'gitleaks/gitleaks' },
  {
    file: 'scripts/install-cargo-machete.sh',
    label: 'cargo-machete',
    repo: 'bnjbvr/cargo-machete',
  },
  {
    file: 'scripts/install-cargo-semver-checks.sh',
    label: 'cargo-semver-checks',
    repo: 'obi1kenobi/cargo-semver-checks',
  },
  {
    file: 'scripts/install-psscriptanalyzer.ps1',
    label: 'PSScriptAnalyzer',
    repo: 'PowerShell/PSScriptAnalyzer',
  },
];

const cratesToolNames = new Set(['cargo-audit', 'cargo-deny', 'cargo-llvm-cov']);
const githubToolRepos = {
  shellcheck: 'koalaman/shellcheck',
};

function read(relativePath) {
  return fs.readFileSync(path.join(repo, relativePath), 'utf8').replace(/\r\n/g, '\n');
}

function normalizeVersion(value) {
  return String(value || '')
    .trim()
    .replace(/^v/i, '');
}

function compareVersions(left, right) {
  const a = normalizeVersion(left)
    .split('.')
    .map((part) => Number.parseInt(part, 10) || 0);
  const b = normalizeVersion(right)
    .split('.')
    .map((part) => Number.parseInt(part, 10) || 0);
  const length = Math.max(a.length, b.length);
  for (let index = 0; index < length; index += 1) {
    const av = a[index] || 0;
    const bv = b[index] || 0;
    if (av !== bv) return av < bv ? -1 : 1;
  }
  return 0;
}

function parseWorkflowToolPins(text) {
  const pins = new Map();
  for (const match of text.matchAll(
    /^\s+tool:\s*([a-z0-9-]+)@([0-9]+\.[0-9]+\.[0-9]+)\s*$/gm,
  )) {
    const [, tool, version] = match;
    const previous = pins.get(tool);
    if (previous && previous !== version) {
      throw new Error(`workflow tool ${tool} is pinned to both ${previous} and ${version}`);
    }
    pins.set(tool, version);
  }
  return pins;
}

function parseInstallerScript(text) {
  const version = text.match(
    /^(?:version=|\$version\s*=\s*)["']([0-9]+\.[0-9]+\.[0-9]+)["']/m,
  );
  const sha256 = text.match(/^(?:sha256=|\$sha256\s*=\s*)["']([0-9a-f]{64})["']/m);
  if (!version) throw new Error('installer is missing an x.y.z version pin');
  if (!sha256) throw new Error('installer is missing a 64-char SHA-256 pin');
  return { version: version[1], sha256: sha256[1] };
}

function parseCargoDryRun(output) {
  const clean = String(output || '').replace(/\u001b\[[0-9;]*m/g, '');
  const updates = [];
  for (const line of clean.split(/\r?\n/)) {
    const trimmed = line.trim();
    if (/^(?:Updating|Adding|Removing)\s+/.test(trimmed)) {
      if (/^Updating\s+\S+\s+index$/.test(trimmed)) continue;
      updates.push(trimmed);
    }
  }
  return updates;
}

function renderReport({ generatedAt, updates, checks, errors }) {
  const lines = [
    '# Dependency and tool version drift audit',
    '',
    `Generated at ${generatedAt}.`,
    '',
    '## Update hints',
    '',
  ];
  if (updates.length === 0) {
    lines.push('No Cargo.lock updates or pinned version drift detected.');
  } else {
    for (const update of updates) lines.push(`- ${update}`);
  }
  lines.push('', '## Pinned versions', '');
  for (const check of checks) {
    const suffix = check.upToDate ? 'up to date' : 'update available';
    lines.push(
      `- ${check.label}: pinned ${check.pinned}, latest ${check.latest ?? 'unknown'} (${suffix})`,
    );
  }
  if (errors.length > 0) {
    lines.push('', '## Audit errors', '');
    for (const error of errors) lines.push(`- ${error}`);
  }
  return `${lines.join('\n')}\n`;
}

async function fetchJson(url, { token = null, timeoutMs = 20000, attempts = 3 } = {}) {
  const headers = {
    'User-Agent': 'mote-version-audit',
    Accept: 'application/json',
  };
  if (token && url.startsWith(GITHUB_API)) {
    headers.Authorization = `Bearer ${token}`;
  }
  let lastError;
  for (let attempt = 1; attempt <= attempts; attempt += 1) {
    try {
      const response = await fetch(url, {
        headers,
        signal: AbortSignal.timeout(timeoutMs),
      });
      if (!response.ok) {
        const error = new Error(`HTTP ${response.status} for ${url}`);
        error.status = response.status;
        throw error;
      }
      return await response.json();
    } catch (error) {
      lastError = error;
      const retryable = !error.status || error.status === 429 || error.status >= 500;
      if (!retryable || attempt === attempts) throw error;
      await new Promise((resolve) => setTimeout(resolve, 500 * attempt));
    }
  }
  throw lastError;
}

async function latestGithubRelease(repoSlug, token) {
  const data = await fetchJson(`${GITHUB_API}/repos/${repoSlug}/releases/latest`, { token });
  if (!data.tag_name) throw new Error(`missing tag_name for ${repoSlug}`);
  return normalizeVersion(data.tag_name);
}

async function latestCrateVersion(crate) {
  const data = await fetchJson(`${CRATES_API}/${encodeURIComponent(crate)}`);
  const version = data.crate && data.crate.max_stable_version;
  if (!version) throw new Error(`missing max_stable_version for ${crate}`);
  return normalizeVersion(version);
}

async function latestNodeLts() {
  const entries = await fetchJson(NODE_INDEX);
  const lts = entries.find((entry) => entry.lts);
  if (!lts) throw new Error('no Node.js LTS release found');
  return normalizeVersion(lts.version);
}

function cargoLockUpdates() {
  const result = spawnSync('cargo', ['update', '--dry-run'], {
    cwd: repo,
    encoding: 'utf8',
    timeout: 180000,
    env: { ...process.env, CARGO_TERM_COLOR: 'never' },
  });
  const output = `${result.stdout || ''}\n${result.stderr || ''}`;
  const updates = parseCargoDryRun(output);
  const error = result.error
    ? `cargo update --dry-run failed: ${result.error.message}`
    : result.status !== 0
      ? `cargo update --dry-run exited with ${result.status}`
      : null;
  return { updates, error };
}

async function main() {
  const args = process.argv.slice(2);
  let outputPath = null;
  for (let index = 0; index < args.length; index += 1) {
    if (args[index] === '--output') {
      index += 1;
      outputPath = args[index] || null;
    } else {
      console.error('Usage: node scripts/audit-version-drift.js [--output FILE]');
      process.exit(2);
    }
  }

  const token = process.env.GITHUB_TOKEN || process.env.GH_TOKEN || null;
  const updates = [];
  const checks = [];
  const errors = [];

  const cargo = cargoLockUpdates();
  for (const update of cargo.updates) updates.push(`Cargo.lock: ${update}`);
  if (cargo.error) errors.push(cargo.error);

  const workflowTools = new Map();
  const workflowDir = path.join(repo, '.github', 'workflows');
  for (const file of fs.readdirSync(workflowDir).filter((name) => name.endsWith('.yml'))) {
    const pins = parseWorkflowToolPins(read(path.join('.github', 'workflows', file)));
    for (const [tool, version] of pins) workflowTools.set(tool, version);
  }
  for (const [tool, pinned] of workflowTools) {
    let latestPromise;
    if (cratesToolNames.has(tool)) {
      latestPromise = latestCrateVersion(tool);
    } else if (githubToolRepos[tool]) {
      latestPromise = latestGithubRelease(githubToolRepos[tool], token);
    } else {
      errors.push(`${tool}: no upstream version source configured`);
      continue;
    }
    try {
      const latest = await latestPromise;
      const upToDate = compareVersions(pinned, latest) >= 0;
      checks.push({ label: `workflow tool \`${tool}\``, pinned, latest, upToDate });
      if (!upToDate) updates.push(`workflow tool ${tool}: ${pinned} -> ${latest}`);
    } catch (error) {
      errors.push(`${tool}: ${error.message}`);
    }
  }

  for (const { file, label, repo: repoSlug } of installerTools) {
    try {
      const { version: pinned } = parseInstallerScript(read(file));
      const latest = await latestGithubRelease(repoSlug, token);
      const upToDate = compareVersions(pinned, latest) >= 0;
      checks.push({ label: `${label} installer`, pinned, latest, upToDate });
      if (!upToDate) updates.push(`${label} installer: ${pinned} -> ${latest}`);
    } catch (error) {
      errors.push(`${label}: ${error.message}`);
    }
  }

  try {
    const pinned = read('.node-version').trim();
    const latest = await latestNodeLts();
    const upToDate = compareVersions(pinned, latest) >= 0;
    checks.push({ label: '.node-version (latest LTS)', pinned, latest, upToDate });
    if (!upToDate) updates.push(`.node-version: ${pinned} -> ${latest}`);
  } catch (error) {
    errors.push(`.node-version: ${error.message}`);
  }

  try {
    const match = read('rust-toolchain.toml').match(/^channel\s*=\s*"([^"]+)"\s*$/m);
    if (!match) throw new Error('channel pin is missing');
    const pinned = normalizeVersion(match[1]);
    const latest = await latestGithubRelease('rust-lang/rust', token);
    const upToDate = compareVersions(pinned, latest) >= 0;
    checks.push({ label: 'rust-toolchain.toml', pinned, latest, upToDate });
    if (!upToDate) updates.push(`rust-toolchain.toml: ${pinned} -> ${latest}`);
  } catch (error) {
    errors.push(`rust-toolchain.toml: ${error.message}`);
  }

  const report = renderReport({
    generatedAt: process.env.AUDIT_GENERATED_AT || new Date().toISOString(),
    updates,
    checks,
    errors,
  });
  if (outputPath) {
    fs.writeFileSync(path.resolve(process.cwd(), outputPath), report);
  } else {
    process.stdout.write(report);
  }
  if (errors.length > 0) process.exitCode = 1;
}

module.exports = {
  compareVersions,
  normalizeVersion,
  parseCargoDryRun,
  parseInstallerScript,
  parseWorkflowToolPins,
  renderReport,
};

if (require.main === module) {
  main().catch((error) => {
    console.error(error && error.message ? error.message : String(error));
    process.exit(1);
  });
}
