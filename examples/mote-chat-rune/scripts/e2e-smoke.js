#!/usr/bin/env node
// Repeatable end-to-end smoke test for the Windows Rune client.
//
// Spawns a real `mote serve` through `examples/http-bridge.js`, then drives the
// Rune client headlessly with `--script --realtime --tree` and asserts the
// rendered element tree for send/history/cancel. Requires built `mote` and
// `mote-chat-rune` binaries (see README).
const crypto = require('node:crypto');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const zlib = require('node:zlib');
const { spawn, spawnSync } = require('node:child_process');

const repo = path.resolve(__dirname, '../../..');
const exampleDir = path.resolve(__dirname, '..');
const fixtureDir = path.join(__dirname, 'fixtures');
const exeSuffix = process.platform === 'win32' ? '.exe' : '';

function usage() {
  console.error(
    [
      'Usage: node examples/mote-chat-rune/scripts/e2e-smoke.js [options]',
      '',
      'Options:',
      '  --mote-bin PATH  Path to mote executable (default: target/debug or target/release)',
      '  --app-bin PATH   Path to mote-chat-rune executable (default: examples/mote-chat-rune/target/debug)',
      '  --help           Show this help',
    ].join('\n'),
  );
  process.exit(2);
}

function firstExisting(candidates) {
  return candidates.find((candidate) => candidate && fs.existsSync(candidate));
}

const args = process.argv.slice(2);
let moteBin = process.env.MOTE_BIN || null;
let appBin = process.env.MOTE_CHAT_RUNE_BIN || null;
for (let index = 0; index < args.length; index += 1) {
  const arg = args[index];
  if (arg === '--mote-bin') {
    index += 1;
    moteBin = args[index] || null;
  } else if (arg === '--app-bin') {
    index += 1;
    appBin = args[index] || null;
  } else if (arg === '--help' || arg === '-h') {
    usage();
  } else {
    usage();
  }
}

if (moteBin && !path.isAbsolute(moteBin)) {
  moteBin = path.resolve(process.cwd(), moteBin);
}
if (appBin && !path.isAbsolute(appBin)) {
  appBin = path.resolve(process.cwd(), appBin);
}
moteBin =
  moteBin ||
  firstExisting([
    path.join(repo, 'target', 'debug', `mote${exeSuffix}`),
    path.join(repo, 'target', 'release', `mote${exeSuffix}`),
  ]);
appBin =
  appBin ||
  firstExisting([
    path.join(exampleDir, 'target', 'debug', `mote-chat-rune${exeSuffix}`),
    path.join(exampleDir, 'target', 'release', `mote-chat-rune${exeSuffix}`),
  ]);
if (!moteBin || !fs.existsSync(moteBin)) {
  throw new Error(
    `mote executable not found (pass --mote-bin; run cargo build --locked first): ${moteBin || 'missing'}`,
  );
}
if (!appBin || !fs.existsSync(appBin)) {
  throw new Error(
    `mote-chat-rune executable not found (pass --app-bin; run cargo build --manifest-path examples/mote-chat-rune/Cargo.toml): ${appBin || 'missing'}`,
  );
}

const bridgeScript = path.join(repo, 'examples', 'http-bridge.js');
const providerScript = path.join(fixtureDir, 'provider-e2e.js');
const tempDir = fs.mkdtempSync(path.join(os.tmpdir(), 'mote-rune-e2e-'));
const homeDir = path.join(tempDir, 'home');
fs.mkdirSync(homeDir, { recursive: true });
fs.writeFileSync(
  path.join(homeDir, 'config.json'),
  JSON.stringify(
    {
      model: 'e2e',
      provider_process: {
        command: process.execPath,
        args: [providerScript],
      },
    },
    null,
    2,
  ),
);
const token = crypto.randomBytes(12).toString('hex');

function crc32(buffer) {
  let crc = 0xffffffff;
  for (const byte of buffer) {
    crc ^= byte;
    for (let bit = 0; bit < 8; bit += 1) {
      crc = (crc >>> 1) ^ (crc & 1 ? 0xedb88320 : 0);
    }
  }
  return (crc ^ 0xffffffff) >>> 0;
}

function pngChunk(type, data) {
  const length = Buffer.alloc(4);
  length.writeUInt32BE(data.length);
  const body = Buffer.concat([Buffer.from(type, 'ascii'), data]);
  const crc = Buffer.alloc(4);
  crc.writeUInt32BE(crc32(body));
  return Buffer.concat([length, body, crc]);
}

// A valid, incompressible PNG larger than the default 256 KiB inline threshold,
// so history resolves the stored image through the bridge artifact endpoint.
function noisePng(width, height) {
  const stride = 1 + width * 3;
  const raw = Buffer.alloc(stride * height);
  let seed = 0x12345678;
  for (let y = 0; y < height; y += 1) {
    const row = y * stride;
    raw[row] = 0;
    for (let x = 1; x < stride; x += 1) {
      seed = (Math.imul(seed, 1664525) + 1013904223) >>> 0;
      raw[row + x] = seed >>> 24;
    }
  }
  const ihdr = Buffer.alloc(13);
  ihdr.writeUInt32BE(width, 0);
  ihdr.writeUInt32BE(height, 4);
  ihdr[8] = 8;
  ihdr[9] = 2;
  const png = Buffer.concat([
    Buffer.from([137, 80, 78, 71, 13, 10, 26, 10]),
    pngChunk('IHDR', ihdr),
    pngChunk('IDAT', zlib.deflateSync(raw)),
    pngChunk('IEND', Buffer.alloc(0)),
  ]);
  if (png.length <= 262144) throw new Error(`media fixture too small: ${png.length}`);
  return png;
}

const mediaImagePath = path.join(tempDir, 'sample.png');
fs.writeFileSync(mediaImagePath, noisePng(350, 350));
const mediaScriptPath = path.join(tempDir, 'script-media.json');
fs.writeFileSync(
  mediaScriptPath,
  JSON.stringify(
    [
      { t: 0.2, type: 'wait', key: 'draft', wait_s: 3.0 },
      { t: 0.3, type: 'tap', key: 'new-chat' },
      { t: 0.4, type: 'tap', key: 'attach' },
      { t: 0.6, type: 'file-dialog', paths: [mediaImagePath] },
      { t: 0.7, type: 'wait', key: 'pending-media', wait_s: 3.0 },
      { t: 0.9, focus_key: 'draft' },
      { t: 1.0, type: 'type', text: 'describe image', every: 0.01 },
      { t: 1.4, type: 'tap', key: 'send' },
    ],
    null,
    2,
  ),
);
const historyMediaScriptPath = path.join(tempDir, 'script-history-media.json');
fs.writeFileSync(
  historyMediaScriptPath,
  JSON.stringify(
    [{ t: 0.2, type: 'wait', key: 'draft', wait_s: 3.0 }],
    null,
    2,
  ),
);

function killTree(child) {
  if (!child || child.exitCode !== null) return;
  if (process.platform === 'win32') {
    spawnSync('taskkill', ['/PID', String(child.pid), '/T', '/F'], { stdio: 'ignore' });
  } else {
    try {
      child.kill('SIGTERM');
    } catch {}
  }
}

function startBridge() {
  return new Promise((resolve, reject) => {
    const child = spawn(process.execPath, [bridgeScript, '0'], {
      cwd: repo,
      env: {
        ...process.env,
        MOTE_HOME: homeDir,
        MOTE_BIN: moteBin,
        MOTE_BRIDGE_TOKEN: token,
        MOTE_BRIDGE_HOST: '127.0.0.1',
        MOTE_BRIDGE_HEARTBEAT_MS: '0',
      },
      stdio: ['ignore', 'pipe', 'pipe'],
      windowsHide: true,
    });
    let stdout = '';
    let stderr = '';
    let settled = false;
    const timer = setTimeout(() => {
      if (settled) return;
      settled = true;
      killTree(child);
      reject(new Error(`bridge did not start in time\n${stdout}\n${stderr}`));
    }, 15000);
    const fail = (message) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      reject(new Error(`${message}\n${stdout}\n${stderr}`));
    };
    child.stdout.setEncoding('utf8');
    child.stderr.setEncoding('utf8');
    child.stdout.on('data', (chunk) => {
      stdout += chunk;
      const match = stdout.match(/listening on (http:\/\/[^\s]+)/);
      if (match && !settled) {
        settled = true;
        clearTimeout(timer);
        resolve({
          child,
          url: match[1],
          logs: () => ({ stdout, stderr }),
        });
      }
    });
    child.stderr.on('data', (chunk) => {
      stderr += chunk;
    });
    child.on('error', (error) => fail(`bridge spawn failed: ${error.message}`));
    child.on('exit', (code) => {
      if (!settled) fail(`bridge exited early with code ${code}`);
    });
  });
}

async function waitForHealth(url) {
  let lastError = null;
  for (let attempt = 0; attempt < 40; attempt += 1) {
    try {
      const response = await fetch(`${url}/health`, {
        signal: AbortSignal.timeout(1000),
      });
      if (response.ok) return;
      lastError = new Error(`HTTP ${response.status}`);
    } catch (error) {
      lastError = error;
    }
    await new Promise((resolve) => setTimeout(resolve, 100));
  }
  throw new Error(`bridge health check failed: ${lastError?.message ?? 'unknown'}`);
}

function runApp({ url, script, tree, duration = 4 }) {
  return new Promise((resolve, reject) => {
    const treePath = path.join(tempDir, tree);
    const scriptPath = path.isAbsolute(script) ? script : path.join(fixtureDir, script);
    const child = spawn(
      appBin,
      [
        '--script',
        scriptPath,
        '--realtime',
        '--duration',
        String(duration),
        '--tree',
        treePath,
      ],
      {
        cwd: exampleDir,
        env: {
          ...process.env,
          MOTE_BRIDGE_URL: url,
          MOTE_BRIDGE_TOKEN: token,
        },
        stdio: ['ignore', 'pipe', 'pipe'],
        windowsHide: true,
      },
    );
    let stdout = '';
    let stderr = '';
    let settled = false;
    const timer = setTimeout(() => {
      if (settled) return;
      settled = true;
      killTree(child);
      reject(new Error(`Rune app timed out for ${script}\n${stdout}\n${stderr}`));
    }, 30000);
    child.stdout.setEncoding('utf8');
    child.stderr.setEncoding('utf8');
    child.stdout.on('data', (chunk) => {
      stdout += chunk;
    });
    child.stderr.on('data', (chunk) => {
      stderr += chunk;
    });
    child.on('error', (error) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      reject(new Error(`Rune app spawn failed: ${error.message}`));
    });
    child.on('exit', (code) => {
      if (settled) return;
      settled = true;
      clearTimeout(timer);
      if (code !== 0) {
        reject(new Error(`Rune app exited ${code} for ${script}\n${stdout}\n${stderr}`));
        return;
      }
      resolve({ treePath, stdout, stderr });
    });
  });
}

function collectTree(tree) {
  const texts = [];
  const statuses = [];
  const keys = [];
  const visit = (value) => {
    if (Array.isArray(value)) {
      value.forEach(visit);
      return;
    }
    if (!value || typeof value !== 'object') return;
    if (typeof value.text === 'string') texts.push(value.text);
    if (typeof value.key === 'string') keys.push(value.key);
    if (value.key === 'status' && typeof value.text === 'string') {
      statuses.push(value.text);
    }
    for (const child of Object.values(value)) visit(child);
  };
  visit(tree);
  return { texts, statuses, keys };
}

function assert(condition, message) {
  if (!condition) throw new Error(message);
}

function assertText(texts, needle) {
  assert(
    texts.some((text) => text.includes(needle)),
    `tree is missing rendered text containing ${JSON.stringify(needle)}`,
  );
}

async function main() {
  let bridge = null;
  try {
    console.log('Starting mote http bridge...');
    bridge = await startBridge();
    await waitForHealth(bridge.url);
    console.log(`Bridge ready at ${bridge.url}`);

    console.log('Running send/history phase...');
    const sendRun = await runApp({
      url: bridge.url,
      script: 'script-send.json',
      tree: 'tree-send.json',
    });
    const sendTree = JSON.parse(fs.readFileSync(sendRun.treePath, 'utf8'));
    const sendView = collectTree(sendTree);
    assertText(sendView.texts, 'hello e2e');
    assertText(sendView.texts, 'echo: hello e2e');
    assert(
      sendView.statuses.some(
        (status) => status === 'hello e2e' || status === 'Ready',
      ),
      `send phase status was ${JSON.stringify(sendView.statuses)}, expected idle title or Ready`,
    );
    assert(
      !sendView.statuses.includes('Generating…'),
      `send phase should settle instead of staying generating: ${JSON.stringify(sendView.statuses)}`,
    );

    console.log('Running history/cancel phase...');
    const cancelRun = await runApp({
      url: bridge.url,
      script: 'script-cancel.json',
      tree: 'tree-cancel.json',
    });
    const cancelTree = JSON.parse(fs.readFileSync(cancelRun.treePath, 'utf8'));
    const cancelView = collectTree(cancelTree);
    assertText(cancelView.texts, 'echo: hello e2e');
    assertText(cancelView.texts, 'slow cancel');
    assertText(cancelView.texts, 'chunk0');
    assert(
      cancelView.statuses.includes('Cancelled'),
      `cancel phase status was ${JSON.stringify(cancelView.statuses)}, expected Cancelled`,
    );

    console.log('Running multi-session phase...');
    const multiRun = await runApp({
      url: bridge.url,
      script: 'script-multisession.json',
      tree: 'tree-multisession.json',
      duration: 5,
    });
    const multiTree = JSON.parse(fs.readFileSync(multiRun.treePath, 'utf8'));
    const multiView = collectTree(multiTree);
    assertText(multiView.texts, 'hello parallel');
    assertText(multiView.texts, 'echo: hello parallel');
    assert(
      multiView.texts.some((text) => text.includes('slow background')),
      `multi-session tree should show the background turn or its session, got ${JSON.stringify(multiView.texts.slice(0, 30))}`,
    );
    assert(
      !multiView.statuses.includes('Generating…'),
      `active parallel chat should finish while the first session streams: ${JSON.stringify(multiView.statuses)}`,
    );

    console.log('Running settings session phase...');
    const settingsRun = await runApp({
      url: bridge.url,
      script: 'script-settings.json',
      tree: 'tree-settings.json',
      duration: 2.5,
    });
    const settingsTree = JSON.parse(fs.readFileSync(settingsRun.treePath, 'utf8'));
    const settingsView = collectTree(settingsTree);
    for (const key of [
      'sidebar-settings',
      'settings-page',
      'settings-nav-api',
      'settings-api-type-select',
      'settings-api-base-url',
      'settings-api-key',
      'settings-api-model',
    ]) {
      assert(
        settingsView.keys.includes(key),
        `settings phase tree is missing key ${JSON.stringify(key)}`,
      );
    }
    assert(
      !settingsView.keys.includes('composer'),
      'settings phase should replace the chat composer inside the main column',
    );
    assertText(settingsView.texts, 'Model API');
    assertText(settingsView.texts, 'hello e2e');

    console.log('Running image attachment phase...');
    const mediaRun = await runApp({
      url: bridge.url,
      script: mediaScriptPath,
      tree: 'tree-media.json',
      duration: 5,
    });
    const mediaTree = JSON.parse(fs.readFileSync(mediaRun.treePath, 'utf8'));
    const mediaView = collectTree(mediaTree);
    assertText(mediaView.texts, 'describe image');
    assertText(mediaView.texts, 'image: describe image');
    assert(
      mediaView.keys.includes('msg-0-media-0'),
      `media phase should render the user image bubble, got keys ${JSON.stringify(mediaView.keys.slice(0, 40))}`,
    );
    assert(
      !mediaView.texts.some((text) => text.includes('Image unavailable')),
      'media phase image should decode instead of showing unavailable',
    );

    console.log('Running image history phase...');
    const historyRun = await runApp({
      url: bridge.url,
      script: historyMediaScriptPath,
      tree: 'tree-history-media.json',
      duration: 2.5,
    });
    const historyTree = JSON.parse(fs.readFileSync(historyRun.treePath, 'utf8'));
    const historyView = collectTree(historyTree);
    assertText(historyView.texts, 'describe image');
    assertText(historyView.texts, 'image: describe image');
    assert(
      historyView.keys.includes('msg-0-media-0'),
      `history phase should resolve and render the stored image, got keys ${JSON.stringify(historyView.keys.slice(0, 40))}`,
    );
    assert(
      !historyView.texts.some((text) => text.includes('Image unavailable')),
      'history phase artifact image should decode instead of showing unavailable',
    );

    console.log(
      'RUNE_E2E_SMOKE_OK (send + history + cancel + multi-session + settings + media)',
    );
  } catch (error) {
    if (bridge) {
      const logs = bridge.logs();
      if (logs.stderr.trim()) console.error(`--- bridge stderr ---\n${logs.stderr.trim()}`);
      if (logs.stdout.trim()) console.error(`--- bridge stdout ---\n${logs.stdout.trim()}`);
    }
    console.error(error instanceof Error ? error.message : String(error));
    process.exitCode = 1;
  } finally {
    if (bridge) killTree(bridge.child);
    fs.rmSync(tempDir, { recursive: true, force: true });
  }
}

main();
