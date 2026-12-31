// Example long-term memory extension backed by one JSON file.
// Contract: JSON arguments on stdin -> result text on stdout.
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');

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

let input = '';
process.stdin.setEncoding('utf8');
process.stdin.on('data', (chunk) => (input += chunk));
process.stdin.on('end', () => {
  let args;
  try {
    args = JSON.parse(input || '{}');
  } catch (error) {
    process.stdout.write(`memory: invalid arguments JSON: ${error.message}\n`);
    process.exit(2);
  }
  const operation = String(args.operation || '');
  const records = load();
  if (operation === 'remember') {
    const name = String(args.name || '').trim();
    const content = String(args.content || '').trim();
    if (!name || !content) {
      process.stdout.write('memory: remember needs name and content\n');
      process.exit(2);
    }
    const existing = records.find((record) => record.name === name);
    if (existing) {
      existing.content = content;
      existing.updated_at = Date.now();
    } else {
      records.push({ name, content, updated_at: Date.now() });
    }
    save(records);
    process.stdout.write(JSON.stringify({ ok: true, name, count: records.length }));
    return;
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
    process.stdout.write(JSON.stringify({ records: hits }));
    return;
  }
  if (operation === 'list') {
    process.stdout.write(JSON.stringify({ records }));
    return;
  }
  if (operation === 'forget') {
    const name = String(args.name || '');
    const next = records.filter((record) => record.name !== name);
    save(next);
    process.stdout.write(JSON.stringify({ ok: true, count: next.length }));
    return;
  }
  process.stdout.write('memory: operation must be remember, search, list or forget\n');
  process.exit(2);
});
