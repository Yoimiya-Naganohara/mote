// Unit tests for scripts/audit-version-drift.js helpers (no network access).
const {
  compareVersions,
  normalizeVersion,
  parseCargoDryRun,
  parseInstallerScript,
  parseWorkflowToolPins,
  renderReport,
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

console.log('VERSION_DRIFT_AUDIT_TEST_OK');
