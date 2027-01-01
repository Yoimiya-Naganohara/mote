#!/usr/bin/env node
// Minimal local HTTP/SSE bridge in front of `mote serve`.
// Usage: node examples/http-bridge.js [port]
// Endpoints: GET /health, GET /tools, GET /sessions,
// GET /artifacts/media/<file>,
// POST /inspect, /send, /cancel, /sessions/rename, /sessions/delete, /sessions/export
// Local example only; add authentication/reverse-proxy controls before exposing remotely.

const crypto = require('node:crypto');
const http = require('node:http');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { spawn } = require('node:child_process');

const repo = path.resolve(__dirname, '..');
const exe =
  process.env.MOTE_BIN ||
  path.join(
    repo,
    'target',
    'release',
    process.platform === 'win32' ? 'mote.exe' : 'mote',
  );
const port = Number(process.argv[2] || process.env.MOTE_BRIDGE_PORT || 8787);
const host = process.env.MOTE_BRIDGE_HOST || '127.0.0.1';
function loadToken() {
  if (process.env.MOTE_BRIDGE_TOKEN) return process.env.MOTE_BRIDGE_TOKEN;
  const file = process.env.MOTE_BRIDGE_TOKEN_FILE;
  if (!file) return '';
  try {
    return fs.readFileSync(file, 'utf8').trim();
  } catch (error) {
    console.error(`mote http bridge: cannot read MOTE_BRIDGE_TOKEN_FILE: ${error.message}`);
    process.exit(1);
  }
}
const token = loadToken();
const heartbeatMs = Number(process.env.MOTE_BRIDGE_HEARTBEAT_MS || 15000);
const maxBodyBytes = (() => {
  const raw = process.env.MOTE_BRIDGE_MAX_BODY_BYTES;
  if (raw === undefined || raw === '') return 4 * 1024 * 1024;
  const value = Number(raw);
  return Number.isFinite(value) && value >= 0 ? Math.trunc(value) : 4 * 1024 * 1024;
})();
if (!token && !['127.0.0.1', 'localhost', '::1'].includes(host)) {
  console.warn('mote http bridge: warning: listening on a non-loopback host without a bearer token');
}

if (!fs.existsSync(exe)) {
  console.error(`mote binary not found: ${exe}\nrun: cargo build --release`);
  process.exit(1);
}

const child = spawn(exe, ['serve'], {
  cwd: repo,
  env: process.env,
  stdio: ['pipe', 'pipe', 'inherit'],
});
let nextId = 0;
const pending = new Map();

function failAll(message) {
  for (const entry of pending.values()) {
    try {
      if (entry.onError) entry.onError(message);
    } catch {}
  }
  pending.clear();
}

child.on('error', (error) => failAll(`mote serve failed: ${error.message}`));
child.on('exit', (code) => failAll(`mote serve exited with code ${code}`));

let buffer = '';
child.stdout.setEncoding('utf8');
child.stdout.on('data', (chunk) => {
  buffer += chunk;
  let newline;
  while ((newline = buffer.indexOf('\n')) >= 0) {
    const line = buffer.slice(0, newline);
    buffer = buffer.slice(newline + 1);
    if (!line.trim()) continue;
    let message;
    try {
      message = JSON.parse(line);
    } catch {
      continue;
    }
    const entry = pending.get(message.id);
    if (!entry) continue;
    if (message.type === 'event') {
      if (entry.onEvent) entry.onEvent(message);
      continue;
    }
    pending.delete(message.id);
    if (message.type === 'error') {
      if (entry.onError) entry.onError(message.message || 'mote error', message);
    } else if (entry.onDone) {
      entry.onDone(message);
    }
  }
});

function sendToMote(payload, handlers) {
  const id = ++nextId;
  pending.set(id, handlers);
  child.stdin.write(JSON.stringify({ ...payload, id }) + '\n');
  return id;
}

function requestOnce(payload) {
  return new Promise((resolve, reject) => {
    sendToMote(payload, {
      onDone: resolve,
      onError: reject,
    });
  });
}

function readJsonBody(req) {
  return new Promise((resolve, reject) => {
    const chunks = [];
    let size = 0;
    let failed = false;
    req.on('data', (chunk) => {
      if (failed) return;
      size += chunk.length;
      if (maxBodyBytes > 0 && size > maxBodyBytes) {
        failed = true;
        const error = new Error('request body too large');
        error.statusCode = 413;
        reject(error);
        req.resume();
        return;
      }
      chunks.push(chunk);
    });
    req.on('end', () => {
      if (failed) return;
      const body = Buffer.concat(chunks).toString('utf8');
      if (!body.trim()) {
        resolve({});
        return;
      }
      try {
        resolve(JSON.parse(body));
      } catch (error) {
        reject(new Error(`invalid JSON body: ${error.message}`));
      }
    });
    req.on('error', (error) => {
      if (!failed) reject(error);
    });
  });
}

function authorized(req) {
  if (!token) return true;
  const provided = Buffer.from(req.headers.authorization || '');
  const expected = Buffer.from(`Bearer ${token}`);
  return (
    provided.length === expected.length && crypto.timingSafeEqual(provided, expected)
  );
}

function sendJson(res, status, value) {
  const body = JSON.stringify(value);
  res.writeHead(status, {
    'content-type': 'application/json; charset=utf-8',
    'content-length': Buffer.byteLength(body),
    'cache-control': 'no-store',
    'x-content-type-options': 'nosniff',
  });
  res.end(body);
}

function artifactMimeType(name) {
  const extension = path.extname(name).slice(1).toLowerCase();
  switch (extension) {
    case 'png':
      return 'image/png';
    case 'jpg':
    case 'jpeg':
      return 'image/jpeg';
    case 'webp':
      return 'image/webp';
    case 'gif':
      return 'image/gif';
    case 'svg':
      return 'image/svg+xml';
    case 'mp3':
      return 'audio/mpeg';
    case 'wav':
      return 'audio/wav';
    case 'ogg':
      return 'audio/ogg';
    case 'flac':
      return 'audio/flac';
    case 'mp4':
      return 'video/mp4';
    case 'webm':
      return 'video/webm';
    case 'pdf':
      return 'application/pdf';
    case 'json':
      return 'application/json';
    case 'txt':
      return 'text/plain; charset=utf-8';
    default:
      return 'application/octet-stream';
  }
}

// Resolve `<home>/artifacts/media/<name>` and verify the real path stays inside
// the media directory, so traversal or symlinks cannot expose other files.
function resolveArtifact(name) {
  if (!/^[A-Za-z0-9][A-Za-z0-9._-]*$/.test(name) || name.includes('..')) {
    return null;
  }
  let rawHome = process.env.MOTE_HOME || process.env.TINY_AGENT_HOME;
  let home = rawHome
    ? rawHome
    : (() => {
        const base = os.homedir();
        const current = path.join(base, '.mote');
        const legacy = path.join(base, '.tiny-agent');
        return !fs.existsSync(current) && fs.existsSync(legacy) ? legacy : current;
      })();
  const mediaDir = path.resolve(home, 'artifacts', 'media');
  const candidate = path.resolve(mediaDir, name);
  if (path.dirname(candidate) !== mediaDir) return null;
  let realDir;
  try {
    realDir = fs.realpathSync(mediaDir);
  } catch {
    return null;
  }
  let realCandidate;
  try {
    realCandidate = fs.realpathSync(candidate);
  } catch {
    return null;
  }
  const relative = path.relative(realDir, realCandidate);
  if (!relative || relative.startsWith('..') || path.isAbsolute(relative)) return null;
  return { path: realCandidate, mime: artifactMimeType(name) };
}

const server = http.createServer(async (req, res) => {
  const url = new URL(req.url || '/', 'http://127.0.0.1');
  try {
    if (url.pathname !== '/health' && !authorized(req)) {
      sendJson(res, 401, { error: 'unauthorized' });
      return;
    }
    if (req.method === 'GET' && url.pathname === '/health') {
      sendJson(res, 200, { ok: true });
      return;
    }
    if (req.method === 'GET' && url.pathname === '/tools') {
      const response = await requestOnce({ type: 'list_tools' });
      sendJson(res, 200, { tools: response.tools || [] });
      return;
    }
    if (req.method === 'GET' && url.pathname.startsWith('/artifacts/media/')) {
      const name = decodeURIComponent(url.pathname.slice('/artifacts/media/'.length));
      const resolved = resolveArtifact(name);
      if (!resolved) {
        sendJson(res, 404, { error: 'artifact not found' });
        return;
      }
      const bytes = await fs.promises.readFile(resolved.path);
      res.writeHead(200, {
        'content-type': resolved.mime,
        'content-length': bytes.length,
        'cache-control': 'no-store',
        'x-content-type-options': 'nosniff',
      });
      res.end(bytes);
      return;
    }
    if (req.method === 'GET' && url.pathname === '/sessions') {
      const response = await requestOnce({ type: 'list_sessions' });
      sendJson(res, 200, {
        sessions: response.sessions || [],
        details: response.details || [],
      });
      return;
    }
    if (req.method === 'POST' && url.pathname === '/sessions/rename') {
      const body = await readJsonBody(req);
      const payload = { type: 'rename' };
      if (typeof body.session === 'string') payload.session = body.session;
      if (typeof body.title === 'string') payload.title = body.title;
      if (typeof body.new_session === 'string') payload.new_session = body.new_session;
      const response = await requestOnce(payload);
      sendJson(res, 200, response);
      return;
    }
    if (req.method === 'POST' && url.pathname === '/sessions/delete') {
      const body = await readJsonBody(req);
      const payload = { type: 'delete' };
      if (typeof body.session === 'string') payload.session = body.session;
      const response = await requestOnce(payload);
      sendJson(res, 200, response);
      return;
    }
    if (req.method === 'POST' && url.pathname === '/sessions/export') {
      const body = await readJsonBody(req);
      const payload = { type: 'export' };
      if (typeof body.session === 'string') payload.session = body.session;
      const response = await requestOnce(payload);
      sendJson(res, 200, response);
      return;
    }
    if (req.method === 'POST' && url.pathname === '/cancel') {
      const body = await readJsonBody(req);
      const payload = { type: 'cancel' };
      if (body.target !== undefined && body.target !== null) payload.target = body.target;
      if (typeof body.session === 'string') payload.session = body.session;
      if (payload.target === undefined && payload.session === undefined) {
        sendJson(res, 400, { error: 'target or session is required' });
        return;
      }
      const response = await requestOnce(payload);
      sendJson(res, 200, response);
      return;
    }
    if (req.method === 'POST' && url.pathname === '/inspect') {
      const body = await readJsonBody(req);
      const payload = { type: 'inspect' };
      if (typeof body.session === 'string') payload.session = body.session;
      if (typeof body.prompt === 'string') payload.prompt = body.prompt;
      const response = await requestOnce(payload);
      sendJson(res, 200, response);
      return;
    }
    if (req.method === 'POST' && url.pathname === '/send') {
      const body = await readJsonBody(req);
      const text = typeof body.text === 'string' ? body.text : '';
      const media = Array.isArray(body.media)
        ? body.media
        : Array.isArray(body.parts)
          ? body.parts
          : [];
      if (!text.trim() && media.length === 0) {
        sendJson(res, 400, { error: 'text is required' });
        return;
      }
      const session =
        typeof body.session === 'string' && body.session.trim()
          ? body.session.trim()
          : 'default';
      res.writeHead(200, {
        'content-type': 'text/event-stream; charset=utf-8',
        'cache-control': 'no-cache',
        connection: 'keep-alive',
      });
      res.write(': connected\n\n');
      let finished = false;
      let sendId;
      const heartbeat =
        heartbeatMs > 0
          ? setInterval(() => {
              if (!finished) res.write(': ping\n\n');
            }, heartbeatMs)
          : null;
      const cleanup = () => {
        if (heartbeat) clearInterval(heartbeat);
      };
      res.on('close', () => {
        cleanup();
        if (!finished && sendId !== undefined) {
          sendToMote(
            { type: 'cancel', target: sendId },
            { onDone: () => {}, onError: () => {} },
          );
        }
      });
      const request = { type: 'send', session, text };
      if (media.length) request.media = media;
      sendId = sendToMote(
        request,
        {
          onEvent: (event) => {
            res.write(`event: ${event.event || 'event'}\ndata: ${JSON.stringify(event)}\n\n`);
          },
          onDone: (message) => {
            finished = true;
            cleanup();
            res.write(`event: done\ndata: ${JSON.stringify(message)}\n\n`);
            res.end();
          },
          onError: (message, raw) => {
            finished = true;
            cleanup();
            const payload =
              raw && raw.cancelled
                ? { ...raw }
                : { type: 'error', message };
            res.write(`event: error\ndata: ${JSON.stringify(payload)}\n\n`);
            res.end();
          },
        },
      );
      return;
    }
    sendJson(res, 404, { error: 'not found' });
  } catch (error) {
    const status =
      Number.isInteger(error.statusCode) && error.statusCode >= 400
        ? error.statusCode
        : 400;
    if (!res.headersSent) sendJson(res, status, { error: error.message });
    else res.end();
  }
});

server.listen(port, host, () => {
  const address = server.address();
  const boundPort = address && typeof address === 'object' ? address.port : port;
  console.log(`mote http bridge listening on http://${host}:${boundPort}`);
});

function shutdown() {
  try {
    child.stdin.end();
  } catch {}
  server.close(() => process.exit(0));
  setTimeout(() => process.exit(0), 500).unref();
}
process.on('SIGINT', shutdown);
process.on('SIGTERM', shutdown);
