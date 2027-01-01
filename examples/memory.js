// Example long-term memory extension backed by one JSON file.
// One-shot contract: JSON arguments on stdin -> result text on stdout.
// Persistent worker (`--worker`): NDJSON requests {"arguments": {...}} ->
// {"result": "..."} or {"error": "..."}.
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const readline = require('node:readline');

const workerMode = process.argv.includes('--worker');
const file =
  process.env.MOTE_MEMORY_FILE ||
  process.env.TINY_AGENT_MEMORY_FILE ||
  path.join(
    process.env.MOTE_HOME ||
      process.env.TINY_AGENT_HOME ||
      path.join(os.homedir(), '.mote'),
    'memory.json',
  );

function load() {
  try {
    const value = JSON.parse(fs.readFileSync(file, 'utf8'));
    return Array.isArray(value) ? value : [];
  } catch {
    return [];
  }
}

function save(records) {
  fs.mkdirSync(path.dirname(file), { recursive: true });
  const temp = `${file}.${process.pid}.tmp`;
  fs.writeFileSync(temp, JSON.stringify(records, null, 2));
  fs.renameSync(temp, file);
}

function handle(rawArgs) {
  const args = rawArgs && typeof rawArgs === 'object' ? rawArgs : {};
  const operation = String(args.operation || '');
  const records = load();
  if (operation === 'remember') {
    const name = String(args.name || '').trim();
    const content = String(args.content || '').trim();
    if (!name || !content) throw new Error('memory: remember needs name and content');
    const existing = records.find((record) => record.name === name);
    if (existing) {
      existing.content = content;
      existing.updated_at = Date.now();
    } else {
      records.push({ name, content, updated_at: Date.now() });
    }
    save(records);
    return JSON.stringify({ ok: true, name, count: records.length });
  }
  if (operation === 'search') {
    const query = String(args.query || '').toLowerCase();
    const terms = query.split(/\s+/).filter(Boolean);
    const hits = records
      .map((record) => {
        const text = `${record.name} ${record.content}`.toLowerCase();
        const score = terms.filter((term) => text.includes(term)).length;
        return { ...record, score };
      })
      .filter((record) => record.score > 0)
      .sort((a, b) => b.score - a.score)
      .slice(0, Math.max(1, Number(args.limit) || 5));
    return JSON.stringify({ records: hits });
  }
  if (operation === 'list') {
    return JSON.stringify({ records });
  }
  if (operation === 'forget') {
    const name = String(args.name || '');
    const next = records.filter((record) => record.name !== name);
    save(next);
    return JSON.stringify({ ok: true, count: next.length });
  }
  throw new Error('memory: operation must be remember, search, list or forget');
}

function parseArgs(input) {
  try {
    const parsed = JSON.parse(input || '{}');
    return parsed && typeof parsed === 'object' ? parsed : {};
  } catch (error) {
    throw new Error(`memory: invalid arguments JSON: ${error.message}`);
  }
}

if (workerMode) {
  const rl = readline.createInterface({ input: process.stdin, terminal: false });
  const respond = (payload) => process.stdout.write(`${JSON.stringify(payload)}\n`);
  rl.on('line', (line) => {
    if (!line.trim()) return;
    try {
      const request = JSON.parse(line);
      const raw = request && request.arguments;
      const args =
        typeof raw === 'string' ? parseArgs(raw) : raw && typeof raw === 'object' ? raw : {};
      respond({ result: handle(args) });
    } catch (error) {
      respond({ error: String(error && error.message ? error.message : error) });
    }
  });
  rl.on('close', () => process.exit(0));
} else {
  let input = '';
  process.stdin.setEncoding('utf8');
  process.stdin.on('data', (chunk) => (input += chunk));
  process.stdin.on('end', () => {
    try {
      process.stdout.write(handle(parseArgs(input)));
    } catch (error) {
      process.stderr.write(`${error.message}\n`);
      process.exit(2);
    }
  });
}
