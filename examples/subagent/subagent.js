#!/usr/bin/env node
// External sub-agent tool extension: runs a child `mote run` agent turn in a
// separate session and returns the final answer. Recursion is depth-limited.
const fs = require('node:fs');
const path = require('node:path');
const { spawnSync } = require('node:child_process');

function findMote() {
  if (process.env.MOTE_BIN) return process.env.MOTE_BIN;
  const suffix = process.platform === 'win32' ? '.exe' : '';
  const candidates = [
    path.join(__dirname, '..', '..', 'target', 'release', `mote${suffix}`),
    path.join(__dirname, '..', '..', 'target', 'debug', `mote${suffix}`),
  ];
  for (const candidate of candidates) {
    if (fs.existsSync(candidate)) return candidate;
  }
  return 'mote';
}

let input = '';
process.stdin.setEncoding('utf8');
process.stdin.on('data', (chunk) => (input += chunk));
process.stdin.on('end', () => {
  let args = {};
  try {
    args = JSON.parse(input || '{}');
  } catch (error) {
    process.stderr.write(`subagent: invalid arguments JSON: ${error.message}\n`);
    process.exit(2);
  }
  const prompt = typeof args.prompt === 'string' ? args.prompt.trim() : '';
  if (!prompt) {
    process.stderr.write('subagent: prompt is required\n');
    process.exit(2);
  }
  const depth = Number(process.env.MOTE_SUBAGENT_DEPTH || 0);
  const maxDepth = Number(process.env.MOTE_SUBAGENT_MAX_DEPTH || 2);
  if (Number.isFinite(depth) && Number.isFinite(maxDepth) && depth >= maxDepth) {
    process.stderr.write(`subagent: recursion limit reached (${maxDepth})\n`);
    process.exit(2);
  }
  const session =
    typeof args.session === 'string' && args.session.trim()
      ? args.session.trim()
      : `sub-${Date.now().toString(36)}-${process.pid}`;
  const timeoutMs =
    Number.isFinite(Number(args.timeout_ms)) && Number(args.timeout_ms) > 0
      ? Math.trunc(Number(args.timeout_ms))
      : 120000;
  const env = {
    ...process.env,
    MOTE_SUBAGENT_DEPTH: String(depth + 1),
    MOTE_SUBAGENT_MAX_DEPTH: String(maxDepth),
  };
  const result = spawnSync(findMote(), ['run', '--session', session, prompt], {
    cwd: typeof args.cwd === 'string' && args.cwd.trim() ? args.cwd : process.cwd(),
    env,
    encoding: 'utf8',
    timeout: timeoutMs,
    maxBuffer: 16 * 1024 * 1024,
    windowsHide: true,
  });
  if (result.error) {
    process.stderr.write(`subagent: failed to run mote: ${result.error.message}\n`);
    process.exit(1);
  }
  if (result.stderr) process.stderr.write(result.stderr);
  if (result.status !== 0) {
    if (result.stdout && result.stdout.trim()) {
      process.stderr.write(`${result.stdout.trim()}\n`);
    }
    process.exit(result.status || 1);
  }
  process.stdout.write((result.stdout || '').trim());
});
