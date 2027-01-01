// Developer tool pack: read_file / write_file / sh.
//
// One-shot mode: reads one JSON object on stdin, writes the result on stdout.
// Persistent worker mode (`--worker`): exchanges NDJSON lines, request
// `{"arguments": {...}}`, response `{"result": "..."}` or `{"error": "..."}`.
const fs = require('node:fs');
const path = require('node:path');
const readline = require('node:readline');
const { exec } = require('node:child_process');

const workerMode = process.argv.includes('--worker');
const mode = process.argv.slice(2).find((arg) => !arg.startsWith('--')) || '';
const MAX_IMAGE_BYTES = 24 * 1024 * 1024;
const IMAGE_MIME = {
  png: 'image/png',
  jpg: 'image/jpeg',
  jpeg: 'image/jpeg',
  gif: 'image/gif',
  webp: 'image/webp',
};

function readFile(args) {
  const file = typeof args.path === 'string' ? args.path : '';
  if (!file.trim()) throw new Error('read_file requires `path`');
  const extension = path.extname(file).slice(1).toLowerCase();
  const imageMime = IMAGE_MIME[extension];
  let text;
  try {
    if (imageMime) {
      const bytes = fs.readFileSync(file);
      if (bytes.length > MAX_IMAGE_BYTES) {
        throw new Error(`image too large (${bytes.length} bytes; max ${MAX_IMAGE_BYTES})`);
      }
      return JSON.stringify({
        mote_content: [
          {
            type: 'image',
            mime_type: imageMime,
            data: bytes.toString('base64'),
            name: path.basename(file),
          },
        ],
      });
    }
    text = fs.readFileSync(file, 'utf8');
  } catch (error) {
    throw new Error(`read_file: ${error.message}`);
  }
  const offset = Number.isInteger(args.offset) && args.offset > 1 ? args.offset - 1 : 0;
  const limit = Number.isInteger(args.limit) && args.limit > 0 ? args.limit : 0;
  if (offset > 0 || limit > 0) {
    const lines = text.split(/\r?\n/);
    const end = limit > 0 ? offset + limit : undefined;
    text = lines.slice(offset, end).join('\n');
  }
  return text;
}

function writeFile(args) {
  const file = typeof args.path === 'string' ? args.path : '';
  if (!file.trim()) throw new Error('write_file requires `path`');
  if (typeof args.content !== 'string') throw new Error('write_file requires string `content`');
  const append = args.mode === 'append';
  try {
    fs.mkdirSync(path.dirname(path.resolve(file)), { recursive: true });
    if (append) fs.appendFileSync(file, args.content, 'utf8');
    else fs.writeFileSync(file, args.content, 'utf8');
  } catch (error) {
    throw new Error(`write_file: ${error.message}`);
  }
  return JSON.stringify({
    ok: true,
    path: file,
    mode: append ? 'append' : 'overwrite',
    bytes: Buffer.byteLength(args.content, 'utf8'),
  });
}

function hasOnPath(executable) {
  const pathValue = process.env.PATH || process.env.Path || '';
  for (const dir of pathValue.split(path.delimiter)) {
    if (!dir) continue;
    try {
      if (fs.existsSync(path.join(dir, executable))) return true;
    } catch {
      // ignore unreadable PATH entries
    }
  }
  return false;
}

function defaultShell() {
  if (process.platform !== 'win32') return undefined;
  return hasOnPath('pwsh.exe') ? 'pwsh' : 'powershell.exe';
}

function selectedShell() {
  return process.env.MOTE_SHELL || process.env.TINY_AGENT_SHELL || defaultShell();
}

function isPowerShell(shell) {
  if (!shell) return false;
  const name = path.basename(String(shell)).toLowerCase();
  return name === 'pwsh' || name === 'pwsh.exe' || name === 'powershell' || name === 'powershell.exe';
}

// Long-lived PowerShell host: reads base64 commands from stdin, executes each
// in a script block and writes `id\tcode\tbase64(output)` lines to stdout.
const POWERSHELL_HOST = [
  "$ErrorActionPreference = 'Continue'",
  '$ProgressPreference = "SilentlyContinue"',
  'try { [Console]::OutputEncoding = New-Object System.Text.UTF8Encoding($false) } catch {}',
  'while ($true) {',
  '  $line = [Console]::In.ReadLine()',
  '  if ($null -eq $line) { break }',
  '  if (-not $line) { continue }',
  '  $parts = $line.Split([char]9)',
  '  if ($parts.Length -lt 3) { continue }',
  '  $id = $parts[0]',
  '  $code = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($parts[1]))',
  '  $cwd = [Text.Encoding]::UTF8.GetString([Convert]::FromBase64String($parts[2]))',
  '  $exitCode = 0',
  '  $text = ""',
  '  try {',
  '    if ($cwd) { Set-Location -LiteralPath $cwd }',
  '    $global:LASTEXITCODE = 0',
  '    $sb = [ScriptBlock]::Create($code)',
  '    $text = & $sb *>&1 | Out-String -Width 4096',
  '    if ($LASTEXITCODE -is [int] -and $LASTEXITCODE -ne 0) { $exitCode = $LASTEXITCODE }',
  '  } catch {',
  '    $text = $text + [string]$_.Exception.Message + [Environment]::NewLine',
  '    $exitCode = 1',
  '  }',
  '  $bytes = [Text.Encoding]::UTF8.GetBytes([string]$text)',
  '  $b64 = [Convert]::ToBase64String($bytes)',
  '  [Console]::Out.WriteLine($id + [char]9 + $exitCode + [char]9 + $b64)',
  '  [Console]::Out.Flush()',
  '}',
].join('\n');

function killProcessTree(child) {
  if (!child || child.exitCode !== null) return;
  try {
    if (process.platform === 'win32') {
      const killer = require('node:child_process').spawn('taskkill', ['/F', '/T', '/PID', String(child.pid)], {
        stdio: 'ignore',
        windowsHide: true,
      });
      killer.unref();
    } else {
      child.kill('SIGKILL');
    }
  } catch {
    try {
      child.kill();
    } catch {
      // ignore
    }
  }
}

class PersistentPowerShell {
  constructor(shell) {
    this.shell = shell;
    this.child = null;
    this.pending = null;
    this.buffer = '';
    this.stderr = '';
    this.seq = 0;
    this.alive = false;
  }

  start() {
    if (this.alive && this.child) return;
    const { spawn } = require('node:child_process');
    const encoded = Buffer.from(POWERSHELL_HOST, 'utf16le').toString('base64');
    const child = spawn(
      this.shell,
      ['-NoLogo', '-NoProfile', '-NonInteractive', '-EncodedCommand', encoded],
      { stdio: ['pipe', 'pipe', 'pipe'], windowsHide: true },
    );
    this.child = child;
    this.alive = true;
    this.buffer = '';
    this.stderr = '';
    child.stdout.setEncoding('utf8');
    child.stdout.on('data', (chunk) => {
      if (this.child !== child) return;
      this.buffer += chunk;
      let newline;
      while ((newline = this.buffer.indexOf('\n')) >= 0) {
        const line = this.buffer.slice(0, newline).replace(/\r$/, '');
        this.buffer = this.buffer.slice(newline + 1);
        this.onLine(line);
      }
    });
    child.stderr.setEncoding('utf8');
    child.stderr.on('data', (chunk) => {
      if (this.child !== child) return;
      this.stderr = `${this.stderr}${chunk}`.slice(-4000);
    });
    child.on('error', (error) => {
      if (this.child !== child) return;
      this.fail(new Error(`sh: shell error: ${error.message}`));
    });
    child.on('exit', (code, signal) => {
      if (this.child !== child) return;
      const detail = this.stderr.trim();
      this.fail(
        new Error(
          `sh: shell exited unexpectedly (${code ?? signal ?? 'unknown'})${detail ? `: ${detail}` : ''}`,
        ),
      );
    });
  }

  onLine(line) {
    if (!line || !this.pending) return;
    const parts = line.split('\t');
    if (parts.length < 3 || parts[0] !== this.pending.id) return;
    const pending = this.pending;
    this.pending = null;
    clearTimeout(pending.timer);
    const code = Number(parts[1]);
    const output = Buffer.from(parts[2], 'base64').toString('utf8');
    pending.resolve({ output, code: Number.isFinite(code) ? code : 1 });
  }

  fail(error) {
    this.alive = false;
    this.child = null;
    const pending = this.pending;
    this.pending = null;
    if (pending) {
      clearTimeout(pending.timer);
      pending.reject(error);
    }
  }

  close() {
    const child = this.child;
    this.alive = false;
    this.child = null;
    const pending = this.pending;
    this.pending = null;
    if (pending) {
      clearTimeout(pending.timer);
      pending.reject(new Error('sh: shell closed'));
    }
    killProcessTree(child);
  }

  run(command, cwd, timeoutMs) {
    this.start();
    const id = String(++this.seq);
    const encodedCommand = Buffer.from(command, 'utf8').toString('base64');
    const encodedCwd = Buffer.from(cwd || '', 'utf8').toString('base64');
    return new Promise((resolve, reject) => {
      const timer = setTimeout(() => {
        if (this.pending && this.pending.id === id) {
          this.pending = null;
          this.close();
          reject(new Error(`sh: command timed out after ${timeoutMs} ms`));
        }
      }, timeoutMs);
      this.pending = { id, resolve, reject, timer };
      try {
        this.child.stdin.write(`${id}\t${encodedCommand}\t${encodedCwd}\n`, (error) => {
          if (error && this.pending && this.pending.id === id) {
            this.pending = null;
            clearTimeout(timer);
            this.close();
            reject(new Error(`sh: write shell: ${error.message}`));
          }
        });
      } catch (error) {
        this.pending = null;
        clearTimeout(timer);
        this.close();
        reject(new Error(`sh: write shell: ${error.message}`));
      }
    });
  }
}

let persistentPowerShell = null;

function persistentShellEnabled(shell) {
  if (process.platform !== 'win32' || !isPowerShell(shell)) return false;
  const flag = String(process.env.MOTE_SHELL_PERSISTENT ?? '').trim().toLowerCase();
  return !['0', 'false', 'off', 'no'].includes(flag);
}

function runShellOneShot(command, cwd, timeoutMs, shell) {
  return new Promise((resolve, reject) => {
    const options = {
      cwd,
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
        const timedOut = error.killed && /timed? ?out/i.test(String(error.message || ''));
        const message = timedOut
          ? `sh: command timed out after ${timeoutMs} ms\n`
          : `sh: ${error.message}\n`;
        const combined = output ? `${output}${output.endsWith('\n') ? '' : '\n'}${message}` : message;
        reject(new Error(combined));
        return;
      }
      resolve(output);
    });
  });
}

async function runShell(args) {
  const command = typeof args.command === 'string' ? args.command : '';
  if (!command.trim()) throw new Error('sh requires `command`');
  const timeoutMs =
    Number.isFinite(Number(args.timeout_ms)) && Number(args.timeout_ms) > 0
      ? Math.trunc(Number(args.timeout_ms))
      : 20000;
  const shell = selectedShell();
  const cwd = args.cwd ? path.resolve(process.cwd(), String(args.cwd)) : process.cwd();
  if (workerMode && persistentShellEnabled(shell)) {
    if (!persistentPowerShell) persistentPowerShell = new PersistentPowerShell(shell);
    const result = await persistentPowerShell.run(command, cwd, timeoutMs);
    if (result.code !== 0) {
      const output = result.output || '';
      const message = `sh: command exited with code ${result.code}\n`;
      throw new Error(output ? `${output}${output.endsWith('\n') ? '' : '\n'}${message}` : message);
    }
    return result.output;
  }
  return runShellOneShot(command, cwd, timeoutMs, shell);
}

process.on('exit', () => {
  if (persistentPowerShell) persistentPowerShell.close();
});

async function runMode(modeName, args) {
  if (modeName === 'read_file') return readFile(args);
  if (modeName === 'write_file') return writeFile(args);
  if (modeName === 'sh') return runShell(args);
  throw new Error(`unknown devtools mode: ${modeName}`);
}

function parseArgs(input) {
  try {
    const parsed = JSON.parse(input || '{}');
    return parsed && typeof parsed === 'object' ? parsed : {};
  } catch (error) {
    throw new Error(`invalid arguments JSON: ${error.message}`);
  }
}

if (workerMode) {
  const rl = readline.createInterface({ input: process.stdin, terminal: false });
  let queue = Promise.resolve();
  const respond = (payload) => process.stdout.write(`${JSON.stringify(payload)}\n`);
  rl.on('line', (line) => {
    queue = queue.then(async () => {
      if (!line.trim()) return;
      try {
        const request = JSON.parse(line);
        const raw = request && request.arguments;
        const args =
          typeof raw === 'string'
            ? parseArgs(raw)
            : raw && typeof raw === 'object'
              ? raw
              : {};
        const result = await runMode(mode, args);
        respond({ result: String(result) });
      } catch (error) {
        respond({ error: String(error && error.message ? error.message : error) });
      }
    });
  });
  rl.on('close', () => {
    queue.then(() => process.exit(0));
  });
} else {
  let input = '';
  process.stdin.setEncoding('utf8');
  process.stdin.on('data', (chunk) => (input += chunk));
  process.stdin.on('end', () => {
    runMode(mode, parseArgs(input))
      .then((result) => {
        process.stdout.write(String(result));
      })
      .catch((error) => {
        process.stderr.write(`${error.message}\n`);
        process.exit(1);
      });
  });
}
