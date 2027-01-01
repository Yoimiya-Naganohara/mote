#!/usr/bin/env node
// Audit pinned dependency/tool versions against upstream releases and Cargo.lock updates.
// Usage: node scripts/audit-version-drift.js [--output FILE]
const crypto = require('node:crypto');
const fs = require('node:fs');
const path = require('node:path');
const { spawnSync } = require('node:child_process');

const repo = path.resolve(__dirname, '..');
const GITHUB_API = 'https://api.github.com';
const CRATES_API = 'https://crates.io/api/v1/crates';
const NODE_INDEX = 'https://nodejs.org/dist/index.json';
const MAVEN_CENTRAL = 'https://repo1.maven.org/maven2';
const KOTLIN_COMPILER_METADATA = `${MAVEN_CENTRAL}/org/jetbrains/kotlin/kotlin-compiler-embeddable/maven-metadata.xml`;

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
// Non-version action comments are only allowed for these repositories and shapes.
const nonVersionActionCommentAllowlist = {
  'dtolnay/rust-toolchain': /^\d+\.\d+\.\d+$/,
  'taiki-e/install-action': /^[a-z0-9-]+$/,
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

function parseAndroidApkKotlinPins(text) {
  const source = String(text || '');
  const versionMatch = source.match(
    /const KOTLIN_HOME_VERSION = '([0-9]+\.[0-9]+\.[0-9]+)';/,
  );
  if (!versionMatch) throw new Error('android-apk-check.js is missing KOTLIN_HOME_VERSION');
  const version = versionMatch[1];
  const jars = [];
  for (const match of source.matchAll(
    /file:\s*'([^']+)',\s*url:\s*'(https:\/\/repo1\.maven\.org\/maven2\/[^']+\.jar)',\s*sha256:\s*'([0-9a-f]{64})'/g,
  )) {
    jars.push({ file: match[1], url: match[2], sha256: match[3] });
  }
  if (jars.length !== 7) {
    throw new Error(`android-apk-check.js must pin 7 Maven jars, found ${jars.length}`);
  }
  for (const key of ['file', 'url', 'sha256']) {
    if (new Set(jars.map((jar) => jar[key])).size !== jars.length) {
      throw new Error(`android-apk-check.js has duplicate jar ${key} entries`);
    }
  }
  const compiler = jars.find((jar) => jar.file.includes('kotlin-compiler-embeddable'));
  if (!compiler) {
    throw new Error('android-apk-check.js is missing kotlin-compiler-embeddable');
  }
  const compilerVersion = compiler.url.match(/\/kotlin-compiler-embeddable\/([^/]+)\//);
  if (!compilerVersion || compilerVersion[1] !== version) {
    throw new Error(
      `android-apk-check.js compiler URL version does not match KOTLIN_HOME_VERSION ${version}`,
    );
  }
  for (const suffix of ['kotlin-stdlib.jar', 'kotlin-reflect.jar', 'kotlin-script-runtime.jar']) {
    const jar = jars.find((entry) => entry.file.endsWith(suffix));
    if (!jar || !jar.url.includes(`/${version}/`)) {
      throw new Error(
        `android-apk-check.js ${suffix} URL does not match KOTLIN_HOME_VERSION ${version}`,
      );
    }
  }
  return { version, jars };
}

function parseMavenStableVersion(xml) {
  const versions = [...String(xml || '').matchAll(/<version>([^<]+)<\/version>/g)]
    .map((match) => match[1].trim())
    .filter((version) => /^\d+\.\d+\.\d+$/.test(version));
  if (versions.length === 0) {
    throw new Error('Maven metadata has no stable x.y.z versions');
  }
  let latest = versions[0];
  for (const version of versions.slice(1)) {
    if (compareVersions(version, latest) > 0) latest = version;
  }
  return latest;
}

function isFullSemver(value) {
  return /^\d+\.\d+\.\d+$/.test(normalizeVersion(value));
}

function parseWorkflowActionPins(text) {
  const pins = new Map();
  for (const line of String(text || '').split(/\r?\n/)) {
    const match = line.match(/^\s*(?:-\s+)?uses:\s*([^\s#]+)(?:\s+#\s*(.*?))?\s*$/);
    if (!match) continue;
    const target = match[1];
    if (target.startsWith('./')) continue;
    if (target.startsWith('docker://')) {
      throw new Error(`docker actions are not supported by action drift audit: ${target}`);
    }
    const at = target.lastIndexOf('@');
    if (at <= 0) {
      throw new Error(`external workflow action is missing a 40-char SHA pin: ${target}`);
    }
    const action = target.slice(0, at);
    const sha = target.slice(at + 1);
    const segments = action.split('/');
    if (segments.length < 2 || !segments[0] || !segments[1]) {
      throw new Error(`external workflow action must use owner/repo: ${target}`);
    }
    const repository = `${segments[0]}/${segments[1]}`;
    if (!/^[0-9a-f]{40}$/.test(sha)) {
      throw new Error(`workflow action ${repository} must be pinned to a 40-char SHA, got ${sha}`);
    }
    const comment = (match[2] || '').trim();
    const versionMatch = comment.match(/^v(\d+(?:\.\d+){0,2})$/);
    const allowlistPattern = nonVersionActionCommentAllowlist[repository];
    const allowlistedComment = allowlistPattern ? allowlistPattern.test(comment) : false;
    if (!versionMatch && !allowlistedComment) {
      throw new Error(
        `workflow action ${repository}@${sha.slice(0, 12)} must have a parseable # v<version> comment or be in the non-version comment allowlist (got ${comment ? `# ${comment}` : 'no comment'})`,
      );
    }
    const version = versionMatch ? versionMatch[1] : null;
    const key = `${repository}@${sha}`;
    const existing = pins.get(key);
    if (existing) {
      if (existing.version && version && existing.version !== version) {
        throw new Error(
          `workflow action ${repository}@${sha} has conflicting version comments: ${existing.version} and ${version}`,
        );
      }
      if (!existing.version && version) {
        pins.set(key, { repository, sha, version, comment });
      }
      continue;
    }
    pins.set(key, { repository, sha, version, comment });
  }
  return [...pins.values()];
}

function selectHighestSemverTag(tags) {
  let best = null;
  for (const tag of tags) {
    if (!tag || typeof tag.name !== 'string' || !isFullSemver(tag.name)) continue;
    if (!best || compareVersions(tag.name, best.name) > 0) best = tag;
  }
  return best;
}

function selectLatestActionVersion({ releaseTag = null, tags = [] } = {}) {
  const entries = Array.isArray(tags) ? tags.filter((tag) => tag && typeof tag.name === 'string') : [];
  if (releaseTag && isFullSemver(releaseTag)) {
    const matched = entries.find((tag) => tag.name === releaseTag);
    return {
      version: normalizeVersion(releaseTag),
      tag: releaseTag,
      sha: matched && matched.sha ? matched.sha : null,
    };
  }
  const best = selectHighestSemverTag(entries);
  if (best) {
    return {
      version: normalizeVersion(best.name),
      tag: best.name,
      sha: best.sha || null,
    };
  }
  if (releaseTag) {
    const matched = entries.find((tag) => tag.name === releaseTag);
    return {
      version: null,
      tag: releaseTag,
      sha: matched && matched.sha ? matched.sha : null,
    };
  }
  if (entries.length > 0) {
    return {
      version: null,
      tag: entries[0].name,
      sha: entries[0].sha || null,
    };
  }
  return null;
}

function evaluateActionPin(pin, metadata) {
  const tags = Array.isArray(metadata.tags) ? metadata.tags : [];
  const latest = metadata.latest;
  if (!latest || !latest.tag) {
    throw new Error(`missing latest release or tag for ${pin.repository}`);
  }
  const matchingVersions = tags
    .filter((tag) => tag.sha === pin.sha && isFullSemver(tag.name))
    .map((tag) => normalizeVersion(tag.name));
  let pinnedVersion = null;
  if (pin.version && isFullSemver(pin.version)) {
    pinnedVersion = normalizeVersion(pin.version);
  } else if (matchingVersions.length > 0) {
    pinnedVersion = matchingVersions.sort(compareVersions).at(-1);
  }

  const label = `workflow action \`${pin.repository}\``;
  let pinned;
  let latestDisplay;
  let upToDate;
  let update = null;
  if (pinnedVersion && latest.version) {
    pinned = pinnedVersion;
    latestDisplay = latest.version;
    upToDate = compareVersions(pinnedVersion, latest.version) >= 0;
    if (
      upToDate &&
      compareVersions(pinnedVersion, latest.version) === 0 &&
      latest.sha &&
      pin.sha !== latest.sha
    ) {
      upToDate = false;
      pinned = `${pinnedVersion} (${pin.sha.slice(0, 12)})`;
      latestDisplay = `${latest.version} (${latest.sha.slice(0, 12)})`;
    }
    if (!upToDate) {
      update = `workflow action ${pin.repository}: ${pinned} -> ${latestDisplay}`;
    }
  } else if (pin.version && /^\d+$/.test(pin.version) && latest.version) {
    const pinnedMajor = Number(pin.version);
    const latestMajor = Number(normalizeVersion(latest.version).split('.')[0]);
    pinned = pin.version;
    latestDisplay = latest.version;
    upToDate = pinnedMajor >= latestMajor;
    if (!upToDate) {
      update = `workflow action ${pin.repository}: v${pinned} -> ${latestDisplay}`;
    }
  } else {
    if (!latest.sha) throw new Error(`missing latest tag commit for ${latest.tag}`);
    const pinnedShort = pin.sha.slice(0, 12);
    const latestShort = latest.sha.slice(0, 12);
    pinned = pin.version ? `v${pin.version} (${pinnedShort})` : pinnedShort;
    latestDisplay = latest.version ? latest.version : latest.tag;
    upToDate = pin.sha === latest.sha;
    if (!upToDate) {
      update = `workflow action ${pin.repository}: ${pinned} -> ${latest.tag} (${latestShort})`;
    }
  }
  return { label, pinned, latest: latestDisplay, upToDate, update };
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

async function fetchBytes(url, { timeoutMs = 120000, attempts = 3 } = {}) {
  let lastError;
  for (let attempt = 1; attempt <= attempts; attempt += 1) {
    try {
      const response = await fetch(url, {
        headers: { 'User-Agent': 'mote-version-audit' },
        signal: AbortSignal.timeout(timeoutMs),
      });
      if (!response.ok) {
        const error = new Error(`HTTP ${response.status} for ${url}`);
        error.status = response.status;
        throw error;
      }
      return Buffer.from(await response.arrayBuffer());
    } catch (error) {
      lastError = error;
      const retryable = !error.status || error.status === 429 || error.status >= 500;
      if (!retryable || attempt === attempts) throw error;
      await new Promise((resolve) => setTimeout(resolve, 500 * attempt));
    }
  }
  throw lastError;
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

async function resolveTagCommit(repoSlug, tag, token, fetchJsonImpl = fetchJson) {
  const ref = await fetchJsonImpl(
    `${GITHUB_API}/repos/${repoSlug}/git/ref/tags/${encodeURIComponent(tag)}`,
    { token },
  );
  let object = ref && ref.object;
  if (!object || !object.sha) throw new Error(`missing ref object for tag ${tag}`);
  if (object.type === 'tag') {
    const annotated = await fetchJsonImpl(
      `${GITHUB_API}/repos/${repoSlug}/git/tags/${object.sha}`,
      { token },
    );
    object = annotated && annotated.object;
  }
  if (!object || !object.sha) throw new Error(`missing commit for tag ${tag}`);
  return object.sha;
}

async function fetchActionMetadata(repoSlug, token, fetchJsonImpl = fetchJson) {
  const tagsResponse = await fetchJsonImpl(
    `${GITHUB_API}/repos/${repoSlug}/tags?per_page=100`,
    { token },
  );
  const tags = Array.isArray(tagsResponse)
    ? tagsResponse
        .filter(
          (tag) =>
            tag && typeof tag.name === 'string' && tag.commit && typeof tag.commit.sha === 'string',
        )
        .map((tag) => ({ name: tag.name, sha: tag.commit.sha }))
    : [];
  let releaseTag = null;
  try {
    const release = await fetchJsonImpl(`${GITHUB_API}/repos/${repoSlug}/releases/latest`, { token });
    if (release && typeof release.tag_name === 'string') releaseTag = release.tag_name;
  } catch (error) {
    if (error.status !== 404) throw error;
  }
  const latest = selectLatestActionVersion({ releaseTag, tags });
  if (!latest) throw new Error('no release or semver tag found');
  if (!latest.sha) {
    const matched = tags.find((tag) => tag.name === latest.tag);
    latest.sha = matched
      ? matched.sha
      : await resolveTagCommit(repoSlug, latest.tag, token, fetchJsonImpl);
  }
  return { tags, latest };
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
  const actionPins = new Map();
  const workflowDir = path.join(repo, '.github', 'workflows');
  for (const file of fs.readdirSync(workflowDir).filter((name) => name.endsWith('.yml'))) {
    const text = read(path.join('.github', 'workflows', file));
    const pins = parseWorkflowToolPins(text);
    for (const [tool, version] of pins) workflowTools.set(tool, version);
    for (const pin of parseWorkflowActionPins(text)) {
      const key = `${pin.repository}@${pin.sha}`;
      const existing = actionPins.get(key);
      if (!existing) {
        actionPins.set(key, pin);
      } else if (existing.version && pin.version && existing.version !== pin.version) {
        throw new Error(
          `workflow action ${pin.repository}@${pin.sha} has conflicting version comments: ${existing.version} and ${pin.version}`,
        );
      } else if (!existing.version && pin.version) {
        actionPins.set(key, pin);
      }
    }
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

  const actionRepositories = [...new Set([...actionPins.values()].map((pin) => pin.repository))].sort();
  for (const repoSlug of actionRepositories) {
    try {
      const metadata = await fetchActionMetadata(repoSlug, token);
      for (const pin of actionPins.values()) {
        if (pin.repository !== repoSlug) continue;
        const result = evaluateActionPin(pin, metadata);
        checks.push({
          label: result.label,
          pinned: result.pinned,
          latest: result.latest,
          upToDate: result.upToDate,
        });
        if (result.update) updates.push(result.update);
      }
    } catch (error) {
      errors.push(`action ${repoSlug}: ${error.message}`);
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

  try {
    const pins = parseAndroidApkKotlinPins(
      read('examples/mote-chat-rune/scripts/android-apk-check.js'),
    );
    const metadata = (await fetchBytes(KOTLIN_COMPILER_METADATA, { timeoutMs: 30000 })).toString(
      'utf8',
    );
    const latest = parseMavenStableVersion(metadata);
    const upToDate = compareVersions(pins.version, latest) >= 0;
    checks.push({
      label: 'Kotlin compiler (Android APK check)',
      pinned: pins.version,
      latest,
      upToDate,
    });
    if (!upToDate) {
      updates.push(`Kotlin compiler (Android APK check): ${pins.version} -> ${latest}`);
    }
    const results = await Promise.all(
      pins.jars.map(async (jar) => {
        try {
          const bytes = await fetchBytes(jar.url);
          const sha256 = crypto.createHash('sha256').update(bytes).digest('hex');
          return { jar, sha256, error: null };
        } catch (error) {
          return { jar, sha256: null, error: error.message };
        }
      }),
    );
    let verified = 0;
    for (const result of results) {
      if (result.error) {
        errors.push(`Kotlin jar ${result.jar.file}: ${result.error}`);
      } else if (result.sha256 !== result.jar.sha256) {
        errors.push(
          `Kotlin jar ${result.jar.file}: SHA-256 mismatch (pinned ${result.jar.sha256}, Maven ${result.sha256})`,
        );
      } else {
        verified += 1;
      }
    }
    checks.push({
      label: 'Kotlin APK check jar checksums',
      pinned: `${verified}/${pins.jars.length}`,
      latest: 'Maven Central SHA-256',
      upToDate: verified === pins.jars.length,
    });
  } catch (error) {
    errors.push(`Kotlin APK check: ${error.message}`);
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
  evaluateActionPin,
  nonVersionActionCommentAllowlist,
  normalizeVersion,
  parseAndroidApkKotlinPins,
  parseCargoDryRun,
  parseInstallerScript,
  parseMavenStableVersion,
  parseWorkflowActionPins,
  parseWorkflowToolPins,
  renderReport,
  selectLatestActionVersion,
};

if (require.main === module) {
  main().catch((error) => {
    console.error(error && error.message ? error.message : String(error));
    process.exit(1);
  });
}
