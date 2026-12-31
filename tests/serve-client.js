// Integration test for examples/serve-client.js.
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { MoteClient } = require('../examples/serve-client.js');

const repo = path.resolve(__dirname, '..');
const motebin = process.env.MOTE_BIN || path.join(repo, 'target', 'release', process.platform === 'win32' ? 'mote.exe' : 'mote');
const home = fs.mkdtempSync(path.join(os.tmpdir(), 'mote-client-test-'));

const provider = path.join(home, 'provider.js');
fs.writeFileSync(
  provider,
  `
let input = '';
process.stdin.setEncoding('utf8');
process.stdin.on('data', (chunk) => (input += chunk));
process.stdin.on('end', () => {
  let request = {};
  try { request = JSON.parse(input); } catch {}
  const messages = request.messages || [];
  const last = [...messages].reverse().find((message) => message.role === 'user');
  const text = String((last && last.content) || '');
  if (text.includes('slow')) {
    process.stdout.write(JSON.stringify({ type: 'text_delta', text: 'tick' }) + '\\n');
    setInterval(() => {}, 1000);
  } else {
    process.stdout.write(JSON.stringify({ type: 'text_delta', text: 'client:' + text }) + '\\n');
    process.stdout.write(JSON.stringify({ type: 'done' }) + '\\n');
  }
});
`,
);
fs.writeFileSync(
  path.join(home, 'config.json'),
  JSON.stringify({
    model: 'client-test',
    provider_process: { command: 'node', args: [provider] },
  }),
);

function fail(message) {
  throw new Error(message);
}

async function main() {
  const client = new MoteClient({
    exe: motebin,
    cwd: repo,
    env: { MOTE_HOME: home },
  });
  try {
    const hello = await client.hello();
    if (hello.protocol !== 1 || !hello.capabilities.includes('cancel')) {
      fail(`bad hello: ${JSON.stringify(hello)}`);
    }

    const events = [];
    const done = await client.send('client-session', 'hello', {
      onEvent: (event) => events.push(event),
    });
    if (done.text !== 'client:hello') fail(`bad send: ${JSON.stringify(done)}`);
    if (!events.some((event) => event.event === 'text_delta' && event.text === 'client:hello')) {
      fail(`missing text_delta: ${JSON.stringify(events)}`);
    }

    const sessions = await client.listSessions();
    if (!sessions.sessions.includes('client-session') || !Array.isArray(sessions.details)) {
      fail(`bad sessions: ${JSON.stringify(sessions)}`);
    }
    const renamed = await client.rename('client-session', { title: 'SDK title' });
    if (renamed.type !== 'renamed' || renamed.title !== 'SDK title') {
      fail(`bad rename: ${JSON.stringify(renamed)}`);
    }
    const exported = await client.exportSession('client-session');
    if (exported.title !== 'SDK title' || exported.message_count < 2) {
      fail(`bad export: ${JSON.stringify(exported)}`);
    }
    const deleted = await client.deleteSession('client-session');
    if (deleted.type !== 'deleted') fail(`bad delete: ${JSON.stringify(deleted)}`);

    const controller = new AbortController();
    const slow = client
      .send('slow-session', 'slow run', {
        signal: controller.signal,
        onEvent: (event) => {
          if (event.event === 'text_delta' && event.text === 'tick') controller.abort();
        },
      })
      .then(
        () => fail('slow send should be cancelled'),
        (error) => error,
      );
    const timer = new Promise((_, reject) =>
      setTimeout(() => reject(new Error('cancel timeout')), 5000),
    );
    const error = await Promise.race([slow, timer]);
    if (!error.cancelled || error.message !== 'cancelled') {
      fail(`unexpected cancel error: ${error.message}`);
    }

    console.log('SERVE_CLIENT_OK');
  } finally {
    await client.close();
    await new Promise((resolve) => setTimeout(resolve, 100));
    try {
      fs.rmSync(home, { recursive: true, force: true });
    } catch {}
  }
}

main().catch((error) => {
  console.error(error);
  process.exit(1);
});
