// Developer tool pack: read_file / write_file / sh.
// Reads one JSON object on stdin, prints the result on stdout.
const fs = require('node:fs');
const path = require('node:path');
const { exec } = require('node:child_process');

const mode = process.argv[2] || '';
let input = '';
process.stdin.setEncoding('utf8');
process.stdin.on('data', (chunk) => (input += chunk));
process.stdin.on('end', () => {
  let args;
  try {
    args = JSON.parse(input || '{}');
  } catch (error) {
    process.stderr.write(`invalid arguments JSON: ${error.message}\n`);
    process.exit(2);
  }
  if (mode === 'read_file') return readFile(args);
  if (mode === 'write_file') return writeFile(args);
  if (mode === 'sh') return runShell(args);
  process.stderr.write(`unknown devtools mode: ${mode}\n`);
  process.exit(2);
});

function readFile(args) {
  const file = typeof args.path === 'string' ? args.path : '';
  if (!file.trim()) {
    process.stderr.write('read_file requires `path`\n');
    process.exit(2);
  }
  let text;
  try {
    text = fs.readFileSync(file, 'utf8');
  } catch (error) {
    process.stderr.write(`read_file: ${error.message}\n`);
    process.exit(1);
  }
  const offset = Number.isInteger(args.offset) && args.offset > 1 ? args.offset - 1 : 0;
  const limit = Number.isInteger(args.limit) && args.limit > 0 ? args.limit : 0;
  if (offset > 0 || limit > 0) {
    const lines = text.split(/\r?\n/);
    const end = limit > 0 ? offset + limit : undefined;
    text = lines.slice(offset, end).join('\n');
  }
  process.stdout.write(text);
}

function writeFile(args) {
  const file = typeof args.path === 'string' ? args.path : '';
  if (!file.trim()) {
    process.stderr.write('write_file requires `path`\n');
    process.exit(2);
  }
  if (typeof args.content !== 'string') {
    process.stderr.write('write_file requires string `content`\n');
    process.exit(2);
  }
  const append = args.mode === 'append';
  try {
    fs.mkdirSync(path.dirname(path.resolve(file)), { recursive: true });
    if (append) fs.appendFileSync(file, args.content, 'utf8');
    else fs.writeFileSync(file, args.content, 'utf8');
  } catch (error) {
    process.stderr.write(`write_file: ${error.message}\n`);
    process.exit(1);
  }
  process.stdout.write(
    JSON.stringify({
      ok: true,
      path: file,
      mode: append ? 'append' : 'overwrite',
      bytes: Buffer.byteLength(args.content, 'utf8'),
    }),
  );
}

function runShell(args) {
  const command = typeof args.command === 'string' ? args.command : '';
  if (!command.trim()) {
    process.stderr.write('sh requires `command`\n');
    process.exit(2);
  }
  const timeoutMs =
    Number.isFinite(Number(args.timeout_ms)) && Number(args.timeout_ms) > 0
      ? Math.trunc(Number(args.timeout_ms))
      : 20000;
  const shell =
    process.env.MOTE_SHELL ||
    process.env.TINY_AGENT_SHELL ||
    (process.platform === 'win32' ? 'powershell.exe' : undefined);
  const options = {
    cwd: args.cwd,
    timeout: timeoutMs,
    maxBuffer: 16 * 1024 * 1024,
    windowsHide: true,
    encoding: 'utf8',
  };
  if (shell) options.shell = shell;
  exec(command, options, (error, stdout = '', stderr = '') => {
    const output = stderr
      ? `${stdout}${stdout && !stdout.endsWith('\n') ? '\n' : ''}[stderr]\n${stderr}`
      : stdout;
    if (error) {
      const code = Number.isInteger(error.code) ? error.code : 1;
      const timedOut = error.killed && /timed? ?out/i.test(String(error.message || ''));
      const message = timedOut
        ? `sh: command timed out after ${timeoutMs} ms\n`
        : `sh: ${error.message}\n`;
      process.stdout.write(output || message);
      process.exit(timedOut ? 124 : code === 0 ? 1 : code);
    }
    process.stdout.write(output);
  });
}
