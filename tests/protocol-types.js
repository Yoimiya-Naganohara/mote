// Integration test for scripts/generate-protocol-types.js.
const { spawnSync } = require('node:child_process');
const fs = require('node:fs');
const path = require('node:path');

const repo = path.resolve(__dirname, '..');
const generator = path.join(repo, 'scripts', 'generate-protocol-types.js');
const schemaPath = path.join(repo, 'docs', 'serve-protocol.schema.json');
const outputPath = path.join(repo, 'examples', 'serve-protocol.generated.d.ts');
const clientTypesPath = path.join(repo, 'examples', 'serve-client.d.ts');

const check = spawnSync(process.execPath, [generator, '--check'], {
  cwd: repo,
  encoding: 'utf8',
});
if (check.status !== 0) {
  throw new Error(`generated protocol types are stale:\n${check.stdout}${check.stderr}`);
}

const schema = JSON.parse(fs.readFileSync(schemaPath, 'utf8'));
const output = fs.readFileSync(outputPath, 'utf8');
const pascal = (name) =>
  name
    .split(/[^A-Za-z0-9]+/)
    .filter(Boolean)
    .map((part) => part[0].toUpperCase() + part.slice(1))
    .join('');

for (const defName of Object.keys(schema.$defs)) {
  const name = pascal(defName);
  if (!output.includes(`export interface ${name} `) && !output.includes(`export type ${name} =`)) {
    throw new Error(`missing generated type for ${defName} (${name})`);
  }
}
for (const entry of schema.oneOf) {
  const name = pascal(entry.$ref.split('/').pop());
  if (!output.includes(`  | ${name}`)) {
    throw new Error(`ServeMessage union is missing ${name}`);
  }
}
const clientTypes = fs.readFileSync(clientTypesPath, 'utf8');
if (!clientTypes.includes("from './serve-protocol.generated'")) {
  throw new Error('serve-client.d.ts does not import generated protocol types');
}
if (!clientTypes.includes('export type MoteEvent = ServeEvent')) {
  throw new Error('serve-client.d.ts does not alias ServeEvent to MoteEvent');
}

console.log('PROTOCOL_TYPES_TEST_OK');
