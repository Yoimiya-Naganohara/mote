// Integration test for examples/subagent/subagent.js.
const { spawnSync } = require('node:child_process');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');

const repo = path.resolve(__dirname, '..');
const subagent = path.join(repo, 'examples', 'subagent', 'subagent.js');
const motebin = process.env.MOTE_BIN || path.join(repo, 'target', 'release', process.platform === 'win32' ? 'mote.exe' : 'mote');
const home = fs.mkdtempSync(path.join(os.tmpdir(), 'mote-subagent-test-'));

const provider = path.join(home, 'provider.js');
fs.writeFileSync(
  provider,
  `
let input = '';
process.stdin.setEncoding('utf8');
process.stdin.on('data', (chunk) => (input += chunk));
process.stdin.on('end', () => {
  let request = {};
  try { request = JSON.parse(input); } catch {}
  const messages = request.messages || [];
  const last = [...messages].reverse().find((message) => message.role === 'user');
  const text = String((last && last.content) || '');
  process.stdout.write(JSON.stringify({ type: 'text_delta', text: 'sub:' + text }) + '\\n');
  process.stdout.write(JSON.stringify({ type: 'done' }) + '\\n');
});
`,
);
fs.writeFileSync(
  path.join(home, 'config.json'),
  JSON.stringify({
    model: 'subagent-test',
    provider_process: { command: 'node', args: [provider] },
  }),
);

const env = { ...process.env, MOTE_HOME: home, MOTE_BIN: motebin };

try {
  const first = spawnSync(process.execPath, [subagent], {
    cwd: repo,
    env,
    input: JSON.stringify({ prompt: 'hello child', timeout_ms: 15000 }),
    encoding: 'utf8',
    timeout: 20000,
  });
  if (first.status !== 0) {
    throw new Error(`subagent failed (${first.status}): ${first.stderr}`);
  }
  if (first.stdout.trim() !== 'sub:hello child') {
    throw new Error(`unexpected subagent output: ${JSON.stringify(first.stdout)}`);
  }
  if (!fs.existsSync(path.join(home, 'sessions')) || fs.readdirSync(path.join(home, 'sessions')).length === 0) {
    throw new Error('child session was not persisted');
  }

  const limited = spawnSync(process.execPath, [subagent], {
    cwd: repo,
    env: { ...env, MOTE_SUBAGENT_DEPTH: '2', MOTE_SUBAGENT_MAX_DEPTH: '2' },
    input: JSON.stringify({ prompt: 'nested' }),
    encoding: 'utf8',
    timeout: 20000,
  });
  if (limited.status === 0 || !limited.stderr.includes('recursion limit')) {
    throw new Error(`subagent recursion limit not enforced: ${limited.status} ${limited.stderr}`);
  }

  const missing = spawnSync(process.execPath, [subagent], {
    cwd: repo,
    env,
    input: JSON.stringify({}),
    encoding: 'utf8',
    timeout: 20000,
  });
  if (missing.status === 0 || !missing.stderr.includes('prompt is required')) {
    throw new Error(`subagent missing prompt not rejected: ${missing.status} ${missing.stderr}`);
  }

  console.log('SUBAGENT_TEST_OK');
} finally {
  try {
    fs.rmSync(home, { recursive: true, force: true });
  } catch {}
}
