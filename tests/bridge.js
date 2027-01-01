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
  const content = last && last.content;
  const text = Array.isArray(content)
    ? content.filter((block) => block && block.type === 'text').map((block) => block.text || '').join('\\n')
    : String(content || '');
  const hasImage = Array.isArray(content) && content.some((block) => block && block.type === 'image_url');
  if (text.includes('slow')) {
    process.stdout.write(JSON.stringify({ type: 'text_delta', text: 'tick' }) + '\\n');
    setInterval(() => {}, 1000);
  } else if (hasImage) {
    process.stdout.write(JSON.stringify({ type: 'text_delta', text: 'bridge-media:' + text }) + '\\n');
    process.stdout.write(JSON.stringify({ type: 'done' }) + '\\n');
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
const tokenFile = path.join(home, 'bridge-token.txt');
fs.writeFileSync(tokenFile, `${token}\n`);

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
  const bridge = spawn(process.execPath, ['examples/http-bridge.js', '0'], {
    cwd: repo,
    env: {
      ...process.env,
      MOTE_HOME: home,
      MOTE_BIN: motebin,
      MOTE_BRIDGE_TOKEN: '',
      MOTE_BRIDGE_TOKEN_FILE: tokenFile,
      MOTE_BRIDGE_HEARTBEAT_MS: '100',
      MOTE_BRIDGE_MAX_BODY_BYTES: '256',
    },
    stdio: ['ignore', 'pipe', 'inherit'],
  });
  let ready = false;
  let base = '';
  bridge.stdout.on('data', (chunk) => {
    const text = String(chunk);
    const match = text.match(/listening on (http:\/\/127\.0\.0\.1:\d+)/);
    if (match) {
      base = match[1];
      ready = true;
    }
  });
  try {
    for (let i = 0; i < 150 && !ready; i += 1) await sleep(100);
    if (!ready || !base) throw new Error('bridge did not start');

    const auth = { authorization: `Bearer ${token}` };

    const health = await fetch(`${base}/health`);
    if (health.status !== 200) throw new Error(`health status ${health.status}`);

    const denied = await fetch(`${base}/tools`);
    if (denied.status !== 401) throw new Error(`expected 401, got ${denied.status}`);

    const wrongToken = await fetch(`${base}/tools`, {
      headers: { authorization: 'Bearer wrong' },
    });
    if (wrongToken.status !== 401) {
      throw new Error(`expected 401 for wrong token, got ${wrongToken.status}`);
    }

    const toolsResponse = await fetch(`${base}/tools`, { headers: auth });
    if (toolsResponse.status !== 200) throw new Error(`tools status ${toolsResponse.status}`);
    if (toolsResponse.headers.get('x-content-type-options') !== 'nosniff') {
      throw new Error('missing nosniff header');
    }
    if (toolsResponse.headers.get('cache-control') !== 'no-store') {
      throw new Error('missing no-store cache header');
    }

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

    const mediaResponse = await fetch(`${base}/send`, {
      method: 'POST',
      headers: { 'content-type': 'application/json', ...auth },
      body: JSON.stringify({
        session: 'bridge',
        text: 'look',
        media: [{ type: 'image', mime_type: 'image/png', data: 'aGVsbG8=' }],
      }),
    });
    if (mediaResponse.status !== 200) throw new Error(`media send status ${mediaResponse.status}`);
    const mediaText = await readStream(mediaResponse, (text) => text.includes('event: done'));
    if (!mediaText.includes('bridge-media:look') || !mediaText.includes('event: done')) {
      throw new Error(`unexpected media send stream: ${mediaText}`);
    }

    fs.mkdirSync(path.join(home, 'artifacts', 'media'), { recursive: true });
    fs.writeFileSync(path.join(home, 'artifacts', 'media', 'sample.png'), Buffer.from('png-bytes'));
    const artifactDenied = await fetch(`${base}/artifacts/media/sample.png`);
    if (artifactDenied.status !== 401) {
      throw new Error(`artifact endpoint must require auth, got ${artifactDenied.status}`);
    }
    const artifactResponse = await fetch(`${base}/artifacts/media/sample.png`, { headers: auth });
    if (artifactResponse.status !== 200) {
      throw new Error(`artifact status ${artifactResponse.status}`);
    }
    if (artifactResponse.headers.get('content-type') !== 'image/png') {
      throw new Error(`bad artifact content-type: ${artifactResponse.headers.get('content-type')}`);
    }
    if ((await artifactResponse.text()) !== 'png-bytes') {
      throw new Error('artifact bytes mismatch');
    }
    for (const bad of ['..%2Fconfig.json', 'nested%2Fsample.png']) {
      const response = await fetch(`${base}/artifacts/media/${bad}`, { headers: auth });
      if (response.status !== 404) {
        throw new Error(`expected 404 for ${bad}, got ${response.status}`);
      }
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
    while (Date.now() < deadline && !(slowText.includes(': ping') && slowText.includes('tick'))) {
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

    const tooLarge = await fetch(`${base}/cancel`, {
      method: 'POST',
      headers: { 'content-type': 'application/json', ...auth },
      body: JSON.stringify({ session: 'bridge', padding: 'x'.repeat(400) }),
    });
    if (tooLarge.status !== 413) {
      throw new Error(`expected 413 for oversized body, got ${tooLarge.status}`);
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
