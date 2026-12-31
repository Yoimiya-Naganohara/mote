#!/usr/bin/env node
// Local benchmark for mote serve + mock provider.
// Usage: node scripts/bench.js [turns]
// Requires a built release binary: cargo build --release --locked.

const http = require('node:http');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { spawn } = require('node:child_process');

const repo = path.resolve(__dirname, '..');
const exe = path.join(
  repo,
  'target',
  'release',
  process.platform === 'win32' ? 'mote.exe' : 'mote',
);
const args = process.argv.slice(2);
const check = args.includes('--check');
const turns = Number(args.find((arg) => !arg.startsWith('--')) || 200);
const home = fs.mkdtempSync(path.join(os.tmpdir(), 'mote-bench-'));

if (!fs.existsSync(exe)) {
  console.error(`release binary not found: ${exe}\nrun: cargo build --release --locked`);
  process.exit(1);
}

const server = http.createServer((req, res) => {
  let body = '';
  req.on('data', (chunk) => (body += chunk));
  req.on('end', () => {
    let parsed = {};
    try {
      parsed = JSON.parse(body);
    } catch {}
    const messages = parsed.messages || [];
    const last = messages[messages.length - 1];
    res.writeHead(200, { 'content-type': 'text/event-stream', connection: 'close' });
    if (last && last.role === 'user') {
      const text = String(last.content || '');
      if (text.startsWith('plain') || text.startsWith('worker')) {
        const name = text.startsWith('worker') ? 'echo_worker' : 'echo';
        res.write(
          `data: ${JSON.stringify({
            choices: [
              {
                delta: {
                  tool_calls: [
                    {
                      index: 0,
                      id: 'call_bench',
                      function: { name, arguments: '{"text":"hi"}' },
                    },
                  ],
                },
              },
            ],
          })}\n\n`,
        );
      } else {
        res.write(
          `data: ${JSON.stringify({ choices: [{ delta: { content: 'ok' } }] })}\n\n`,
        );
      }
    } else if (last && last.role === 'tool') {
      res.write(
        `data: ${JSON.stringify({ choices: [{ delta: { content: 'tool-ok' } }] })}\n\n`,
      );
    } else {
      res.write(
        `data: ${JSON.stringify({ choices: [{ delta: { content: 'ok' } }] })}\n\n`,
      );
    }
    res.write('data: [DONE]\n\n');
    res.end();
  });
});

function percentile(values, p) {
  const sorted = [...values].sort((a, b) => a - b);
  const index = Math.min(
    sorted.length - 1,
    Math.max(0, Math.ceil((p / 100) * sorted.length) - 1),
  );
  return sorted[index];
}

function stats(values) {
  return {
    p50_ms: percentile(values, 50),
    p95_ms: percentile(values, 95),
    max_ms: Math.max(...values),
  };
}

async function main() {
  await new Promise((resolve) => server.listen(0, '127.0.0.1', resolve));
  const port = server.address().port;
  fs.writeFileSync(
    path.join(home, 'config.json'),
    JSON.stringify(
      {
        base_url: `http://127.0.0.1:${port}`,
        model: 'bench-model',
        api_key: 'x',
        extensions: [path.join(repo, 'examples')],
      },
      null,
      2,
    ),
  );

  const serve = spawn(exe, ['serve'], {
    cwd: repo,
    env: { ...process.env, MOTE_HOME: home },
    stdio: ['pipe', 'pipe', 'inherit'],
  });
  let buffer = '';
  let nextId = 0;
  const pending = new Map();
  serve.stdout.setEncoding('utf8');
  serve.stdout.on('data', (chunk) => {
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
        if (message.event === 'text_delta') entry.text += message.text || '';
        continue;
      }
      pending.delete(message.id);
      if (message.type === 'error') entry.reject(new Error(message.message));
      else entry.resolve(message.text ?? entry.text);
    }
  });

  function send(session, text) {
    return new Promise((resolve, reject) => {
      const id = ++nextId;
      pending.set(id, { resolve, reject, text: '' });
      serve.stdin.write(JSON.stringify({ type: 'send', id, session, text }) + '\n');
    });
  }

  await send('warm', 'hello');
  const textLatency = [];
  const startText = Date.now();
  for (let index = 0; index < turns; index += 1) {
    const started = Date.now();
    const answer = await send(`bench-${index % 8}`, 'hello');
    if (answer !== 'ok') throw new Error(`bad answer: ${answer}`);
    textLatency.push(Date.now() - started);
  }
  const textElapsed = Date.now() - startText;

  const plainLatency = [];
  for (let index = 0; index < 20; index += 1) {
    const started = Date.now();
    const answer = await send('plain-bench', `plain ${index}`);
    if (answer !== 'tool-ok') throw new Error(`bad plain answer: ${answer}`);
    plainLatency.push(Date.now() - started);
  }
  const workerLatency = [];
  for (let index = 0; index < 20; index += 1) {
    const started = Date.now();
    const answer = await send('worker-bench', `worker ${index}`);
    if (answer !== 'tool-ok') throw new Error(`bad worker answer: ${answer}`);
    workerLatency.push(Date.now() - started);
  }

  const textStats = {
    count: turns,
    elapsed_ms: textElapsed,
    turns_per_sec: Number((turns / (textElapsed / 1000)).toFixed(1)),
    ...stats(textLatency),
  };
  const plainStats = stats(plainLatency);
  const workerStats = stats(workerLatency);
  console.log(
    JSON.stringify(
      {
        text_turns: textStats,
        plain_echo_tool: plainStats,
        persistent_echo_worker_tool: workerStats,
      },
      null,
      2,
    ),
  );

  if (check) {
    const minTps = Number(process.env.MOTE_BENCH_MIN_TPS || 5);
    const maxWorkerP95 = Number(process.env.MOTE_BENCH_MAX_WORKER_P95_MS || 5000);
    if (textStats.turns_per_sec < minTps) {
      console.error(`benchmark regression: text turns/sec ${textStats.turns_per_sec} < ${minTps}`);
      process.exitCode = 1;
    }
    if (workerStats.p95_ms > maxWorkerP95) {
      console.error(
        `benchmark regression: persistent worker p95 ${workerStats.p95_ms}ms > ${maxWorkerP95}ms`,
      );
      process.exitCode = 1;
    }
  }

  serve.stdin.end();
  await new Promise((resolve) => setTimeout(resolve, 200));
  try {
    serve.kill();
  } catch {}
  server.close();
  await new Promise((resolve) => setTimeout(resolve, 100));
  try {
    fs.rmSync(home, { recursive: true, force: true });
  } catch {}
}

main().catch((error) => {
  console.error(error);
  process.exit(1);
});
