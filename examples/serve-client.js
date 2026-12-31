// Minimal Node SDK for the mote serve JSONL protocol.
// Local process transport over stdio; no external dependencies.
const { spawn } = require('node:child_process');
const path = require('node:path');

function defaultExe() {
  if (process.env.MOTE_BIN) return process.env.MOTE_BIN;
  const repo = path.resolve(__dirname, '..');
  return path.join(repo, 'target', 'release', process.platform === 'win32' ? 'mote.exe' : 'mote');
}

class MoteClient {
  constructor(options = {}) {
    const exe = options.exe || defaultExe();
    const cwd = options.cwd || process.cwd();
    const env = { ...process.env, ...(options.env || {}) };
    this.child = spawn(exe, ['serve'], {
      cwd,
      env,
      stdio: ['pipe', 'pipe', 'inherit'],
    });
    this.nextId = 1;
    this.pending = new Map();
    this.buffer = '';
    this.child.stdout.setEncoding('utf8');
    this.child.stdout.on('data', (chunk) => {
      this.buffer += chunk;
      let newline;
      while ((newline = this.buffer.indexOf('\n')) >= 0) {
        const line = this.buffer.slice(0, newline);
        this.buffer = this.buffer.slice(newline + 1);
        if (!line.trim()) continue;
        let message;
        try {
          message = JSON.parse(line);
        } catch {
          continue;
        }
        this._dispatch(message);
      }
    });
    this.child.on('exit', (code) => {
      const error = new Error(`mote serve exited with code ${code}`);
      for (const entry of this.pending.values()) entry.reject(error);
      this.pending.clear();
    });
    this.child.on('error', (error) => {
      for (const entry of this.pending.values()) entry.reject(error);
      this.pending.clear();
    });
  }

  _dispatch(message) {
    const entry = this.pending.get(message.id);
    if (!entry) return;
    if (message.type === 'event') {
      if (entry.onEvent) entry.onEvent(message);
      return;
    }
    this.pending.delete(message.id);
    if (message.type === 'error') {
      const error = new Error(message.message || 'mote error');
      error.cancelled = message.cancelled === true;
      entry.reject(error);
    } else {
      entry.resolve(message);
    }
  }

  _request(payload, handlers = {}) {
    const id = this.nextId++;
    return new Promise((resolve, reject) => {
      this.pending.set(id, { resolve, reject, onEvent: handlers.onEvent });
      this.child.stdin.write(JSON.stringify({ ...payload, id }) + '\n');
    });
  }

  hello() {
    return this._request({ type: 'hello' });
  }

  listSessions() {
    return this._request({ type: 'list_sessions' });
  }

  listTools() {
    return this._request({ type: 'list_tools' });
  }

  inspect(session, prompt) {
    const payload = { type: 'inspect', session };
    if (typeof prompt === 'string') payload.prompt = prompt;
    return this._request(payload);
  }

  send(session, text, options = {}) {
    const id = this.nextId++;
    const signal = options.signal;
    return new Promise((resolve, reject) => {
      const cleanup = () => {
        if (signal) signal.removeEventListener('abort', onAbort);
      };
      const onAbort = () => {
        this.cancel({ target: id }).catch(() => {});
      };
      if (signal) {
        if (signal.aborted) onAbort();
        else signal.addEventListener('abort', onAbort, { once: true });
      }
      this.pending.set(id, {
        onEvent: options.onEvent,
        resolve: (message) => {
          cleanup();
          resolve(message);
        },
        reject: (error) => {
          cleanup();
          reject(error);
        },
      });
      this.child.stdin.write(JSON.stringify({ type: 'send', id, session, text }) + '\n');
    });
  }

  cancel(filters = {}) {
    const payload = { type: 'cancel' };
    if (filters.target !== undefined && filters.target !== null) payload.target = filters.target;
    if (typeof filters.session === 'string') payload.session = filters.session;
    return this._request(payload);
  }

  rename(session, options = {}) {
    const payload = { type: 'rename', session };
    if (typeof options.title === 'string') payload.title = options.title;
    if (typeof options.newSession === 'string') payload.new_session = options.newSession;
    return this._request(payload);
  }

  deleteSession(session) {
    return this._request({ type: 'delete', session });
  }

  exportSession(session) {
    return this._request({ type: 'export', session });
  }

  mount(dir) {
    return this._request({ type: 'mount', dir });
  }

  unmount(dir) {
    return this._request({ type: 'unmount', dir });
  }

  reload() {
    return this._request({ type: 'reload' });
  }

  close() {
    return new Promise((resolve) => {
      if (this.child.exitCode !== null) {
        resolve();
        return;
      }
      const timer = setTimeout(() => {
        try {
          this.child.kill();
        } catch {}
      }, 1000);
      timer.unref();
      this.child.once('exit', () => {
        clearTimeout(timer);
        resolve();
      });
      try {
        this.child.stdin.end();
      } catch {
        resolve();
      }
    });
  }
}

module.exports = { MoteClient };
