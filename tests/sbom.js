// Integration test for scripts/generate-sbom.js.
const { spawnSync } = require('node:child_process');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');

const repo = path.resolve(__dirname, '..');
const generator = path.join(repo, 'scripts', 'generate-sbom.js');
const tmp = fs.mkdtempSync(path.join(os.tmpdir(), 'mote-sbom-test-'));

function assert(condition, message) {
  if (!condition) throw new Error(message);
}

function generate(name) {
  const output = path.join(tmp, name);
  const result = spawnSync(process.execPath, [generator, '--output', output], {
    cwd: repo,
    encoding: 'utf8',
    maxBuffer: 16 * 1024 * 1024,
  });
  if (result.status !== 0) {
    throw new Error(`SBOM generation failed: ${result.stdout}${result.stderr}`);
  }
  return { output, text: fs.readFileSync(output, 'utf8') };
}

try {
  const cargoToml = fs.readFileSync(path.join(repo, 'Cargo.toml'), 'utf8');
  const versionMatch = cargoToml.match(/^version\s*=\s*"([^"]+)"/m);
  assert(versionMatch, 'Cargo.toml version not found');
  const version = versionMatch[1];

  const first = generate('first.cdx.json');
  const second = generate('second.cdx.json');
  assert(first.text === second.text, 'SBOM output is not deterministic');

  const sbom = JSON.parse(first.text);
  assert(sbom.bomFormat === 'CycloneDX', `bad bomFormat: ${sbom.bomFormat}`);
  assert(sbom.specVersion === '1.5', `bad specVersion: ${sbom.specVersion}`);
  assert(sbom.version === 1, `bad version: ${sbom.version}`);
  assert(sbom.metadata.component.name === 'mote', 'root component name mismatch');
  assert(sbom.metadata.component.version === version, 'root component version mismatch');
  assert(sbom.metadata.component['bom-ref'] === `pkg:cargo/mote@${version}`, 'root bom-ref');

  assert(Array.isArray(sbom.components) && sbom.components.length > 20, 'missing components');
  const names = new Set();
  const refs = new Set([`pkg:cargo/mote@${version}`]);
  for (const component of sbom.components) {
    assert(component.type === 'library', `bad component type for ${component.name}`);
    assert(component.name && component.version, 'component missing name/version');
    assert(component.purl === component['bom-ref'], `purl/bom-ref mismatch: ${component.name}`);
    assert(component.purl.startsWith('pkg:cargo/'), `bad purl: ${component.purl}`);
    assert(!refs.has(component['bom-ref']), `duplicate bom-ref: ${component['bom-ref']}`);
    refs.add(component['bom-ref']);
    names.add(component.name);
  }
  for (const expected of ['serde', 'serde_json', 'ureq', 'libc']) {
    assert(names.has(expected), `missing dependency component: ${expected}`);
  }

  assert(Array.isArray(sbom.dependencies), 'missing dependencies array');
  for (const dependency of sbom.dependencies) {
    assert(refs.has(dependency.ref), `unknown dependency ref: ${dependency.ref}`);
    for (const target of dependency.dependsOn || []) {
      assert(refs.has(target), `unknown dependency target: ${target}`);
    }
  }
  const rootDeps = sbom.dependencies.find((entry) => entry.ref === `pkg:cargo/mote@${version}`);
  assert(rootDeps, 'missing root dependency entry');
  for (const expected of ['serde', 'serde_json', 'ureq']) {
    assert(
      rootDeps.dependsOn.some((target) => target.startsWith(`pkg:cargo/${expected}@`)),
      `root dependencies missing ${expected}`,
    );
  }

  console.log('SBOM_TEST_OK');
} finally {
  fs.rmSync(tmp, { recursive: true, force: true });
}
