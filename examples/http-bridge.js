#!/usr/bin/env node
// Minimal local HTTP/SSE bridge in front of `mote serve`.
// Usage: node examples/http-bridge.js [port]
// Endpoints: GET /health, GET /tools, GET /sessions, POST /inspect, POST /send, POST /cancel
// Local example only; add authentication/reverse-proxy controls before exposing remotely.

const http = require('node:http');
const fs = require('node:fs');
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
      if (entry.onError) entry.onError(message.message || 'mote error');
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
    let body = '';
    req.setEncoding('utf8');
    req.on('data', (chunk) => {
      body += chunk;
      if (body.length > 4 * 1024 * 1024) {
        reject(new Error('request body too large'));
        req.destroy();
      }
    });
    req.on('end', () => {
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
    req.on('error', reject);
  });
}

function sendJson(res, status, value) {
  const body = JSON.stringify(value);
  res.writeHead(status, {
    'content-type': 'application/json; charset=utf-8',
    'content-length': Buffer.byteLength(body),
  });
  res.end(body);
}

const server = http.createServer(async (req, res) => {
  const url = new URL(req.url || '/', 'http://127.0.0.1');
  try {
    if (req.method === 'GET' && url.pathname === '/health') {
      sendJson(res, 200, { ok: true });
      return;
    }
    if (req.method === 'GET' && url.pathname === '/tools') {
      const response = await requestOnce({ type: 'list_tools' });
      sendJson(res, 200, { tools: response.tools || [] });
      return;
    }
    if (req.method === 'GET' && url.pathname === '/sessions') {
      const response = await requestOnce({ type: 'list_sessions' });
      sendJson(res, 200, { sessions: response.sessions || [] });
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
      if (!text.trim()) {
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
      sendToMote(
        { type: 'send', session, text },
        {
          onEvent: (event) => {
            res.write(`event: ${event.event || 'event'}\ndata: ${JSON.stringify(event)}\n\n`);
          },
          onDone: (message) => {
            res.write(`event: done\ndata: ${JSON.stringify(message)}\n\n`);
            res.end();
          },
          onError: (message) => {
            res.write(
              `event: error\ndata: ${JSON.stringify({ type: 'error', message })}\n\n`,
            );
            res.end();
          },
        },
      );
      return;
    }
    sendJson(res, 404, { error: 'not found' });
  } catch (error) {
    if (!res.headersSent) sendJson(res, 400, { error: error.message });
    else res.end();
  }
});

server.listen(port, '127.0.0.1', () => {
  console.log(`mote http bridge listening on http://127.0.0.1:${port}`);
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
