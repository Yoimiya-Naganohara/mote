// Integration test for examples/http-bridge.js.
// Run by tests/cli.rs when Node is available.
const { spawn, spawnSync } = require('node:child_process');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');

const repo = path.resolve(__dirname, '..');
const motebin = process.env.MOTE_BIN || path.join(repo, 'target', 'release', process.platform === 'win32' ? 'mote.exe' : 'mote');
const home = fs.mkdtempSync(path.join(os.tmpdir(), 'mote-bridge-test-'));
const token = 'bridge-secret';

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
  if (text.includes('slow')) {
    process.stdout.write(JSON.stringify({ type: 'text_delta', text: 'tick' }) + '\\n');
    setInterval(() => {}, 1000);
  } else {
    process.stdout.write(JSON.stringify({ type: 'text_delta', text: 'bridge:' + text }) + '\\n');
    process.stdout.write(JSON.stringify({ type: 'done' }) + '\\n');
  }
});
`,
);
fs.writeFileSync(
  path.join(home, 'config.json'),
  JSON.stringify({
    model: 'bridge-test',
    provider_process: { command: 'node', args: [provider] },
  }),
);

const listen = () =>
  new Promise((resolve, reject) => {
    const server = require('node:http').createServer();
    server.listen(0, '127.0.0.1', () => {
      const port = server.address().port;
      server.close(() => resolve(port));
    });
    server.on('error', reject);
  });

const sleep = (ms) => new Promise((resolve) => setTimeout(resolve, ms));

async function readStream(response, predicate, timeoutMs = 15000) {
  const reader = response.body.getReader();
  const decoder = new TextDecoder();
  let text = '';
  const deadline = Date.now() + timeoutMs;
  try {
    while (Date.now() < deadline) {
      let timer;
      const timeout = new Promise((_, reject) => {
        timer = setTimeout(() => reject(new Error('stream timeout')), Math.max(1, deadline - Date.now()));
      });
      const { value, done } = await Promise.race([reader.read(), timeout]).finally(() => clearTimeout(timer));
      if (done) break;
      text += decoder.decode(value, { stream: true });
      if (predicate(text)) break;
    }
  } finally {
    reader.releaseLock();
  }
  return text;
}

async function main() {
  const port = await listen();
  const bridge = spawn(process.execPath, ['examples/http-bridge.js', String(port)], {
    cwd: repo,
    env: {
      ...process.env,
      MOTE_HOME: home,
      MOTE_BIN: motebin,
      MOTE_BRIDGE_TOKEN: token,
      MOTE_BRIDGE_HEARTBEAT_MS: '100',
    },
    stdio: ['ignore', 'pipe', 'inherit'],
  });
  let ready = false;
  bridge.stdout.on('data', (chunk) => {
    if (String(chunk).includes('listening')) ready = true;
  });
  try {
    for (let i = 0; i < 150 && !ready; i += 1) await sleep(100);
    if (!ready) throw new Error('bridge did not start');

    const base = `http://127.0.0.1:${port}`;
    const auth = { authorization: `Bearer ${token}` };

    const health = await fetch(`${base}/health`);
    if (health.status !== 200) throw new Error(`health status ${health.status}`);

    const denied = await fetch(`${base}/tools`);
    if (denied.status !== 401) throw new Error(`expected 401, got ${denied.status}`);

    const toolsResponse = await fetch(`${base}/tools`, { headers: auth });
    if (toolsResponse.status !== 200) throw new Error(`tools status ${toolsResponse.status}`);

    const sendResponse = await fetch(`${base}/send`, {
      method: 'POST',
      headers: { 'content-type': 'application/json', ...auth },
      body: JSON.stringify({ session: 'bridge', text: 'hello' }),
    });
    if (sendResponse.status !== 200) throw new Error(`send status ${sendResponse.status}`);
    const sendText = await readStream(sendResponse, (text) => text.includes('event: done'));
    if (!sendText.includes('bridge:hello') || !sendText.includes('event: done')) {
      throw new Error(`unexpected send stream: ${sendText}`);
    }

    const slowResponse = await fetch(`${base}/send`, {
      method: 'POST',
      headers: { 'content-type': 'application/json', ...auth },
      body: JSON.stringify({ session: 'slow', text: 'slow run' }),
    });
    if (slowResponse.status !== 200) throw new Error(`slow send status ${slowResponse.status}`);
    const reader = slowResponse.body.getReader();
    const decoder = new TextDecoder();
    let slowText = '';
    const deadline = Date.now() + 15000;
    while (Date.now() < deadline && !slowText.includes(': ping')) {
      const result = await reader.read();
      if (result.done) break;
      slowText += decoder.decode(result.value, { stream: true });
    }
    if (!slowText.includes(': ping')) throw new Error(`SSE heartbeat missing: ${slowText}`);
    if (!slowText.includes('tick')) throw new Error(`slow turn did not run: ${slowText}`);

    const cancelResponse = await fetch(`${base}/cancel`, {
      method: 'POST',
      headers: { 'content-type': 'application/json', ...auth },
      body: JSON.stringify({ session: 'slow' }),
    });
    const cancelled = await cancelResponse.json();
    if (cancelled.type !== 'cancelled' || cancelled.count < 1) {
      throw new Error(`unexpected cancel response: ${JSON.stringify(cancelled)}`);
    }
    let cancelStream = slowText;
    const cancelDeadline = Date.now() + 15000;
    while (Date.now() < cancelDeadline && !cancelStream.includes('"cancelled":true')) {
      let timer;
      const timeout = new Promise((_, reject) => {
        timer = setTimeout(() => reject(new Error('cancel stream timeout')), Math.max(1, cancelDeadline - Date.now()));
      });
      const result = await Promise.race([reader.read(), timeout]).finally(() => clearTimeout(timer));
      if (result.done) break;
      cancelStream += decoder.decode(result.value, { stream: true });
    }
    reader.releaseLock();
    if (!cancelStream.includes('"cancelled":true')) {
      throw new Error(`cancel event missing: ${cancelStream}`);
    }

    const renamedResponse = await fetch(`${base}/sessions/rename`, {
      method: 'POST',
      headers: { 'content-type': 'application/json', ...auth },
      body: JSON.stringify({ session: 'bridge', title: 'Bridge title' }),
    });
    const renamed = await renamedResponse.json();
    if (renamed.type !== 'renamed' || renamed.title !== 'Bridge title') {
      throw new Error(`rename failed: ${JSON.stringify(renamed)}`);
    }
    const sessions = await (await fetch(`${base}/sessions`, { headers: auth })).json();
    if (!sessions.sessions.includes('bridge') || !Array.isArray(sessions.details)) {
      throw new Error(`sessions response invalid: ${JSON.stringify(sessions)}`);
    }
    const exported = await (
      await fetch(`${base}/sessions/export`, {
        method: 'POST',
        headers: { 'content-type': 'application/json', ...auth },
        body: JSON.stringify({ session: 'bridge' }),
      })
    ).json();
    if (exported.type !== 'export' || exported.title !== 'Bridge title' || exported.message_count < 2) {
      throw new Error(`export failed: ${JSON.stringify(exported)}`);
    }
    const deleted = await (
      await fetch(`${base}/sessions/delete`, {
        method: 'POST',
        headers: { 'content-type': 'application/json', ...auth },
        body: JSON.stringify({ session: 'bridge' }),
      })
    ).json();
    if (deleted.type !== 'deleted') throw new Error(`delete failed: ${JSON.stringify(deleted)}`);

    console.log('BRIDGE_TEST_OK');
  } finally {
    if (bridge.pid && bridge.exitCode === null) {
      if (process.platform === 'win32') {
        spawnSync('taskkill', ['/T', '/F', '/PID', String(bridge.pid)], { stdio: 'ignore' });
      } else {
        bridge.kill();
      }
    }
    await sleep(200);
    try {
      fs.rmSync(home, { recursive: true, force: true });
    } catch {}
  }
}

main().catch((error) => {
  console.error(error);
  process.exit(1);
});
