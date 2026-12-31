// Policy test: every external GitHub Action in .github/workflows must be pinned
// to an immutable 40-character commit SHA.
const fs = require('node:fs');
const path = require('node:path');

const repo = path.resolve(__dirname, '..');
const workflowDir = path.join(repo, '.github', 'workflows');
const files = fs
  .readdirSync(workflowDir)
  .filter((name) => name.endsWith('.yml') || name.endsWith('.yaml'))
  .sort();

let pinned = 0;
for (const file of files) {
  const full = path.join(workflowDir, file);
  const lines = fs.readFileSync(full, 'utf8').split(/\r?\n/);
  for (let index = 0; index < lines.length; index += 1) {
    const match = lines[index].match(/^\s*(?:-\s*)?uses:\s*(\S+)/);
    if (!match) continue;
    const target = match[1];
    if (target.startsWith('./') || target.startsWith('docker://')) continue;
    const at = target.lastIndexOf('@');
    if (at <= 0) {
      throw new Error(`${file}:${index + 1}: action is missing a ref: ${target}`);
    }
    const action = target.slice(0, at);
    const ref = target.slice(at + 1);
    if (!/^[0-9a-f]{40}$/.test(ref)) {
      throw new Error(
        `${file}:${index + 1}: ${action} must be pinned to a 40-char commit SHA, got ${ref}`,
      );
    }
    pinned += 1;
  }
}
if (pinned === 0) throw new Error('no pinned actions found');
console.log(`WORKFLOW_PINS_TEST_OK (${pinned} action uses)`);
