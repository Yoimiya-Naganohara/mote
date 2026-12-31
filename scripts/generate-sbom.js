#!/usr/bin/env node
// Generate a CycloneDX 1.5 JSON SBOM from `cargo metadata` (Cargo.lock resolved).
// Usage:
//   node scripts/generate-sbom.js [--output PATH]
const fs = require('node:fs');
const path = require('node:path');
const { spawnSync } = require('node:child_process');

const repo = path.resolve(__dirname, '..');

function usage() {
  console.error('Usage: node scripts/generate-sbom.js [--output PATH]');
  process.exit(2);
}

function parseArgs(argv) {
  let output = null;
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index];
    if (arg === '--output') {
      index += 1;
      if (index >= argv.length) usage();
      output = argv[index];
    } else if (arg === '--help' || arg === '-h') {
      usage();
    } else {
      usage();
    }
  }
  return { output };
}

function purlFor(pkg) {
  return `pkg:cargo/${encodeURIComponent(pkg.name)}@${encodeURIComponent(pkg.version)}`;
}

function main() {
  const options = parseArgs(process.argv.slice(2));
  const result = spawnSync(
    'cargo',
    ['metadata', '--format-version', '1', '--locked', '--all-features'],
    {
      cwd: repo,
      encoding: 'utf8',
      maxBuffer: 64 * 1024 * 1024,
    },
  );
  if (result.error) {
    throw new Error(`cargo metadata failed: ${result.error.message}`);
  }
  if (result.status !== 0) {
    throw new Error(`cargo metadata failed: ${(result.stderr || '').trim()}`);
  }
  const metadata = JSON.parse(result.stdout);
  const root = (metadata.packages || []).find(
    (pkg) => pkg.source === null && pkg.name === 'mote',
  );
  if (!root) throw new Error('root package mote not found in cargo metadata');

  const purls = new Map();
  for (const pkg of metadata.packages || []) {
    purls.set(pkg.id, purlFor(pkg));
  }

  const components = (metadata.packages || [])
    .filter((pkg) => pkg.id !== root.id)
    .map((pkg) => {
      const bomRef = purls.get(pkg.id);
      const component = {
        type: 'library',
        'bom-ref': bomRef,
        name: pkg.name,
        version: pkg.version,
        purl: bomRef,
        scope: 'required',
      };
      if (typeof pkg.license === 'string' && pkg.license.trim()) {
        component.licenses = [{ expression: pkg.license.trim() }];
      }
      return component;
    })
    .sort((a, b) => a['bom-ref'].localeCompare(b['bom-ref']));

  const nodes = new Map();
  for (const node of (metadata.resolve && metadata.resolve.nodes) || []) {
    nodes.set(node.id, node);
  }
  const dependencyRefs = (pkg) => {
    const node = nodes.get(pkg.id);
    const refs = new Set();
    for (const depId of (node && node.dependencies) || []) {
      if (purls.has(depId)) refs.add(purls.get(depId));
    }
    return Array.from(refs).sort();
  };

  const dependencies = (metadata.packages || [])
    .map((pkg) => ({
      ref: purls.get(pkg.id),
      dependsOn: dependencyRefs(pkg),
    }))
    .sort((a, b) => a.ref.localeCompare(b.ref));

  const rootRef = purls.get(root.id);
  const sbom = {
    bomFormat: 'CycloneDX',
    specVersion: '1.5',
    version: 1,
    metadata: {
      tools: [
        {
          name: 'mote-sbom-generator',
          version: root.version,
        },
      ],
      component: {
        type: 'application',
        'bom-ref': rootRef,
        name: root.name,
        version: root.version,
        purl: rootRef,
        licenses: [{ expression: 'MIT' }],
      },
    },
    components,
    dependencies,
  };

  const output = options.output
    ? path.resolve(options.output)
    : path.join(repo, `mote-v${root.version}-sbom.cdx.json`);
  fs.mkdirSync(path.dirname(output), { recursive: true });
  fs.writeFileSync(output, `${JSON.stringify(sbom, null, 2)}\n`, 'utf8');
  console.log(
    JSON.stringify({
      ok: true,
      output,
      version: root.version,
      components: components.length,
    }),
  );
}

try {
  main();
} catch (error) {
  console.error(error && error.stack ? error.stack : String(error));
  process.exit(1);
}
