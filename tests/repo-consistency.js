// Repository consistency policy: release version examples, toolchains and installer pins.
const fs = require('node:fs');
const path = require('node:path');

const repo = path.resolve(__dirname, '..');
const read = (relativePath) =>
  fs.readFileSync(path.join(repo, relativePath), 'utf8').replace(/\r\n/g, '\n');
const fail = (message) => {
  throw new Error(message);
};

const cargoToml = read('Cargo.toml');
const versionMatch = cargoToml.match(/^version\s*=\s*"([^"]+)"\s*$/m);
if (!versionMatch) fail('Cargo.toml version is missing');
const version = versionMatch[1];
const tag = `v${version}`;

const cargoLock = read('Cargo.lock');
const lockVersion = cargoLock.match(/\[\[package\]\]\s+name = "mote"\s+version = "([^"]+)"/);
if (!lockVersion || lockVersion[1] !== version) {
  fail(`Cargo.lock mote version does not match Cargo.toml ${version}`);
}

const changelog = read('CHANGELOG.md');
const changelogVersions = [...changelog.matchAll(/^##\s+([^\s]+)(?:\s|$)/gm)].map(
  (match) => match[1],
);
if (changelogVersions.length === 0) fail('CHANGELOG.md has no version sections');
if (changelogVersions[0] !== version) {
  fail(`CHANGELOG.md latest version ${changelogVersions[0]} does not match Cargo.toml ${version}`);
}
if (new Set(changelogVersions).size !== changelogVersions.length) {
  fail('CHANGELOG.md has duplicate version sections');
}

const readme = read('README.md');
if (!readme.includes(`"version":"${version}"`)) {
  fail(`README.md hello example must show version ${version}`);
}

function requireTagExamples(pattern, label) {
  const matches = [...readme.matchAll(pattern)];
  if (matches.length === 0) fail(`README.md is missing ${label} examples`);
  for (const match of matches) {
    if (match[1] !== tag) {
      fail(`README.md ${label} example uses ${match[1]}, expected ${tag}`);
    }
  }
}

requireTagExamples(/gh release download (v\d+\.\d+\.\d+)/g, 'release download');
requireTagExamples(
  /node scripts\/verify-release\.js release-artifacts --version (v\d+\.\d+\.\d+)/g,
  'verify-release',
);
requireTagExamples(/gh attestation verify mote-(v\d+\.\d+\.\d+)-/g, 'attestation verify');
requireTagExamples(/node scripts\/install\.js --version (v\d+\.\d+\.\d+)/g, 'installer');

const nodeVersion = read('.node-version').trim();
if (!/^\d+\.\d+\.\d+$/.test(nodeVersion)) {
  fail(`.node-version must be a pinned x.y.z version, got ${nodeVersion || 'empty'}`);
}
const nodeMention = readme.match(/Node\.js `([^`]+)`/);
if (!nodeMention || nodeMention[1] !== nodeVersion) {
  fail(`README.md Node.js version does not match .node-version ${nodeVersion}`);
}
if (!readme.includes(`\`.node-version\` pins the same \`${nodeVersion}\` version`)) {
  fail(`README.md .node-version example does not match ${nodeVersion}`);
}

const rustToolchain = read('rust-toolchain.toml');
const channelMatch = rustToolchain.match(/^channel\s*=\s*"([^"]+)"\s*$/m);
if (!channelMatch) fail('rust-toolchain.toml channel is missing');
const channel = channelMatch[1];
if (!readme.includes(`pin Rust to \`${channel}\``)) {
  fail(`README.md Rust toolchain mention does not match rust-toolchain.toml ${channel}`);
}
if (!readme.includes(`\`rust-toolchain.toml\` pins the same \`${channel}\` channel`)) {
  fail(`README.md rust-toolchain.toml explanation does not match ${channel}`);
}
const rustVersionMatch = cargoToml.match(/^rust-version\s*=\s*"([^"]+)"\s*$/m);
if (!rustVersionMatch) fail('Cargo.toml rust-version is missing');
const msrv =
  rustVersionMatch[1].split('.').length === 2
    ? `${rustVersionMatch[1]}.0`
    : rustVersionMatch[1];
if (!readme.includes(`\`msrv\` job pinned to Rust \`${msrv}\``)) {
  fail(`README.md MSRV mention does not match Cargo.toml rust-version ${msrv}`);
}

const installers = [
  { file: 'scripts/install-actionlint.sh', mention: (v) => `\`actionlint\` v${v}` },
  { file: 'scripts/install-zizmor.sh', mention: (v) => `\`zizmor\` v${v}` },
  { file: 'scripts/install-gitleaks.sh', mention: (v) => `gitleaks v${v}` },
  { file: 'scripts/install-cargo-machete.sh', mention: (v) => `\`cargo-machete\` v${v}` },
  {
    file: 'scripts/install-cargo-semver-checks.sh',
    mention: (v) => `\`cargo-semver-checks\` v${v}`,
  },
  { file: 'scripts/install-psscriptanalyzer.ps1', mention: (v) => `PSScriptAnalyzer v${v}` },
];
for (const { file, mention } of installers) {
  const text = read(file);
  const installerVersion = text.match(
    /^(?:version=|\$version\s*=\s*)["']([0-9]+\.[0-9]+\.[0-9]+)["']/m,
  );
  const installerHash = text.match(/^(?:sha256=|\$sha256\s*=\s*)["']([0-9a-f]{64})["']/m);
  if (!installerVersion) fail(`${file} must pin an x.y.z version`);
  if (!installerHash) fail(`${file} must pin a 64-char SHA-256 checksum`);
  if (!readme.includes(mention(installerVersion[1]))) {
    fail(`${file} version ${installerVersion[1]} does not match README.md`);
  }
}

const workflowDir = path.join(repo, '.github', 'workflows');
const workflowFiles = fs
  .readdirSync(workflowDir)
  .filter((name) => name.endsWith('.yml') || name.endsWith('.yaml'));
const workflowToolVersions = new Map();
for (const file of workflowFiles) {
  const text = read(path.join('.github', 'workflows', file));
  for (const match of text.matchAll(
    /^\s+tool:\s*([a-z0-9-]+)@([0-9]+\.[0-9]+\.[0-9]+)\s*$/gm,
  )) {
    const [, tool, toolVersion] = match;
    const previous = workflowToolVersions.get(tool);
    if (previous && previous !== toolVersion) {
      fail(`workflow tool ${tool} is pinned to both ${previous} and ${toolVersion}`);
    }
    workflowToolVersions.set(tool, toolVersion);
  }
}
for (const [tool, toolVersion] of workflowToolVersions) {
  if (!readme.includes(`\`${tool}\` v${toolVersion}`)) {
    fail(`README.md missing workflow tool pin \`${tool}\` v${toolVersion}`);
  }
}
for (const tool of ['cargo-audit', 'cargo-deny']) {
  const toolVersion = workflowToolVersions.get(tool);
  if (!toolVersion) fail(`no workflow pins ${tool}`);
  if (!readme.includes(`cargo install ${tool} --version ${toolVersion} --locked`)) {
    fail(`README.md cargo install example for ${tool} does not match ${toolVersion}`);
  }
}

const runeCargo = read('examples/mote-chat-rune/Cargo.toml');
const runeRevs = [...runeCargo.matchAll(
  /^rune(?:-kit|-theme-opencode)? = \{ git = "https:\/\/github\.com\/anomalyco\/rune", rev = "([0-9a-f]{40})"/gm,
)].map((match) => match[1]);
if (runeRevs.length !== 3 || new Set(runeRevs).size !== 1) {
  fail('examples/mote-chat-rune/Cargo.toml must pin rune, rune-kit and rune-theme-opencode to one 40-char rev');
}
const runePin = JSON.parse(read('examples/mote-chat-rune/.rune-pin.json'));
if (
  runePin.repo !== 'https://github.com/anomalyco/rune' ||
  runePin.rev !== runeRevs[0] ||
  !Array.isArray(runePin.required_patches) ||
  runePin.required_patches.length !== 0
) {
  fail('examples/mote-chat-rune/.rune-pin.json does not match the workspace Rune pin');
}

const androidApkScript = read('examples/mote-chat-rune/scripts/android-apk-check.js');
const kotlinVersionMatch = androidApkScript.match(
  /const KOTLIN_HOME_VERSION = '([0-9]+\.[0-9]+\.[0-9]+)';/,
);
if (!kotlinVersionMatch) {
  fail('android-apk-check.js must pin KOTLIN_HOME_VERSION as x.y.z');
}
const kotlinVersion = kotlinVersionMatch[1];
const kotlinJars = [...androidApkScript.matchAll(
  /file:\s*'([^']+)',\s*url:\s*'(https:\/\/repo1\.maven\.org\/maven2\/[^']+\.jar)',\s*sha256:\s*'([0-9a-f]{64})'/g,
)].map((match) => ({ file: match[1], url: match[2], sha256: match[3] }));
if (kotlinJars.length !== 7) {
  fail(`android-apk-check.js must pin 7 Maven jars, found ${kotlinJars.length}`);
}
for (const key of ['file', 'url', 'sha256']) {
  if (new Set(kotlinJars.map((jar) => jar[key])).size !== kotlinJars.length) {
    fail(`android-apk-check.js has duplicate Kotlin jar ${key}`);
  }
}
const kotlinCompilerJar = kotlinJars.find((jar) =>
  jar.file.includes('kotlin-compiler-embeddable'),
);
if (
  !kotlinCompilerJar ||
  !kotlinCompilerJar.url.includes(
    `/kotlin-compiler-embeddable/${kotlinVersion}/kotlin-compiler-embeddable-${kotlinVersion}.jar`,
  )
) {
  fail('android-apk-check.js compiler jar URL does not match KOTLIN_HOME_VERSION');
}
for (const suffix of ['kotlin-stdlib.jar', 'kotlin-reflect.jar', 'kotlin-script-runtime.jar']) {
  const jar = kotlinJars.find((entry) => entry.file.endsWith(suffix));
  if (!jar || !jar.url.includes(`/${kotlinVersion}/${suffix.replace('.jar', `-${kotlinVersion}.jar`)}`)) {
    fail(`android-apk-check.js ${suffix} URL does not match KOTLIN_HOME_VERSION ${kotlinVersion}`);
  }
}
if (!readme.includes(`Kotlin ${kotlinVersion}`)) {
  fail(`README.md Kotlin Android check version does not match ${kotlinVersion}`);
}
const runeReadme = read('examples/mote-chat-rune/README.md');
if (!runeReadme.includes(`Kotlin ${kotlinVersion}`)) {
  fail(`examples/mote-chat-rune/README.md Kotlin version does not match ${kotlinVersion}`);
}

console.log('REPO_CONSISTENCY_TEST_OK');
