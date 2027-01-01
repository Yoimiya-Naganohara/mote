// Unit tests for scripts/audit-version-drift.js helpers (no network access).
const {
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
} = require('../scripts/audit-version-drift.js');

const sha = 'a'.repeat(64);

if (normalizeVersion('v1.2.3') !== '1.2.3') {
  throw new Error('normalizeVersion must strip a leading v');
}
if (compareVersions('1.2.3', '1.2.4') !== -1) {
  throw new Error('compareVersions must order patch versions');
}
if (compareVersions('1.10.0', '1.9.9') !== 1) {
  throw new Error('compareVersions must compare numeric components');
}
if (compareVersions('v2.0.0', '2.0.0') !== 0) {
  throw new Error('compareVersions must treat v2.0.0 and 2.0.0 as equal');
}

const workflowPins = parseWorkflowToolPins(
  [
    '      - uses: taiki-e/install-action@abc',
    '        with:',
    '          tool: cargo-audit@0.23.0',
    '          checksum: true',
    '          tool: cargo-deny@0.22.3',
  ].join('\n'),
);
if (workflowPins.get('cargo-audit') !== '0.23.0' || workflowPins.get('cargo-deny') !== '0.22.3') {
  throw new Error('parseWorkflowToolPins must collect every tool pin');
}
let duplicatePinRejected = false;
try {
  parseWorkflowToolPins('  tool: cargo-audit@0.23.0\n  tool: cargo-audit@0.22.3\n');
} catch {
  duplicatePinRejected = true;
}
if (!duplicatePinRejected) {
  throw new Error('parseWorkflowToolPins must reject conflicting tool pins');
}

const shellInstaller = parseInstallerScript(`version="1.2.3"\nsha256="${sha}"\n`);
if (shellInstaller.version !== '1.2.3' || shellInstaller.sha256 !== sha) {
  throw new Error('parseInstallerScript must parse shell version and checksum pins');
}
const powershellInstaller = parseInstallerScript(`$version = '1.25.0'\n$sha256 = '${sha}'\n`);
if (powershellInstaller.version !== '1.25.0' || powershellInstaller.sha256 !== sha) {
  throw new Error('parseInstallerScript must parse PowerShell version and checksum pins');
}
let missingChecksumRejected = false;
try {
  parseInstallerScript('version="1.2.3"\n');
} catch {
  missingChecksumRejected = true;
}
if (!missingChecksumRejected) {
  throw new Error('parseInstallerScript must require a 64-char SHA-256 pin');
}

const cargoUpdates = parseCargoDryRun(
  [
    '\u001b[32mUpdating\u001b[0m crates.io index',
    'Updating serde_json v1.0.157 -> v1.0.158',
    'Adding new-crate v1.0.0',
    'Removing old-crate v2.0.0',
    'Locking 2 packages to highest Rust 1.88 compatible versions',
    'warning: not updating lockfile due to dry run',
  ].join('\n'),
);
const expectedUpdates = [
  'Updating serde_json v1.0.157 -> v1.0.158',
  'Adding new-crate v1.0.0',
  'Removing old-crate v2.0.0',
];
if (JSON.stringify(cargoUpdates) !== JSON.stringify(expectedUpdates)) {
  throw new Error(`parseCargoDryRun returned unexpected updates: ${JSON.stringify(cargoUpdates)}`);
}
if (parseCargoDryRun('').length !== 0) {
  throw new Error('parseCargoDryRun must ignore empty output');
}

const report = renderReport({
  generatedAt: '2027-01-01T00:00:00.000Z',
  updates: ['workflow tool shellcheck: 0.12.0 -> 0.13.0'],
  checks: [
    { label: 'workflow tool `shellcheck`', pinned: '0.12.0', latest: '0.13.0', upToDate: false },
    { label: 'rust-toolchain.toml', pinned: '1.101.0', latest: '1.101.0', upToDate: true },
  ],
  errors: ['cargo update --dry-run exited with 1'],
});
for (const required of [
  '# Dependency and tool version drift audit',
  'Generated at 2027-01-01T00:00:00.000Z.',
  '- workflow tool shellcheck: 0.12.0 -> 0.13.0',
  '- workflow tool `shellcheck`: pinned 0.12.0, latest 0.13.0 (update available)',
  '- rust-toolchain.toml: pinned 1.101.0, latest 1.101.0 (up to date)',
  '## Audit errors',
  '- cargo update --dry-run exited with 1',
]) {
  if (!report.includes(required)) {
    throw new Error(`renderReport is missing required content: ${required}`);
  }
}
const cleanReport = renderReport({
  generatedAt: '2027-01-01T00:00:00.000Z',
  updates: [],
  checks: [],
  errors: [],
});
if (!cleanReport.includes('No Cargo.lock updates or pinned version drift detected.')) {
  throw new Error('renderReport must describe a clean audit');
}
if (cleanReport.includes('## Audit errors')) {
  throw new Error('renderReport must omit the errors section when there are no errors');
}

const actionShaA = '1'.repeat(40);
const actionShaB = '2'.repeat(40);
const actionShaC = '3'.repeat(40);
const actionShaD = '4'.repeat(40);
const actionPins = parseWorkflowActionPins(
  [
    `      - uses: actions/checkout@${actionShaA} # v7.0.1`,
    `        uses: github/codeql-action/init@${actionShaB} # v4`,
    `        uses: github/codeql-action/analyze@${actionShaB} # v4`,
    `      - uses: dtolnay/rust-toolchain@${actionShaC} # 1.101.0`,
    `      - uses: taiki-e/install-action@${actionShaD} # cargo-audit`,
    '      - uses: ./local-action',
  ].join('\n'),
);
if (actionPins.length !== 4) {
  throw new Error(`parseWorkflowActionPins must dedupe SHA pins, got ${actionPins.length}`);
}
if (
  Object.keys(nonVersionActionCommentAllowlist).sort().join(',') !==
  'dtolnay/rust-toolchain,taiki-e/install-action'
) {
  throw new Error('non-version action comment allowlist must stay narrowly controlled');
}
for (const [sampleLine, label] of [
  [`      - uses: actions/checkout@${actionShaA}`, 'missing comment'],
  [`      - uses: actions/checkout@${actionShaA} # 7.0.1`, 'missing v prefix'],
  [`      - uses: actions/checkout@${actionShaA} # v7.0.1 extra`, 'extra comment text'],
  [`      - uses: dtolnay/rust-toolchain@${actionShaC} # toolchain`, 'malformed allowlisted comment'],
  [`      - uses: taiki-e/install-action@${actionShaD} # Bad Tool Name`, 'malformed allowlisted tool comment'],
  ['      - uses: actions/checkout@main # v7.0.1', 'non-SHA ref'],
]) {
  let rejected = false;
  try {
    parseWorkflowActionPins(sampleLine);
  } catch {
    rejected = true;
  }
  if (!rejected) {
    throw new Error(`parseWorkflowActionPins must reject ${label}: ${sampleLine}`);
  }
}
const checkoutPin = actionPins.find((pin) => pin.repository === 'actions/checkout');
const codeqlPin = actionPins.find((pin) => pin.repository === 'github/codeql-action');
const rustToolchainPin = actionPins.find((pin) => pin.repository === 'dtolnay/rust-toolchain');
const installActionPin = actionPins.find((pin) => pin.repository === 'taiki-e/install-action');
if (!checkoutPin || checkoutPin.sha !== actionShaA || checkoutPin.version !== '7.0.1') {
  throw new Error('parseWorkflowActionPins must parse full semver action comments');
}
if (!codeqlPin || codeqlPin.sha !== actionShaB || codeqlPin.version !== '4') {
  throw new Error('parseWorkflowActionPins must parse major-only action comments');
}
if (!rustToolchainPin || rustToolchainPin.version !== null) {
  throw new Error('parseWorkflowActionPins must not treat toolchain versions as action versions');
}
if (!installActionPin || installActionPin.version !== null) {
  throw new Error('parseWorkflowActionPins must handle tool-name comments without versions');
}
let conflictingActionRejected = false;
try {
  parseWorkflowActionPins(
    `uses: actions/checkout@${actionShaA} # v7.0.1\nuses: actions/checkout@${actionShaA} # v7.0.0\n`,
  );
} catch {
  conflictingActionRejected = true;
}
if (!conflictingActionRejected) {
  throw new Error('parseWorkflowActionPins must reject conflicting version comments');
}

const checkoutLatest = selectLatestActionVersion({
  releaseTag: 'v7.0.1',
  tags: [
    { name: 'v7.0.1', sha: actionShaA },
    { name: 'v7', sha: actionShaA },
    { name: 'v6.0.0', sha: actionShaB },
  ],
});
if (
  checkoutLatest.version !== '7.0.1' ||
  checkoutLatest.tag !== 'v7.0.1' ||
  checkoutLatest.sha !== actionShaA
) {
  throw new Error('selectLatestActionVersion must use a semver release tag');
}
const codeqlLatest = selectLatestActionVersion({
  releaseTag: 'codeql-bundle-v2.27.7',
  tags: [
    { name: 'v4.39.6', sha: actionShaB },
    { name: 'v4.39.7', sha: actionShaA },
    { name: 'v4', sha: actionShaA },
  ],
});
if (
  codeqlLatest.version !== '4.39.7' ||
  codeqlLatest.tag !== 'v4.39.7' ||
  codeqlLatest.sha !== actionShaA
) {
  throw new Error('selectLatestActionVersion must fall back to the highest semver tag');
}
const branchLatest = selectLatestActionVersion({
  releaseTag: 'v1',
  tags: [{ name: 'v1', sha: actionShaC }],
});
if (
  branchLatest.version !== null ||
  branchLatest.tag !== 'v1' ||
  branchLatest.sha !== actionShaC
) {
  throw new Error('selectLatestActionVersion must retain major-only release tags for SHA checks');
}
const uncachedLatest = selectLatestActionVersion({
  releaseTag: 'v2.91.14',
  tags: [{ name: 'zola', sha: actionShaD }],
});
if (uncachedLatest.version !== '2.91.14' || uncachedLatest.sha !== null) {
  throw new Error('selectLatestActionVersion must report a missing tag SHA for later resolution');
}

const upToDateAction = evaluateActionPin(checkoutPin, {
  tags: [{ name: 'v7.0.1', sha: actionShaA }],
  latest: { version: '7.0.1', tag: 'v7.0.1', sha: actionShaA },
});
if (!upToDateAction.upToDate || upToDateAction.update !== null) {
  throw new Error('evaluateActionPin must accept an up-to-date full semver pin');
}
const outdatedAction = evaluateActionPin(
  { repository: 'actions/checkout', sha: actionShaB, version: '7.0.0', comment: 'v7.0.0' },
  {
    tags: [{ name: 'v7.0.1', sha: actionShaA }],
    latest: { version: '7.0.1', tag: 'v7.0.1', sha: actionShaA },
  },
);
if (
  outdatedAction.upToDate ||
  outdatedAction.update !== 'workflow action actions/checkout: 7.0.0 -> 7.0.1'
) {
  throw new Error('evaluateActionPin must report a lagging full semver pin');
}
const movedMajorAction = evaluateActionPin(
  { repository: 'github/codeql-action', sha: actionShaB, version: '4', comment: 'v4' },
  {
    tags: [
      { name: 'v4.39.6', sha: actionShaB },
      { name: 'v4.39.7', sha: actionShaA },
      { name: 'v4', sha: actionShaA },
    ],
    latest: { version: '4.39.7', tag: 'v4.39.7', sha: actionShaA },
  },
);
if (
  movedMajorAction.upToDate ||
  movedMajorAction.pinned !== '4.39.6' ||
  movedMajorAction.latest !== '4.39.7' ||
  !movedMajorAction.update.includes('github/codeql-action')
) {
  throw new Error('evaluateActionPin must resolve major-only comments through matching tags');
}
const movedMajorWithoutTag = evaluateActionPin(
  { repository: 'github/codeql-action', sha: actionShaB, version: '4', comment: 'v4' },
  { tags: [], latest: { version: '5.0.0', tag: 'v5.0.0', sha: actionShaA } },
);
if (
  movedMajorWithoutTag.upToDate ||
  movedMajorWithoutTag.pinned !== '4' ||
  movedMajorWithoutTag.latest !== '5.0.0'
) {
  throw new Error('evaluateActionPin must fall back to major comparison when no tag matches');
}
const shaOnlyAction = evaluateActionPin(
  { repository: 'taiki-e/install-action', sha: actionShaD, version: null, comment: 'cargo-audit' },
  {
    tags: [{ name: 'zola', sha: actionShaC }],
    latest: { version: '2.91.14', tag: 'v2.91.14', sha: actionShaA },
  },
);
if (
  shaOnlyAction.upToDate ||
  shaOnlyAction.pinned !== actionShaD.slice(0, 12) ||
  shaOnlyAction.latest !== '2.91.14' ||
  !shaOnlyAction.update.includes('v2.91.14')
) {
  throw new Error('evaluateActionPin must compare SHA pins without version comments');
}
const shaOnlyCurrent = evaluateActionPin(
  { repository: 'taiki-e/install-action', sha: actionShaA, version: null, comment: 'cargo-audit' },
  {
    tags: [],
    latest: { version: '2.91.14', tag: 'v2.91.14', sha: actionShaA },
  },
);
if (!shaOnlyCurrent.upToDate) {
  throw new Error('evaluateActionPin must accept a current SHA-only pin');
}
const mismatchedSha = evaluateActionPin(checkoutPin, {
  tags: [{ name: 'v7.0.1', sha: actionShaB }],
  latest: { version: '7.0.1', tag: 'v7.0.1', sha: actionShaB },
});
if (mismatchedSha.upToDate || !mismatchedSha.update.includes('7.0.1')) {
  throw new Error('evaluateActionPin must flag SHA pin mismatches against the latest tag');
}

const jarFixture = (version, overrides = {}) =>
  [
    `const KOTLIN_HOME_VERSION = '${version}';`,
    'const kotlinJars = [',
    `  { file: 'compiler/kotlin-compiler-embeddable-${version}.jar',`,
    `    url: 'https://repo1.maven.org/maven2/org/jetbrains/kotlin/kotlin-compiler-embeddable/${version}/kotlin-compiler-embeddable-${version}.jar',`,
    `    sha256: '${overrides.compiler ?? '1'.repeat(64)}' },`,
    `  { file: 'lib/kotlin-stdlib.jar',`,
    `    url: 'https://repo1.maven.org/maven2/org/jetbrains/kotlin/kotlin-stdlib/${version}/kotlin-stdlib-${version}.jar',`,
    `    sha256: '${'2'.repeat(64)}' },`,
    `  { file: 'lib/kotlin-reflect.jar',`,
    `    url: 'https://repo1.maven.org/maven2/org/jetbrains/kotlin/kotlin-reflect/${version}/kotlin-reflect-${version}.jar',`,
    `    sha256: '${'3'.repeat(64)}' },`,
    `  { file: 'lib/kotlin-script-runtime.jar',`,
    `    url: 'https://repo1.maven.org/maven2/org/jetbrains/kotlin/kotlin-script-runtime/${version}/kotlin-script-runtime-${version}.jar',`,
    `    sha256: '${'4'.repeat(64)}' },`,
    `  { file: 'lib/kotlinx-coroutines-core-jvm-1.8.0.jar',`,
    `    url: 'https://repo1.maven.org/maven2/org/jetbrains/kotlinx/kotlinx-coroutines-core-jvm/1.8.0/kotlinx-coroutines-core-jvm-1.8.0.jar',`,
    `    sha256: '${'5'.repeat(64)}' },`,
    `  { file: 'lib/trove4j-1.0.20200330.jar',`,
    `    url: 'https://repo1.maven.org/maven2/org/jetbrains/intellij/deps/trove4j/1.0.20200330/trove4j-1.0.20200330.jar',`,
    `    sha256: '${'6'.repeat(64)}' },`,
    `  { file: 'lib/annotations-13.0.jar',`,
    `    url: 'https://repo1.maven.org/maven2/org/jetbrains/annotations/13.0/annotations-13.0.jar',`,
    `    sha256: '${'7'.repeat(64)}' },`,
    '];',
  ].join('\n');
const parsedKotlin = parseAndroidApkKotlinPins(jarFixture('2.5.0'));
if (parsedKotlin.version !== '2.5.0' || parsedKotlin.jars.length !== 7) {
  throw new Error('parseAndroidApkKotlinPins must parse version and seven jars');
}
if (parsedKotlin.jars[0].sha256 !== '1'.repeat(64)) {
  throw new Error('parseAndroidApkKotlinPins must retain pinned checksums');
}
for (const [sample, label] of [
  [jarFixture('2.5.0', { compiler: '2'.repeat(64) }), 'duplicate hash'],
  [jarFixture('2.5.0').replace('2.5.0/kotlin-compiler-embeddable', '2.4.0/kotlin-compiler-embeddable'), 'compiler URL version mismatch'],
  [
    jarFixture('2.5.0')
      .split('\n')
      .filter(
        (line) =>
          !line.includes('annotations-13.0.jar') &&
          !line.includes('annotations/13.0/annotations-13.0.jar'),
      )
      .join('\n'),
    'wrong jar count',
  ],
]) {
  let rejected = false;
  try {
    parseAndroidApkKotlinPins(sample);
  } catch {
    rejected = true;
  }
  if (!rejected) {
    throw new Error(`parseAndroidApkKotlinPins must reject ${label}`);
  }
}
if (
  parseMavenStableVersion(
    '<metadata><versioning><release>2.5.20-Beta1</release><versions><version>2.4.21</version><version>2.5.0</version><version>2.5.20-Beta1</version><version>2.5.20-RC</version></versions></versioning></metadata>',
  ) !== '2.5.0'
) {
  throw new Error('parseMavenStableVersion must select the highest stable x.y.z version');
}
let noStableRejected = false;
try {
  parseMavenStableVersion('<metadata><versions><version>2.5.20-Beta1</version></versions></metadata>');
} catch {
  noStableRejected = true;
}
if (!noStableRejected) {
  throw new Error('parseMavenStableVersion must reject metadata with no stable version');
}

console.log('VERSION_DRIFT_AUDIT_TEST_OK');
