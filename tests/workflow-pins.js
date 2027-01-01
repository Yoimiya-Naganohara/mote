// Policy test for .github/workflows:
// - every external GitHub Action is pinned to an immutable 40-char commit SHA
// - every external action repository is on the explicit allowlist
// - workflows declare deny-all top-level permissions and only safe triggers
// - every job has explicit least-privilege permissions and a timeout-minutes in 1..=60
// - every checkout step disables persisted credentials
const fs = require('node:fs');
const path = require('node:path');
const { execFileSync } = require('node:child_process');

const repo = path.resolve(__dirname, '..');
const workflowDir = path.join(repo, '.github', 'workflows');
const files = fs
  .readdirSync(workflowDir)
  .filter((name) => name.endsWith('.yml') || name.endsWith('.yaml'))
  .sort();

const allowedActionRepositories = new Set([
  'actions/attest-build-provenance',
  'actions/checkout',
  'actions/dependency-review-action',
  'actions/download-artifact',
  'actions/setup-node',
  'actions/upload-artifact',
  'dtolnay/rust-toolchain',
  'github/codeql-action',
  'taiki-e/install-action',
]);

// Action repositories allowed to use a non-version comment shape.
const expectedNonVersionActionComments = new Map([
  ['dtolnay/rust-toolchain', /^\d+\.\d+\.\d+$/],
  ['taiki-e/install-action', /^[a-z0-9-]+$/],
]);
const nonVersionActionCommentUses = new Map();

let pinned = 0;
let jobs = 0;

function stepBlock(lines, index) {
  const match = lines[index].match(/^(\s*)-\s+uses:/);
  if (!match) throw new Error(`internal error: line ${index + 1} is not an action step`);
  const stepIndent = match[1].length;
  const block = [];
  for (let next = index + 1; next < lines.length; next += 1) {
    const line = lines[next];
    if (line.trim() === '') {
      block.push(line);
      continue;
    }
    const indent = line.match(/^(\s*)/)[1].length;
    if (indent <= stepIndent) break;
    block.push(line);
  }
  return block.join('\n');
}

function readJobs(text) {
  const jobs = new Map();
  let inJobs = false;
  let currentJob = null;
  for (const line of text.split(/\r?\n/)) {
    if (!inJobs) {
      if (/^jobs:\s*$/.test(line)) inJobs = true;
      continue;
    }
    if (/^\S/.test(line)) {
      inJobs = false;
      currentJob = null;
      continue;
    }
    const jobMatch = line.match(/^  ([A-Za-z0-9_-]+):\s*$/);
    if (jobMatch) {
      currentJob = jobMatch[1];
      jobs.set(currentJob, []);
      continue;
    }
    if (currentJob) jobs.get(currentJob).push(line);
  }
  return jobs;
}

function parsePermissionBlock(lines, index, label) {
  const baseIndent = lines[index].match(/^(\s*)/)[1].length;
  const permissions = {};
  for (let next = index + 1; next < lines.length; next += 1) {
    const line = lines[next];
    if (line.trim() === '' || line.trim().startsWith('#')) continue;
    const indent = line.match(/^(\s*)/)[1].length;
    if (indent <= baseIndent) break;
    const match = line.match(/^\s+([a-z][a-z-]*):\s*(read|write|none)\s*$/);
    if (!match) {
      throw new Error(`${label}: invalid permissions entry: ${line.trim()}`);
    }
    if (Object.hasOwn(permissions, match[1])) {
      throw new Error(`${label}: duplicate permission ${match[1]}`);
    }
    permissions[match[1]] = match[2];
  }
  return permissions;
}

function readTopLevelPermissions(lines, label) {
  const inline = [];
  const blocks = [];
  for (let index = 0; index < lines.length; index += 1) {
    if (/^permissions:\s*\{\}\s*$/.test(lines[index])) inline.push(index);
    else if (/^permissions:\s*$/.test(lines[index])) blocks.push(index);
  }
  if (inline.length + blocks.length !== 1) {
    throw new Error(`${label}: expected exactly one top-level permissions declaration`);
  }
  if (inline.length === 1) return {};
  return parsePermissionBlock(lines, blocks[0], label);
}

function readJobPermissions(jobLines, label) {
  const indexes = [];
  for (let index = 0; index < jobLines.length; index += 1) {
    if (/^    permissions:\s*$/.test(jobLines[index])) indexes.push(index);
  }
  if (indexes.length !== 1) {
    throw new Error(`${label}: expected exactly one job-scoped permissions block`);
  }
  return parsePermissionBlock(jobLines, indexes[0], label);
}

function permissionsEqual(actual, expected) {
  const actualKeys = Object.keys(actual).sort();
  const expectedKeys = Object.keys(expected).sort();
  if (actualKeys.length !== expectedKeys.length) return false;
  return actualKeys.every((key, index) => key === expectedKeys[index] && actual[key] === expected[key]);
}

function readTriggers(lines, label) {
  const indexes = [];
  for (let index = 0; index < lines.length; index += 1) {
    if (/^on:\s*$/.test(lines[index])) indexes.push(index);
  }
  if (indexes.length !== 1) {
    throw new Error(`${label}: expected exactly one top-level on block`);
  }
  const triggers = [];
  for (let next = indexes[0] + 1; next < lines.length; next += 1) {
    const line = lines[next];
    if (line.trim() === '' || line.trim().startsWith('#')) continue;
    const indent = line.match(/^(\s*)/)[1].length;
    if (indent === 0) break;
    if (indent !== 2) continue;
    const match = line.match(/^  ([A-Za-z0-9_]+):\s*$/);
    if (!match) throw new Error(`${label}: unsupported trigger syntax: ${line.trim()}`);
    triggers.push(match[1]);
  }
  if (triggers.length === 0) throw new Error(`${label}: no workflow triggers found`);
  if (new Set(triggers).size !== triggers.length) {
    throw new Error(`${label}: duplicate workflow trigger`);
  }
  return triggers;
}

const allowedTriggers = new Set(['push', 'pull_request', 'schedule', 'workflow_dispatch']);

for (const file of files) {
  const full = path.join(workflowDir, file);
  const lines = fs.readFileSync(full, 'utf8').split(/\r?\n/);
  for (let index = 0; index < lines.length; index += 1) {
    const match = lines[index].match(
      /^\s*(?:-\s+)?uses:\s*([^\s#]+)(?:\s+#\s*(.*?))?\s*$/,
    );
    if (!match) continue;
    const target = match[1];
    const comment = (match[2] || '').trim();
    if (target.startsWith('./')) continue;
    if (target.startsWith('docker://')) {
      throw new Error(`${file}:${index + 1}: docker actions are not allowlisted: ${target}`);
    }
    const at = target.lastIndexOf('@');
    if (at <= 0) {
      throw new Error(`${file}:${index + 1}: action is missing a ref: ${target}`);
    }
    const action = target.slice(0, at);
    const ref = target.slice(at + 1);
    const segments = action.split('/');
    if (segments.length < 2 || !segments[0] || !segments[1]) {
      throw new Error(`${file}:${index + 1}: action must use owner/repo/path: ${action}`);
    }
    const repository = `${segments[0]}/${segments[1]}`;
    if (!allowedActionRepositories.has(repository)) {
      throw new Error(
        `${file}:${index + 1}: action repository ${repository} is not allowlisted`,
      );
    }
    if (!/^[0-9a-f]{40}$/.test(ref)) {
      throw new Error(
        `${file}:${index + 1}: ${action} must be pinned to a 40-char commit SHA, got ${ref}`,
      );
    }
    const versionComment = comment.match(/^v(\d+(?:\.\d+){0,2})$/);
    if (!versionComment) {
      const allowlistPattern = expectedNonVersionActionComments.get(repository);
      if (!allowlistPattern || !allowlistPattern.test(comment)) {
        throw new Error(
          `${file}:${index + 1}: action ${repository}@${ref} must have a parseable # v<version> comment or an allowlisted non-version comment, got ${comment ? `# ${comment}` : 'no comment'}`,
        );
      }
      nonVersionActionCommentUses.set(
        repository,
        (nonVersionActionCommentUses.get(repository) ?? 0) + 1,
      );
    }
    pinned += 1;
  }

  if (!lines.some((line) => /^permissions:\s*(?:\{\})?\s*$/.test(line))) {
    throw new Error(`${file}: missing top-level permissions declaration`);
  }
  if (lines.some((line) => /permissions:\s*(?:write-all|read-all)\b/.test(line))) {
    throw new Error(`${file}: broad write-all/read-all permissions are not allowed`);
  }

  let inJobs = false;
  let currentJob = null;
  let currentTimeout = null;
  let fileJobs = 0;
  const finishJob = () => {
    if (!currentJob) return;
    if (currentTimeout === null) {
      throw new Error(`${file}: job ${currentJob} is missing timeout-minutes`);
    }
    if (currentTimeout < 1 || currentTimeout > 60) {
      throw new Error(`${file}: job ${currentJob} timeout-minutes must be 1..=60`);
    }
    jobs += 1;
    fileJobs += 1;
  };
  for (let index = 0; index < lines.length; index += 1) {
    const line = lines[index];
    if (!inJobs) {
      if (/^jobs:\s*$/.test(line)) inJobs = true;
      continue;
    }
    if (/^\S/.test(line)) {
      finishJob();
      currentJob = null;
      inJobs = false;
      continue;
    }
    const jobMatch = line.match(/^  ([A-Za-z0-9_-]+):\s*$/);
    if (jobMatch) {
      finishJob();
      currentJob = jobMatch[1];
      currentTimeout = null;
      continue;
    }
    if (currentJob) {
      const timeoutMatch = line.match(/^    timeout-minutes:\s*(\d+)\s*$/);
      if (timeoutMatch) currentTimeout = Number(timeoutMatch[1]);
    }
  }
  finishJob();
  if (fileJobs === 0) throw new Error(`${file}: no jobs found`);
}
for (const repository of expectedNonVersionActionComments.keys()) {
  if (!nonVersionActionCommentUses.has(repository)) {
    throw new Error(`non-version action comment allowlist entry ${repository} is unused`);
  }
}

const pinnedToolVersions = {
  'cargo-audit': '0.23.0',
  'cargo-deny': '0.22.3',
  'cargo-llvm-cov': '0.9.4',
  shellcheck: '0.12.0',
};
let installActionUses = 0;
let pinnedInstallActionUses = 0;
const toolUseCounts = new Map();
for (const file of files) {
  const full = path.join(workflowDir, file);
  const lines = fs.readFileSync(full, 'utf8').split(/\r?\n/);
  for (let index = 0; index < lines.length; index += 1) {
    if (/uses:\s*taiki-e\/install-action@/.test(lines[index])) installActionUses += 1;
    const match = lines[index].match(
      /^(\s*)-\s+uses:\s*taiki-e\/install-action@[0-9a-f]{40}\b/,
    );
    if (!match) continue;
    pinnedInstallActionUses += 1;
    const blockText = stepBlock(lines, index);
    const toolMatch = blockText.match(/^\s+tool:\s*(\S+)\s*$/m);
    if (!toolMatch) {
      throw new Error(`${file}:${index + 1}: taiki-e/install-action must pin tool@version`);
    }
    const toolSpec = toolMatch[1].match(/^([a-z0-9-]+)@([0-9]+\.[0-9]+\.[0-9]+)$/);
    if (!toolSpec) {
      throw new Error(
        `${file}:${index + 1}: taiki-e/install-action tool must use tool@x.y.z, got ${toolMatch[1]}`,
      );
    }
    const [, tool, version] = toolSpec;
    const expected = pinnedToolVersions[tool];
    if (!expected) {
      throw new Error(`${file}:${index + 1}: unexpected install-action tool ${tool}`);
    }
    if (version !== expected) {
      throw new Error(
        `${file}:${index + 1}: ${tool} must be pinned to ${expected}, got ${version}`,
      );
    }
    if (!/^\s+checksum:\s*true\s*$/m.test(blockText)) {
      throw new Error(`${file}:${index + 1}: ${tool} must explicitly enable checksum verification`);
    }
    if (!/^\s+fallback:\s*none\s*$/m.test(blockText)) {
      throw new Error(`${file}:${index + 1}: ${tool} must disable fallback installation`);
    }
    toolUseCounts.set(tool, (toolUseCounts.get(tool) ?? 0) + 1);
  }
}
if (pinnedInstallActionUses !== installActionUses) {
  throw new Error(
    `expected every taiki-e/install-action use to be a pinned step (${pinnedInstallActionUses}/${installActionUses})`,
  );
}
for (const tool of Object.keys(pinnedToolVersions)) {
  if (!toolUseCounts.has(tool)) {
    throw new Error(`no workflow uses pinned taiki-e/install-action tool ${tool}`);
  }
}

const pinnedRustVersion = '1.101.0';
const pinnedMsrvVersion = '1.88.0';
const rustManifestPath = path.join(repo, 'Cargo.toml');
const rustManifest = fs.readFileSync(rustManifestPath, 'utf8').replace(/\r\n/g, '\n');
const rustVersionField = rustManifest.match(/^rust-version\s*=\s*"([^"]+)"\s*$/m);
if (!rustVersionField) {
  throw new Error('Cargo.toml rust-version is missing');
}
const cargoMsrvVersion =
  rustVersionField[1].split('.').length === 2 ? `${rustVersionField[1]}.0` : rustVersionField[1];
if (cargoMsrvVersion !== pinnedMsrvVersion) {
  throw new Error(
    `Cargo.toml rust-version must be ${pinnedMsrvVersion}, got ${rustVersionField[1]}`,
  );
}
const toolchainFilePath = path.join(repo, 'rust-toolchain.toml');
if (!fs.existsSync(toolchainFilePath)) {
  throw new Error('rust-toolchain.toml is missing');
}
const toolchainFile = fs.readFileSync(toolchainFilePath, 'utf8').replace(/\r\n/g, '\n');
if (!/^\[toolchain\]\s*$/m.test(toolchainFile)) {
  throw new Error('rust-toolchain.toml is missing [toolchain]');
}
const toolchainChannelMatch = toolchainFile.match(/^channel\s*=\s*"([^"]+)"\s*$/m);
if (!toolchainChannelMatch) {
  throw new Error('rust-toolchain.toml must pin channel');
}
const rustToolchainVersion = toolchainChannelMatch[1];
if (rustToolchainVersion !== pinnedRustVersion) {
  throw new Error(
    `rust-toolchain.toml channel must be ${pinnedRustVersion}, got ${rustToolchainVersion}`,
  );
}
const toolchainProfileMatch = toolchainFile.match(/^profile\s*=\s*"([^"]+)"\s*$/m);
if (!toolchainProfileMatch || toolchainProfileMatch[1] !== 'minimal') {
  throw new Error('rust-toolchain.toml must use profile = "minimal"');
}
const toolchainComponentsMatch = toolchainFile.match(/^components\s*=\s*\[([^\]]*)\]\s*$/m);
if (!toolchainComponentsMatch) {
  throw new Error('rust-toolchain.toml must pin components');
}
const rustToolchainComponents = [
  ...toolchainComponentsMatch[1].matchAll(/"([^"]+)"/g),
].map((match) => match[1]);
if (JSON.stringify(rustToolchainComponents) !== JSON.stringify(['rustfmt', 'clippy'])) {
  throw new Error(
    `rust-toolchain.toml components must be ["rustfmt", "clippy"], got ${JSON.stringify(rustToolchainComponents)}`,
  );
}
if (new Set(rustToolchainComponents).size !== rustToolchainComponents.length) {
  throw new Error('rust-toolchain.toml has duplicate components');
}
const rustToolchainByJob = {
  'ci.yml:test': {
    toolchain: rustToolchainVersion,
    components: rustToolchainComponents.join(', '),
  },
  'ci.yml:msrv': { toolchain: cargoMsrvVersion, components: null },
  'ci.yml:coverage': { toolchain: rustToolchainVersion, components: 'llvm-tools-preview' },
  'ci.yml:audit': { toolchain: rustToolchainVersion, components: null },
  'ci.yml:deny': { toolchain: rustToolchainVersion, components: null },
  'ci.yml:signing': { toolchain: rustToolchainVersion, components: null },
  'release.yml:verify-version': { toolchain: rustToolchainVersion, components: null },
  'release.yml:package': { toolchain: rustToolchainVersion, components: null },
  'release.yml:publish': { toolchain: rustToolchainVersion, components: null },
  'security.yml:audit': { toolchain: rustToolchainVersion, components: null },
  'security.yml:deny': { toolchain: rustToolchainVersion, components: null },
  'security.yml:version-drift': { toolchain: rustToolchainVersion, components: null },
  'rune-smoke.yml:rune-smoke': { toolchain: rustToolchainVersion, components: null },
  'android-apk.yml:android-apk': { toolchain: rustToolchainVersion, components: null },
};
const rustToolchainJobUses = new Map();
for (const file of files) {
  const full = path.join(workflowDir, file);
  const lines = fs.readFileSync(full, 'utf8').split(/\r?\n/);
  let currentJob = null;
  for (let index = 0; index < lines.length; index += 1) {
    const jobMatch = lines[index].match(/^  ([A-Za-z0-9_-]+):\s*$/);
    if (jobMatch) currentJob = jobMatch[1];
    const match = lines[index].match(
      /^(\s*)-\s+uses:\s*dtolnay\/rust-toolchain@[0-9a-f]{40}\b/,
    );
    if (!match) continue;
    if (!currentJob) {
      throw new Error(`${file}:${index + 1}: dtolnay/rust-toolchain is outside a job`);
    }
    const key = `${file}:${currentJob}`;
    if (!Object.hasOwn(rustToolchainByJob, key)) {
      throw new Error(`${file}:${index + 1}: unexpected dtolnay/rust-toolchain job ${key}`);
    }
    const expected = rustToolchainByJob[key];
    const blockText = stepBlock(lines, index);
    const toolchainMatch = blockText.match(/^\s+toolchain:\s*(\S+)\s*$/m);
    if (!toolchainMatch) {
      throw new Error(`${file}:${index + 1}: dtolnay/rust-toolchain must pin toolchain`);
    }
    if (toolchainMatch[1] !== expected.toolchain) {
      throw new Error(
        `${key}: Rust toolchain must be pinned to ${expected.toolchain}, got ${toolchainMatch[1]}`,
      );
    }
    const componentMatches = [...blockText.matchAll(/^\s+components:\s*(.+?)\s*$/gm)];
    if (componentMatches.length > 1) {
      throw new Error(`${file}:${index + 1}: duplicate Rust toolchain components`);
    }
    const components = componentMatches[0]?.[1] ?? null;
    const expectedComponents = expected.components;
    if (components !== expectedComponents) {
      throw new Error(
        `${key}: Rust components must be ${expectedComponents ?? 'none'}, got ${components ?? 'none'}`,
      );
    }
    rustToolchainJobUses.set(key, (rustToolchainJobUses.get(key) ?? 0) + 1);
  }
}
for (const key of Object.keys(rustToolchainByJob)) {
  if (!rustToolchainJobUses.has(key)) {
    throw new Error(`no dtolnay/rust-toolchain use found for required job ${key}`);
  }
}

const pinnedNodeVersion = '26.15.1';
const nodeVersionPath = path.join(repo, '.node-version');
if (!fs.existsSync(nodeVersionPath)) {
  throw new Error('.node-version is missing');
}
const nodeVersion = fs.readFileSync(nodeVersionPath, 'utf8').replace(/\r\n/g, '\n').trim();
if (nodeVersion !== pinnedNodeVersion) {
  throw new Error(
    `.node-version must be ${pinnedNodeVersion}, got ${nodeVersion || 'empty'}`,
  );
}
const setupNodeSha = '8fccf151e3ba8038c300f83b40c8fd1e94f9c5ce';
const nodeJobs = new Set([
  'ci.yml:test',
  'ci.yml:msrv',
  'release.yml:verify-version',
  'release.yml:package',
  'release.yml:publish',
  'security.yml:policy',
  'security.yml:version-drift',
  'rune-smoke.yml:rune-smoke',
  'android-apk.yml:android-apk',
]);
const setupNodeJobUses = new Map();
for (const file of files) {
  const full = path.join(workflowDir, file);
  const text = fs.readFileSync(full, 'utf8').replace(/\r\n/g, '\n');
  const lines = text.split('\n');
  let currentJob = null;
  for (let index = 0; index < lines.length; index += 1) {
    const jobMatch = lines[index].match(/^  ([A-Za-z0-9_-]+):\s*$/);
    if (jobMatch) currentJob = jobMatch[1];
    const match = lines[index].match(
      /^(\s*)-\s+uses:\s*actions\/setup-node@([0-9a-f]{40})\b/,
    );
    if (!match) continue;
    if (!currentJob) {
      throw new Error(`${file}:${index + 1}: actions/setup-node is outside a job`);
    }
    const key = `${file}:${currentJob}`;
    if (!nodeJobs.has(key)) {
      throw new Error(`${file}:${index + 1}: unexpected actions/setup-node job ${key}`);
    }
    if (setupNodeJobUses.has(key)) {
      throw new Error(`${file}:${index + 1}: duplicate actions/setup-node step in ${key}`);
    }
    if (match[2] !== setupNodeSha) {
      throw new Error(`actions/setup-node must be pinned to ${setupNodeSha}, got ${match[2]}`);
    }
    const blockText = stepBlock(lines, index);
    if (/^\s+node-version-file:/m.test(blockText)) {
      throw new Error(`${file}:${index + 1}: actions/setup-node must not use node-version-file`);
    }
    const versionMatch = blockText.match(/^\s+node-version:\s*['"]?([^'"\s]+)['"]?\s*$/m);
    if (!versionMatch) {
      throw new Error(`${file}:${index + 1}: actions/setup-node must pin node-version`);
    }
    if (versionMatch[1] !== nodeVersion) {
      throw new Error(
        `${file}:${index + 1}: Node.js must be pinned to ${nodeVersion}, got ${versionMatch[1]}`,
      );
    }
    if (!/^\s+package-manager-cache:\s*false\s*$/m.test(blockText)) {
      throw new Error(
        `${file}:${index + 1}: actions/setup-node must disable package-manager-cache`,
      );
    }
    setupNodeJobUses.set(key, 1);
  }
  const workflowJobs = readJobs(text);
  for (const [jobName, jobLines] of workflowJobs) {
    const section = jobLines.join('\n');
    if (
      /\bnode\s+(?:scripts|tests)\//.test(section) &&
      !section.includes('uses: actions/setup-node@')
    ) {
      throw new Error(`${file}: job ${jobName} runs Node scripts without actions/setup-node`);
    }
  }
}
for (const key of nodeJobs) {
  if (!setupNodeJobUses.has(key)) {
    throw new Error(`no pinned actions/setup-node use found for required job ${key}`);
  }
}

const expectedTopPermissions = {};
const expectedJobPermissions = {
  'ci.yml:test': { contents: 'read' },
  'ci.yml:msrv': { contents: 'read' },
  'ci.yml:coverage': { contents: 'read' },
  'ci.yml:audit': { contents: 'read' },
  'ci.yml:deny': { contents: 'read' },
  'ci.yml:signing': { contents: 'read' },
  'ci.yml:lint': { contents: 'read' },
  'ci.yml:secret-scan': { contents: 'read' },
  'security.yml:audit': { contents: 'read' },
  'security.yml:deny': { contents: 'read' },
  'security.yml:version-drift': { contents: 'read' },
  'security.yml:policy': { contents: 'read' },
  'security.yml:secret-scan': { contents: 'read' },
  'rune-smoke.yml:rune-smoke': { contents: 'read' },
  'android-apk.yml:android-apk': { contents: 'read' },
  'release.yml:verify-version': { contents: 'read' },
  'release.yml:package': { attestations: 'write', contents: 'read', 'id-token': 'write' },
  'release.yml:publish': { attestations: 'write', contents: 'write', 'id-token': 'write' },
  'dependency-review.yml:dependency-review': { contents: 'read' },
  'codeql.yml:analyze': {
    actions: 'read',
    contents: 'read',
    packages: 'read',
    'security-events': 'write',
  },
};
const checkedPermissionJobs = new Set();
for (const file of files) {
  const full = path.join(workflowDir, file);
  const text = fs.readFileSync(full, 'utf8').replace(/\r\n/g, '\n');
  const lines = text.split('\n');
  const topPermissions = readTopLevelPermissions(lines, file);
  if (!permissionsEqual(topPermissions, expectedTopPermissions)) {
    throw new Error(
      `${file}: top-level permissions must be ${JSON.stringify(expectedTopPermissions)}, got ${JSON.stringify(topPermissions)}`,
    );
  }
  for (const trigger of readTriggers(lines, file)) {
    if (!allowedTriggers.has(trigger)) {
      throw new Error(`${file}: workflow trigger ${trigger} is not allowed by policy`);
    }
  }
  for (const [jobName, jobLines] of readJobs(text)) {
    const key = `${file}:${jobName}`;
    const expected = expectedJobPermissions[key];
    if (!expected) throw new Error(`${file}: unexpected job ${key} in permission policy`);
    const actual = readJobPermissions(jobLines, key);
    if (!permissionsEqual(actual, expected)) {
      throw new Error(
        `${key}: permissions must be ${JSON.stringify(expected)}, got ${JSON.stringify(actual)}`,
      );
    }
    checkedPermissionJobs.add(key);
  }
}
for (const key of Object.keys(expectedJobPermissions)) {
  if (!checkedPermissionJobs.has(key)) {
    throw new Error(`missing workflow job ${key} from permission policy`);
  }
}

let checkoutUses = 0;
for (const file of files) {
  const full = path.join(workflowDir, file);
  const lines = fs.readFileSync(full, 'utf8').split(/\r?\n/);
  for (let index = 0; index < lines.length; index += 1) {
    const match = lines[index].match(
      /^(\s*)-\s+uses:\s*actions\/checkout@[0-9a-f]{40}\b/,
    );
    if (!match) continue;
    checkoutUses += 1;
    const blockText = stepBlock(lines, index);
    const persistMatches = [
      ...blockText.matchAll(/^\s+persist-credentials:\s*(\S+)\s*$/gm),
    ];
    if (persistMatches.length !== 1 || persistMatches[0][1] !== 'false') {
      throw new Error(
        `${file}:${index + 1}: actions/checkout must set persist-credentials: false`,
      );
    }
    if (/^\s+token:/m.test(blockText)) {
      throw new Error(`${file}:${index + 1}: actions/checkout must not receive an explicit token`);
    }
  }
}
if (checkoutUses === 0) throw new Error('no actions/checkout uses found');

const dependabotPath = path.join(repo, '.github', 'dependabot.yml');
if (!fs.existsSync(dependabotPath)) {
  throw new Error('.github/dependabot.yml is missing');
}
const dependabotLines = fs.readFileSync(dependabotPath, 'utf8').split(/\r?\n/);
if (!dependabotLines.some((line) => /^version:\s*2\s*$/.test(line))) {
  throw new Error('.github/dependabot.yml must declare version: 2');
}
const expectedCooldown = {
  'default-days': 7,
  'semver-major-days': 30,
  'semver-minor-days': 7,
  'semver-patch-days': 3,
};
const dependabotUpdates = [];
let currentUpdate = null;
let inCooldown = false;
const finishUpdate = () => {
  if (!currentUpdate) return;
  if (!currentUpdate.directory) {
    throw new Error(`dependabot ecosystem ${currentUpdate.ecosystem} is missing directory`);
  }
  if (!currentUpdate.interval) {
    throw new Error(`dependabot ecosystem ${currentUpdate.ecosystem} is missing schedule.interval`);
  }
  if (!['daily', 'weekly', 'monthly'].includes(currentUpdate.interval)) {
    throw new Error(
      `dependabot ecosystem ${currentUpdate.ecosystem} has invalid schedule interval: ${currentUpdate.interval}`,
    );
  }
  if (!currentUpdate.cooldown) {
    throw new Error(`dependabot ecosystem ${currentUpdate.ecosystem} is missing cooldown`);
  }
  dependabotUpdates.push(currentUpdate);
};
for (const line of dependabotLines) {
  const ecosystemMatch = line.match(
    /^\s*-\s*package-ecosystem:\s*["']?([A-Za-z0-9_-]+)["']?\s*$/,
  );
  if (ecosystemMatch) {
    finishUpdate();
    currentUpdate = {
      ecosystem: ecosystemMatch[1],
      directory: null,
      interval: null,
      cooldown: null,
    };
    inCooldown = false;
    continue;
  }
  if (!currentUpdate) continue;
  if (/^    cooldown:\s*$/.test(line)) {
    if (currentUpdate.cooldown) {
      throw new Error(`dependabot ecosystem ${currentUpdate.ecosystem} has duplicate cooldown`);
    }
    currentUpdate.cooldown = {};
    inCooldown = true;
    continue;
  }
  if (inCooldown) {
    if (line.trim() === '' || line.trim().startsWith('#')) continue;
    const indent = line.match(/^(\s*)/)[1].length;
    if (indent <= 4) {
      inCooldown = false;
    } else {
      const cooldownMatch = line.match(/^      ([a-z0-9-]+):\s*(\d+)\s*$/);
      if (!cooldownMatch) {
        throw new Error(`dependabot cooldown has unsupported entry: ${line.trim()}`);
      }
      if (Object.hasOwn(currentUpdate.cooldown, cooldownMatch[1])) {
        throw new Error(`dependabot cooldown has duplicate key ${cooldownMatch[1]}`);
      }
      currentUpdate.cooldown[cooldownMatch[1]] = Number(cooldownMatch[2]);
      continue;
    }
  }
  const directoryMatch = line.match(/^\s+directory:\s*["']?([^"'\s]+)["']?\s*$/);
  if (directoryMatch) currentUpdate.directory = directoryMatch[1];
  const intervalMatch = line.match(/^\s+interval:\s*["']?([A-Za-z0-9_-]+)["']?\s*$/);
  if (intervalMatch) currentUpdate.interval = intervalMatch[1];
}
finishUpdate();

for (const ecosystem of ['cargo', 'github-actions']) {
  const update = dependabotUpdates.find((entry) => entry.ecosystem === ecosystem);
  if (!update) throw new Error(`dependabot update for ${ecosystem} is missing`);
  if (update.directory !== '/') {
    throw new Error(`dependabot update for ${ecosystem} must use directory /`);
  }
  for (const [key, value] of Object.entries(expectedCooldown)) {
    if (update.cooldown[key] !== value) {
      throw new Error(
        `dependabot cooldown for ${ecosystem} ${key} must be ${value}, got ${update.cooldown[key]}`,
      );
    }
  }
  for (const key of Object.keys(update.cooldown)) {
    if (!Object.hasOwn(expectedCooldown, key)) {
      throw new Error(`dependabot cooldown for ${ecosystem} has unexpected key ${key}`);
    }
  }
}

const releasePath = path.join(workflowDir, 'release.yml');
if (!fs.existsSync(releasePath)) {
  throw new Error('.github/workflows/release.yml is missing');
}
const release = fs.readFileSync(releasePath, 'utf8').replace(/\r\n/g, '\n');
for (const required of [
  'node scripts/verify-release-tag.js "$GITHUB_REF_NAME"',
  'node scripts/generate-sbom.js',
  'release-artifacts/*.cdx.json',
  'Attest SBOM',
  'SHA256SUMS',
  'node scripts/verify-release.js',
  'node scripts/verify-reproducible.js',
  'tool: cargo-audit@0.23.0',
  'run: cargo audit',
  'tool: cargo-deny@0.22.3',
  'run: cargo deny --locked check all',
  'bash scripts/install-cargo-machete.sh',
  'run: cargo machete --skip-target-dir',
  'bash scripts/install-cargo-semver-checks.sh',
  'run: bash scripts/check-semver.sh',
]) {
  if (!release.includes(required)) {
    throw new Error(`release workflow is missing required step content: ${required}`);
  }
}
const releaseJobs = readJobs(release);
const verifyVersionJob = releaseJobs.get('verify-version');
if (!verifyVersionJob) throw new Error('release workflow is missing verify-version job');
const verifyVersionText = verifyVersionJob.join('\n');
for (const required of [
  'fetch-depth: 0',
  'node scripts/verify-release-tag.js "$GITHUB_REF_NAME"',
  'tool: cargo-audit@0.23.0',
  'run: cargo audit',
  'tool: cargo-deny@0.22.3',
  'run: cargo deny --locked check all',
  'bash scripts/install-cargo-machete.sh',
  'run: cargo machete --skip-target-dir',
  'bash scripts/install-cargo-semver-checks.sh',
  'run: bash scripts/check-semver.sh',
]) {
  if (!verifyVersionText.includes(required)) {
    throw new Error(`release verify-version job is missing required content: ${required}`);
  }
}
const packageJob = releaseJobs.get('package');
if (!packageJob) throw new Error('release workflow is missing package job');
const packageText = packageJob.join('\n');
if (!/^\s*needs:\s*(?:\[)?verify-version\b/m.test(packageText)) {
  throw new Error('release package job must depend on verify-version');
}
// Failure-path policy: verify-version failure must prevent packaging, with no bypasses.
for (const [jobName, jobText] of [
  ['verify-version', verifyVersionText],
  ['package', packageText],
]) {
  if (/^    if:/m.test(jobText) || jobText.includes('continue-on-error')) {
    throw new Error(`release ${jobName} job must not bypass verify-version gating`);
  }
}
if (verifyVersionText.includes('|| true')) {
  throw new Error('release verify-version step must not ignore failures');
}
const verifyReleaseTagPath = path.join(repo, 'scripts', 'verify-release-tag.js');
if (!fs.existsSync(verifyReleaseTagPath)) {
  throw new Error('scripts/verify-release-tag.js is missing');
}
const verifyReleaseTagScript = fs.readFileSync(verifyReleaseTagPath, 'utf8');
for (const required of ['Cargo.toml', 'Cargo.lock', 'CHANGELOG.md', 'GITHUB_REF_NAME', 'RELEASE_TAG_OK']) {
  if (!verifyReleaseTagScript.includes(required)) {
    throw new Error(`verify-release-tag.js must check: ${required}`);
  }
}

const cargoConfigPath = path.join(repo, '.cargo', 'config.toml');
if (!fs.existsSync(cargoConfigPath)) {
  throw new Error('.cargo/config.toml is missing');
}
const cargoConfig = fs.readFileSync(cargoConfigPath, 'utf8');
if (!cargoConfig.includes('/Brepro')) {
  throw new Error('.cargo/config.toml must enable /Brepro for reproducible Windows links');
}

const ciPath = path.join(workflowDir, 'ci.yml');
if (!fs.existsSync(ciPath)) {
  throw new Error('.github/workflows/ci.yml is missing');
}
const ciWorkflow = fs.readFileSync(ciPath, 'utf8').replace(/\r\n/g, '\n');
for (const required of [
  'tests/signing-windows.ps1',
  'tests/signing-macos.sh',
  'node scripts/preflight.js --skip-build',
  'node scripts/verify-reproducible.js',
  'cargo build --release --locked',
  'cargo llvm-cov --locked --summary-only --fail-under-lines 50',
  'cargo deny --locked check all',
  'bash scripts/install-cargo-machete.sh',
  'run: cargo machete --skip-target-dir',
  'bash scripts/install-cargo-semver-checks.sh',
  'run: bash scripts/check-semver.sh',
  'tool: shellcheck',
  'bash scripts/install-actionlint.sh',
  'run: actionlint',
  'bash scripts/install-zizmor.sh',
  'run: zizmor .github/workflows',
  'bash scripts/install-gitleaks.sh',
  'run: gitleaks git --redact --no-banner --exit-code 1 .',
  'run: shellcheck scripts/*.sh tests/*.sh',
  'run: ./scripts/lint-powershell.ps1',
]) {
  if (!ciWorkflow.includes(required)) {
    throw new Error(`ci workflow is missing required lint/preflight content: ${required}`);
  }
}
const msrvJob = readJobs(ciWorkflow).get('msrv');
if (!msrvJob) throw new Error('ci workflow is missing msrv job');
const msrvJobText = msrvJob.join('\n');
for (const required of [
  'RUSTUP_TOOLCHAIN: 1.88.0',
  'toolchain: 1.88.0',
  'rustc --version && cargo --version',
  'run: cargo build --release --locked',
  'run: cargo test --locked',
]) {
  if (!msrvJobText.includes(required)) {
    throw new Error(`ci msrv job is missing required content: ${required}`);
  }
}

const actionlintScriptPath = path.join(repo, 'scripts', 'install-actionlint.sh');
if (!fs.existsSync(actionlintScriptPath)) {
  throw new Error('scripts/install-actionlint.sh is missing');
}
const actionlintScript = fs.readFileSync(actionlintScriptPath, 'utf8');
if (
  !actionlintScript.includes('1.7.12') ||
  !actionlintScript.includes('8aca8db96f1b94770f1b0d72b6dddcb1ebb8123cb3712530b08cc387b349a3d8')
) {
  throw new Error('actionlint installer must pin version 1.7.12 and its SHA-256 checksum');
}

const zizmorScriptPath = path.join(repo, 'scripts', 'install-zizmor.sh');
if (!fs.existsSync(zizmorScriptPath)) {
  throw new Error('scripts/install-zizmor.sh is missing');
}
const zizmorScript = fs.readFileSync(zizmorScriptPath, 'utf8');
if (
  !zizmorScript.includes('1.34.0') ||
  !zizmorScript.includes('00033f081cb32597a3b65c1eb127d463fa2ea3a568ff3f0c0a0b7eeb4c0fed50') ||
  !zizmorScript.includes('sha256sum -c -') ||
  !zizmorScript.includes('GITHUB_PATH')
) {
  throw new Error('zizmor installer must pin version 1.34.0 and verify its SHA-256 checksum');
}

const gitleaksScriptPath = path.join(repo, 'scripts', 'install-gitleaks.sh');
if (!fs.existsSync(gitleaksScriptPath)) {
  throw new Error('scripts/install-gitleaks.sh is missing');
}
const gitleaksScript = fs.readFileSync(gitleaksScriptPath, 'utf8');
if (
  !gitleaksScript.includes('8.30.1') ||
  !gitleaksScript.includes('551f6fc83ea457d62a0d98237cbad105af8d557003051f41f3e7ca7b3f2470eb') ||
  !gitleaksScript.includes('sha256sum -c -') ||
  !gitleaksScript.includes('GITHUB_PATH')
) {
  throw new Error('gitleaks installer must pin version 8.30.1 and verify its SHA-256 checksum');
}

for (const file of ['ci.yml', 'security.yml']) {
  const text = fs.readFileSync(path.join(workflowDir, file), 'utf8').replace(/\r\n/g, '\n');
  const scanJob = readJobs(text).get('secret-scan');
  if (!scanJob) throw new Error(`${file}: secret-scan job is missing`);
  const scanText = scanJob.join('\n');
  for (const required of [
    'bash scripts/install-gitleaks.sh',
    'gitleaks git --redact --no-banner --exit-code 1 .',
    'fetch-depth: 0',
  ]) {
    if (!scanText.includes(required)) {
      throw new Error(`${file}: secret-scan job is missing required content: ${required}`);
    }
  }
}

const cargoMacheteScriptPath = path.join(repo, 'scripts', 'install-cargo-machete.sh');
if (!fs.existsSync(cargoMacheteScriptPath)) {
  throw new Error('scripts/install-cargo-machete.sh is missing');
}
const cargoMacheteScript = fs.readFileSync(cargoMacheteScriptPath, 'utf8');
if (
  !cargoMacheteScript.includes('0.10.1') ||
  !cargoMacheteScript.includes('785d381985140ffa172246d82089adeb7f2eb9c774d961c48f77a4494023afb5') ||
  !cargoMacheteScript.includes('sha256sum -c -') ||
  !cargoMacheteScript.includes('GITHUB_PATH')
) {
  throw new Error(
    'cargo-machete installer must pin version 0.10.1 and verify its SHA-256 checksum',
  );
}

const cargoSemverChecksScriptPath = path.join(
  repo,
  'scripts',
  'install-cargo-semver-checks.sh',
);
if (!fs.existsSync(cargoSemverChecksScriptPath)) {
  throw new Error('scripts/install-cargo-semver-checks.sh is missing');
}
const cargoSemverChecksScript = fs.readFileSync(cargoSemverChecksScriptPath, 'utf8');
if (
  !cargoSemverChecksScript.includes('0.52.0') ||
  !cargoSemverChecksScript.includes(
    '4fc67b86b97db25d0bb8b0b0b90210cdf59289c19af5b2ab75e1f6b6c2afc771',
  ) ||
  !cargoSemverChecksScript.includes('sha256sum -c -') ||
  !cargoSemverChecksScript.includes('GITHUB_PATH')
) {
  throw new Error(
    'cargo-semver-checks installer must pin version 0.52.0 and verify its SHA-256 checksum',
  );
}
const checkSemverPath = path.join(repo, 'scripts', 'check-semver.sh');
if (!fs.existsSync(checkSemverPath)) {
  throw new Error('scripts/check-semver.sh is missing');
}
const checkSemverScript = fs.readFileSync(checkSemverPath, 'utf8');
for (const required of [
  'git tag --points-at HEAD',
  'git describe --tags --abbrev=0 HEAD^',
  'git describe --tags --abbrev=0 HEAD',
  'cargo semver-checks --baseline-rev "$baseline"',
]) {
  if (!checkSemverScript.includes(required)) {
    throw new Error(`check-semver.sh is missing required content: ${required}`);
  }
}

const pssaInstallerPath = path.join(repo, 'scripts', 'install-psscriptanalyzer.ps1');
const pssaLintPath = path.join(repo, 'scripts', 'lint-powershell.ps1');
for (const scriptPath of [pssaInstallerPath, pssaLintPath]) {
  if (!fs.existsSync(scriptPath)) {
    throw new Error(`${path.relative(repo, scriptPath)} is missing`);
  }
}
const pssaInstaller = fs.readFileSync(pssaInstallerPath, 'utf8');
if (
  !pssaInstaller.includes("'1.25.0'") ||
  !pssaInstaller.includes('14e634c828eb98efb9f40b2918ba90f139ed5eccdf663a2a747736d996995d60') ||
  !pssaInstaller.includes('Get-FileHash') ||
  !pssaInstaller.includes('Import-Module')
) {
  throw new Error('PSScriptAnalyzer installer must pin version 1.25.0 and verify its SHA-256 checksum');
}
const pssaLint = fs.readFileSync(pssaLintPath, 'utf8');
if (!pssaLint.includes('install-psscriptanalyzer.ps1') || !pssaLint.includes('Invoke-ScriptAnalyzer')) {
  throw new Error('PowerShell lint script must install PSScriptAnalyzer and run Invoke-ScriptAnalyzer');
}

const codeqlPath = path.join(workflowDir, 'codeql.yml');
if (!fs.existsSync(codeqlPath)) {
  throw new Error('.github/workflows/codeql.yml is missing');
}
const codeql = fs.readFileSync(codeqlPath, 'utf8').replace(/\r\n/g, '\n');
if (!/^\s*schedule:\s*$/m.test(codeql)) {
  throw new Error('codeql workflow must define a schedule trigger');
}
if (!/cron:\s*['"]?\d+\s+\d+\s+\*\s+\*\s+[0-7]['"]?/m.test(codeql)) {
  throw new Error('codeql workflow must define a weekly cron schedule');
}
if (!/^\s+workflow_dispatch:\s*$/m.test(codeql)) {
  throw new Error('codeql workflow must support workflow_dispatch');
}
for (const required of [
  'github/codeql-action/init@',
  'github/codeql-action/analyze@',
  'security-events: write',
  'languages: javascript-typescript',
]) {
  if (!codeql.includes(required)) {
    throw new Error(`codeql workflow is missing required content: ${required}`);
  }
}

const runeSmokePath = path.join(workflowDir, 'rune-smoke.yml');
if (!fs.existsSync(runeSmokePath)) {
  throw new Error('.github/workflows/rune-smoke.yml is missing');
}
const runeSmoke = fs.readFileSync(runeSmokePath, 'utf8').replace(/\r\n/g, '\n');
const runeSmokeTriggers = readTriggers(runeSmoke.split('\n'), 'rune-smoke.yml');
if (
  runeSmokeTriggers.length !== 1 ||
  runeSmokeTriggers[0] !== 'workflow_dispatch'
) {
  throw new Error('rune-smoke workflow must run only on workflow_dispatch');
}
for (const required of [
  'runs-on: windows-latest',
  'run: cargo build --locked',
  'cargo test --locked --manifest-path examples/mote-chat-rune/Cargo.toml -p app',
  'cargo build --locked --manifest-path examples/mote-chat-rune/Cargo.toml',
  'node examples/mote-chat-rune/scripts/e2e-smoke.js --mote-bin target/debug/mote.exe --app-bin examples/mote-chat-rune/target/debug/mote-chat-rune.exe',
]) {
  if (!runeSmoke.includes(required)) {
    throw new Error(`rune-smoke workflow is missing required content: ${required}`);
  }
}
const runeSmokeScriptPath = path.join(
  repo,
  'examples',
  'mote-chat-rune',
  'scripts',
  'e2e-smoke.js',
);
if (!fs.existsSync(runeSmokeScriptPath)) {
  throw new Error('examples/mote-chat-rune/scripts/e2e-smoke.js is missing');
}
const runeSmokeScript = fs.readFileSync(runeSmokeScriptPath, 'utf8');
for (const required of [
  'RUNE_E2E_SMOKE_OK',
  'http-bridge.js',
  'provider-e2e.js',
  'script-send.json',
  'script-cancel.json',
  '--realtime',
  '--tree',
  'MOTE_BRIDGE_TOKEN',
  'echo: hello e2e',
  'slow cancel',
  'chunk0',
  'Cancelled',
]) {
  if (!runeSmokeScript.includes(required)) {
    throw new Error(`Rune end-to-end smoke script is missing required content: ${required}`);
  }
}
for (const fixture of [
  'scripts/fixtures/provider-e2e.js',
  'scripts/fixtures/script-send.json',
  'scripts/fixtures/script-cancel.json',
]) {
  if (!fs.existsSync(path.join(repo, 'examples', 'mote-chat-rune', fixture))) {
    throw new Error(`Rune end-to-end smoke fixture is missing: ${fixture}`);
  }
}

const androidApkPath = path.join(workflowDir, 'android-apk.yml');
if (!fs.existsSync(androidApkPath)) {
  throw new Error('.github/workflows/android-apk.yml is missing');
}
const androidApk = fs.readFileSync(androidApkPath, 'utf8').replace(/\r\n/g, '\n');
const androidApkTriggers = readTriggers(androidApk.split('\n'), 'android-apk.yml');
if (
  androidApkTriggers.length !== 1 ||
  androidApkTriggers[0] !== 'workflow_dispatch'
) {
  throw new Error('android-apk workflow must run only on workflow_dispatch');
}
for (const required of [
  'runs-on: windows-latest',
  'node examples/mote-chat-rune/scripts/android-apk-check.js',
]) {
  if (!androidApk.includes(required)) {
    throw new Error(`android-apk workflow is missing required content: ${required}`);
  }
}
const androidApkScriptPath = path.join(
  repo,
  'examples',
  'mote-chat-rune',
  'scripts',
  'android-apk-check.js',
);
if (!fs.existsSync(androidApkScriptPath)) {
  throw new Error('examples/mote-chat-rune/scripts/android-apk-check.js is missing');
}
const androidApkScript = fs.readFileSync(androidApkScriptPath, 'utf8');
for (const required of [
  "KOTLIN_HOME_VERSION = '2.5.0'",
  'kotlin-compiler-embeddable-2.5.0.jar',
  'kotlin-stdlib-2.5.0.jar',
  'sha256',
  '.rune-pin.json',
  "'install'",
  "'--debug'",
  "'--locked'",
  "'rune-cli'",
  "'android'",
  "'build'",
  "'--abi'",
  "'arm64-v8a'",
  'KOTLIN_HOME',
  'aapt2',
  'apksigner.jar',
  'com.yoimiya.mote',
  'dev.rune.RuneActivity',
  'lib/arm64-v8a/libmote_chat_rune.so',
  'APK Signature Scheme v2',
  'APK Signature Scheme v3',
  'ANDROID_APK_CHECK_OK',
]) {
  if (!androidApkScript.includes(required)) {
    throw new Error(`Android APK check script is missing required content: ${required}`);
  }
}
const androidJarHashes = [
  ...androidApkScript.matchAll(/sha256: '([0-9a-f]{64})'/g),
].map((match) => match[1]);
if (androidJarHashes.length !== 7 || new Set(androidJarHashes).size !== 7) {
  throw new Error('Android APK check script must pin seven unique SHA-256 jar hashes');
}

const dependencyReviewPath = path.join(workflowDir, 'dependency-review.yml');
if (!fs.existsSync(dependencyReviewPath)) {
  throw new Error('.github/workflows/dependency-review.yml is missing');
}
const dependencyReview = fs.readFileSync(dependencyReviewPath, 'utf8').replace(/\r\n/g, '\n');
const dependencyReviewTriggers = readTriggers(dependencyReview.split('\n'), 'dependency-review.yml');
if (
  dependencyReviewTriggers.length !== 1 ||
  dependencyReviewTriggers[0] !== 'pull_request'
) {
  throw new Error('dependency-review workflow must run only on pull_request');
}
if (!dependencyReview.includes('branches: [master]')) {
  throw new Error('dependency-review workflow must target the master branch');
}
const dependencyReviewJobs = readJobs(dependencyReview);
const dependencyReviewJob = dependencyReviewJobs.get('dependency-review');
if (!dependencyReviewJob) {
  throw new Error('dependency-review workflow is missing dependency-review job');
}
const dependencyReviewJobText = dependencyReviewJob.join('\n');
for (const required of [
  'uses: actions/dependency-review-action@bbc44d14a204704ccc493733616cd1e93a0321ec',
  'fail-on-severity: high',
  'timeout-minutes: 10',
]) {
  if (!dependencyReviewJobText.includes(required)) {
    throw new Error(`dependency-review workflow is missing required content: ${required}`);
  }
}

const securityPath = path.join(workflowDir, 'security.yml');
if (!fs.existsSync(securityPath)) {
  throw new Error('.github/workflows/security.yml is missing');
}
const security = fs.readFileSync(securityPath, 'utf8').replace(/\r\n/g, '\n');
if (!/^\s*schedule:\s*$/m.test(security)) {
  throw new Error('security workflow must define a schedule trigger');
}
if (!/cron:\s*['"]?\d+\s+\d+\s+\*\s+\*\s+[0-7]['"]?/m.test(security)) {
  throw new Error('security workflow must define a weekly cron schedule');
}
if (!/^\s+workflow_dispatch:\s*$/m.test(security)) {
  throw new Error('security workflow must support workflow_dispatch');
}
for (const required of [
  'cargo audit',
  'cargo deny --locked check all',
  'bash scripts/install-cargo-machete.sh',
  'run: cargo machete --skip-target-dir',
  'bash scripts/install-cargo-semver-checks.sh',
  'run: bash scripts/check-semver.sh',
  'node tests/workflow-pins.js',
  'node tests/repo-consistency.js',
  'node tests/audit-version-drift.js',
  'node scripts/audit-version-drift.js --output version-drift.md',
  'bash scripts/install-gitleaks.sh',
  'gitleaks git --redact --no-banner --exit-code 1 .',
]) {
  if (!security.includes(required)) {
    throw new Error(`security workflow is missing command: ${required}`);
  }
}
const versionDriftJob = readJobs(security).get('version-drift');
if (!versionDriftJob) throw new Error('security workflow is missing version-drift job');
const versionDriftText = versionDriftJob.join('\n');
for (const required of [
  'GH_TOKEN: ${{ github.token }}',
  'node scripts/audit-version-drift.js --output version-drift.md',
  'GITHUB_STEP_SUMMARY',
  'if: always()',
]) {
  if (!versionDriftText.includes(required)) {
    throw new Error(`security version-drift job is missing required content: ${required}`);
  }
}
const versionDriftScriptPath = path.join(repo, 'scripts', 'audit-version-drift.js');
if (!fs.existsSync(versionDriftScriptPath)) {
  throw new Error('scripts/audit-version-drift.js is missing');
}
const versionDriftScript = fs.readFileSync(versionDriftScriptPath, 'utf8');
for (const required of [
  'cargo update --dry-run',
  '.node-version',
  'rust-toolchain.toml',
  'scripts/install-',
  'Update hints',
  'Pinned versions',
  'Audit errors',
  'parseWorkflowActionPins',
  'selectLatestActionVersion',
  'evaluateActionPin',
  'parseAndroidApkKotlinPins',
  'parseMavenStableVersion',
  'Kotlin APK check jar checksums',
  'Kotlin compiler (Android APK check)',
  'maven-metadata.xml',
  '/releases/latest',
  '/tags?per_page=100',
  'workflow action',
  'nonVersionActionCommentAllowlist',
  'dtolnay/rust-toolchain',
  'taiki-e/install-action',
  'must have a parseable # v<version> comment',
]) {
  if (!versionDriftScript.includes(required)) {
    throw new Error(`audit-version-drift.js is missing required content: ${required}`);
  }
}
const versionDriftTestPath = path.join(repo, 'tests', 'audit-version-drift.js');
if (!fs.existsSync(versionDriftTestPath)) {
  throw new Error('tests/audit-version-drift.js is missing');
}
const versionDriftTest = fs.readFileSync(versionDriftTestPath, 'utf8');
for (const required of [
  'parseWorkflowActionPins',
  'selectLatestActionVersion',
  'evaluateActionPin',
  'workflow action',
  'nonVersionActionCommentAllowlist',
  'missing comment',
  'non-SHA ref',
  'parseAndroidApkKotlinPins',
  'parseMavenStableVersion',
  'duplicate hash',
  'compiler URL version mismatch',
  'wrong jar count',
]) {
  if (!versionDriftTest.includes(required)) {
    throw new Error(`audit-version-drift helper tests are missing required content: ${required}`);
  }
}
for (const [file, workflow] of [
  ['ci.yml', ciWorkflow],
  ['security.yml', security],
]) {
  const denyJob = readJobs(workflow).get('deny');
  if (!denyJob) throw new Error(`${file}: deny job is missing`);
  const denyText = denyJob.join('\n');
  for (const required of [
    'fetch-depth: 0',
    'bash scripts/install-cargo-machete.sh',
    'run: cargo machete --skip-target-dir',
    'bash scripts/install-cargo-semver-checks.sh',
    'run: bash scripts/check-semver.sh',
  ]) {
    if (!denyText.includes(required)) {
      throw new Error(`${file}: deny job is missing required content: ${required}`);
    }
  }
}

const denyConfigPath = path.join(repo, 'deny.toml');
if (!fs.existsSync(denyConfigPath)) {
  throw new Error('deny.toml is missing');
}
const denyConfig = fs.readFileSync(denyConfigPath, 'utf8').replace(/\r\n/g, '\n');
for (const required of [
  '[graph]',
  'targets = []',
  '[advisories]',
  'db-urls = ["https://github.com/rustsec/advisory-db"]',
  'ignore = []',
  '[bans]',
  'multiple-versions = "deny"',
  'wildcards = "deny"',
  'highlight = "all"',
  'skip = []',
  'skip-tree = []',
  '[licenses]',
  'version = 2',
  '[sources]',
  'unknown-registry = "deny"',
  'unknown-git = "deny"',
  'allow-registry = ["https://github.com/rust-lang/crates.io-index"]',
  'allow-git = []',
]) {
  if (!denyConfig.includes(required)) {
    throw new Error(`deny.toml is missing pinned policy setting: ${required}`);
  }
}

const cargoLockPath = path.join(repo, 'Cargo.lock');
if (!fs.existsSync(cargoLockPath)) {
  throw new Error('Cargo.lock is missing');
}
const cargoLock = fs.readFileSync(cargoLockPath, 'utf8').replace(/\r\n/g, '\n');
if (!/^version = 4$/m.test(cargoLock)) {
  throw new Error('Cargo.lock must use lockfile version 4');
}
const cargoToml = fs.readFileSync(path.join(repo, 'Cargo.toml'), 'utf8').replace(/\r\n/g, '\n');
const cargoVersionMatch = cargoToml.match(/^version\s*=\s*"([^"]+)"\s*$/m);
if (!cargoVersionMatch) throw new Error('Cargo.toml version is missing');
const lockPackages = cargoLock.split(/^\[\[package\]\]\s*$/m).slice(1);
if (lockPackages.length === 0) throw new Error('Cargo.lock has no packages');
const lockPackageKeys = new Set();
let lockRootPackages = 0;
for (const block of lockPackages) {
  const nameMatch = block.match(/^name = "([^"]+)"\s*$/m);
  const versionMatch = block.match(/^version = "([^"]+)"\s*$/m);
  const sourceMatch = block.match(/^source = "([^"]+)"\s*$/m);
  const checksumMatch = block.match(/^checksum = "([0-9a-f]{64})"\s*$/m);
  if (!nameMatch || !versionMatch) {
    throw new Error('Cargo.lock package entry is missing name or version');
  }
  const key = `${nameMatch[1]}@${versionMatch[1]}`;
  if (lockPackageKeys.has(key)) {
    throw new Error(`Cargo.lock contains duplicate package ${key}`);
  }
  lockPackageKeys.add(key);
  if (nameMatch[1] === 'mote') {
    lockRootPackages += 1;
    if (lockRootPackages > 1) throw new Error('Cargo.lock contains multiple root mote packages');
    if (versionMatch[1] !== cargoVersionMatch[1]) {
      throw new Error(
        `Cargo.lock root version ${versionMatch[1]} does not match Cargo.toml ${cargoVersionMatch[1]}`,
      );
    }
    if (sourceMatch) throw new Error('Cargo.lock root package must not declare a source');
    if (checksumMatch) throw new Error('Cargo.lock root package must not declare a checksum');
    continue;
  }
  if (
    !sourceMatch ||
    sourceMatch[1] !== 'registry+https://github.com/rust-lang/crates.io-index'
  ) {
    throw new Error(
      `Cargo.lock package ${key} must come exclusively from the crates.io registry`,
    );
  }
  if (!checksumMatch) {
    throw new Error(`Cargo.lock package ${key} is missing a valid SHA-256 checksum`);
  }
}
if (lockRootPackages !== 1) throw new Error('Cargo.lock must contain exactly one root mote package');

// cargo fmt and cargo audit do not accept --locked and never modify Cargo.lock.
const lockedCargoSubcommands = ['build', 'test', 'clippy', 'llvm-cov', 'deny', 'metadata'];
const lockedCargoPattern = new RegExp(
  `\\bcargo\\s+(?:${lockedCargoSubcommands.join('|')})\\b`,
);
for (const file of files) {
  const lines = fs.readFileSync(path.join(workflowDir, file), 'utf8').split(/\r?\n/);
  lines.forEach((line, index) => {
    if (lockedCargoPattern.test(line) && !line.includes('--locked')) {
      throw new Error(`${file}:${index + 1}: Cargo command must use --locked: ${line.trim()}`);
    }
  });
}
const lockedScriptChecks = {
  'scripts/package.sh': [
    'cargo build --release --locked',
    'cargo build --release --locked --target "$target"',
  ],
  'scripts/package.ps1': [
    'cargo build --release --locked',
    'cargo build --release --locked --target $target',
  ],
  'scripts/preflight.js': [
    "'cargo clippy --locked --all-targets -- -D warnings'",
    "args: ['clippy', '--locked', '--all-targets', '--', '-D', 'warnings']",
    "'cargo test --locked'",
    "args: ['test', '--locked']",
    "'cargo build --release --locked'",
    "args: ['build', '--release', '--locked']",
  ],
  'scripts/verify-reproducible.js': ["'build', '--release', '--locked'"],
  'scripts/generate-sbom.js': ["'metadata', '--format-version', '1', '--locked'"],
};
for (const [relativePath, required] of Object.entries(lockedScriptChecks)) {
  const scriptPath = path.join(repo, relativePath);
  if (!fs.existsSync(scriptPath)) throw new Error(`${relativePath} is missing`);
  const script = fs.readFileSync(scriptPath, 'utf8');
  for (const expected of required) {
    if (!script.includes(expected)) {
      throw new Error(`${relativePath} must use locked Cargo command: ${expected}`);
    }
  }
}

const gitattributesPath = path.join(repo, '.gitattributes');
if (!fs.existsSync(gitattributesPath)) {
  throw new Error('.gitattributes is missing');
}
const gitattributes = fs.readFileSync(gitattributesPath, 'utf8').replace(/\r\n/g, '\n');
for (const required of [
  '* text=auto eol=lf',
  '.node-version text eol=lf',
  '*.sh text eol=lf',
  '*.js text eol=lf',
  '*.mjs text eol=lf',
  '*.rs text eol=lf',
  '*.toml text eol=lf',
  '*.yml text eol=lf',
  '*.yaml text eol=lf',
  '*.json text eol=lf',
  '*.md text eol=lf',
  '*.ps1 text eol=lf',
  '*.ts text eol=lf',
  '*.lock text eol=lf',
]) {
  if (!gitattributes.split('\n').includes(required)) {
    throw new Error(`.gitattributes is missing required LF rule: ${required}`);
  }
}

const lineEndingExtensions = [
  '.node-version',
  '.sh',
  '.js',
  '.mjs',
  '.rs',
  '.toml',
  '.yml',
  '.yaml',
  '.json',
  '.md',
  '.ps1',
  '.ts',
  '.lock',
];
const trackedFiles = execFileSync('git', ['ls-files', '-z'], {
  cwd: repo,
  encoding: 'utf8',
})
  .split('\0')
  .filter(Boolean);
let checkedLineEndingFiles = 0;
for (const file of trackedFiles) {
  if (!lineEndingExtensions.some((extension) => file.endsWith(extension))) continue;
  const contents = fs.readFileSync(path.join(repo, file));
  if (contents.includes(0x0d)) {
    throw new Error(`${file} must use LF line endings`);
  }
  checkedLineEndingFiles += 1;
}
if (checkedLineEndingFiles === 0) throw new Error('no tracked text files checked for line endings');

if (pinned === 0) throw new Error('no pinned actions found');
if (jobs === 0) throw new Error('no jobs found');
console.log(
  `WORKFLOW_POLICY_TEST_OK (${pinned} action uses, ${jobs} jobs, ${dependabotUpdates.length} dependabot updates)`,
);
