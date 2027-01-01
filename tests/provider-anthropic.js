// Integration test for examples/provider-anthropic.js.
const { spawn, spawnSync } = require('node:child_process');
const fs = require('node:fs');
const http = require('node:http');
const os = require('node:os');
const path = require('node:path');

const repo = path.resolve(__dirname, '..');
const adapter = path.join(repo, 'examples', 'provider-anthropic.js');
const motebin =
  process.env.MOTE_BIN ||
  path.join(repo, 'target', 'release', process.platform === 'win32' ? 'mote.exe' : 'mote');
const home = fs.mkdtempSync(path.join(os.tmpdir(), 'mote-anthropic-test-'));

let requests = [];

function assert(condition, message) {
  if (!condition) throw new Error(message);
}

function assertJson(actual, expected, message) {
  const a = JSON.stringify(actual);
  const e = JSON.stringify(expected);
  if (a !== e) throw new Error(`${message}: ${a} != ${e}`);
}

function writeSse(res, events) {
  res.writeHead(200, { 'content-type': 'text/event-stream; charset=utf-8' });
  for (const event of events) {
    res.write(`event: ${event.type}\ndata: ${JSON.stringify(event)}\n\n`);
  }
  res.end();
}

function textEvents(text) {
  return [
    { type: 'message_start', message: { id: 'msg_test', role: 'assistant' } },
    { type: 'content_block_start', index: 0, content_block: { type: 'text', text: '' } },
    { type: 'content_block_delta', index: 0, delta: { type: 'text_delta', text } },
    { type: 'content_block_stop', index: 0 },
    { type: 'message_delta', delta: { stop_reason: 'end_turn' } },
    { type: 'message_stop' },
  ];
}

function toolEvents(id, name, input) {
  const json = JSON.stringify(input);
  const split = Math.max(1, Math.floor(json.length / 2));
  return [
    { type: 'message_start', message: { id: 'msg_tool', role: 'assistant' } },
    {
      type: 'content_block_start',
      index: 0,
      content_block: { type: 'tool_use', id, name, input: {} },
    },
    {
      type: 'content_block_delta',
      index: 0,
      delta: { type: 'input_json_delta', partial_json: json.slice(0, split) },
    },
    {
      type: 'content_block_delta',
      index: 0,
      delta: { type: 'input_json_delta', partial_json: json.slice(split) },
    },
    { type: 'content_block_stop', index: 0 },
    { type: 'message_delta', delta: { stop_reason: 'tool_use' } },
    { type: 'message_stop' },
  ];
}

function toolResultText(body) {
  const texts = [];
  for (const message of body.messages || []) {
    for (const block of message.content || []) {
      if (block && block.type === 'tool_result') texts.push(String(block.content || ''));
    }
  }
  return texts[texts.length - 1] || '';
}

function allText(body) {
  const texts = [];
  for (const message of body.messages || []) {
    for (const block of message.content || []) {
      if (block && block.type === 'text') texts.push(String(block.text || ''));
    }
  }
  return texts.join(' ');
}

const server = http.createServer(async (req, res) => {
  try {
    if (req.method !== 'POST' || req.url !== '/v1/messages') {
      res.writeHead(404);
      res.end('not found');
      return;
    }
    let raw = '';
    for await (const chunk of req) raw += chunk;
    const body = JSON.parse(raw);
    requests.push({
      body,
      apiKey: req.headers['x-api-key'],
      version: req.headers['anthropic-version'],
    });
    const result = toolResultText(body);
    if (result) {
      writeSse(res, textEvents(`final:${result}`));
    } else if (allText(body).includes('want-tool')) {
      writeSse(res, toolEvents('toolu_e2e', 'echo', { text: 'from-anthropic' }));
    } else {
      writeSse(res, textEvents('adapter-ok'));
    }
  } catch (error) {
    res.writeHead(500, { 'content-type': 'text/plain; charset=utf-8' });
    res.end(error.stack || String(error));
  }
});

function runProcess(command, args, options = {}) {
  return new Promise((resolve, reject) => {
    const child = spawn(command, args, {
      cwd: options.cwd || repo,
      env: options.env || process.env,
      stdio: ['pipe', 'pipe', 'pipe'],
    });
    let stdout = '';
    let stderr = '';
    let timedOut = false;
    child.stdout.setEncoding('utf8');
    child.stderr.setEncoding('utf8');
    child.stdout.on('data', (chunk) => (stdout += chunk));
    child.stderr.on('data', (chunk) => (stderr += chunk));
    const timer = setTimeout(() => {
      timedOut = true;
      if (process.platform === 'win32' && child.pid) {
        spawnSync('taskkill', ['/T', '/F', '/PID', String(child.pid)], { stdio: 'ignore' });
      } else {
        child.kill('SIGKILL');
      }
    }, options.timeoutMs || 30000);
    child.on('error', (error) => {
      clearTimeout(timer);
      reject(error);
    });
    child.on('close', (code) => {
      clearTimeout(timer);
      if (timedOut) {
        reject(new Error(`process timed out: ${command} ${args.join(' ')}\n${stderr}`));
        return;
      }
      resolve({ code, stdout, stderr });
    });
    if (options.input !== undefined) child.stdin.end(options.input);
    else child.stdin.end();
  });
}

function parseEvents(stdout) {
  return stdout
    .trim()
    .split(/\r?\n/)
    .filter(Boolean)
    .map((line) => JSON.parse(line));
}

async function main() {
  await new Promise((resolve, reject) => {
    server.once('error', reject);
    server.listen(0, '127.0.0.1', resolve);
  });
  const base = `http://127.0.0.1:${server.address().port}`;
  const adapterEnv = {
    ...process.env,
    ANTHROPIC_API_KEY: 'test-key',
    ANTHROPIC_BASE_URL: base,
    ANTHROPIC_VERSION: '2023-06-01',
    ANTHROPIC_MAX_TOKENS: '256',
  };
  try {
    // 1. Direct text streaming + request/tool translation.
    requests = [];
    const textRun = await runProcess(process.execPath, [adapter], {
      env: adapterEnv,
      input: JSON.stringify({
        model: 'claude-test',
        messages: [
          { role: 'system', content: 'be helpful' },
          { role: 'user', content: 'hello' },
        ],
        tools: [
          {
            type: 'function',
            function: {
              name: 'echo',
              description: 'Echo text',
              parameters: { type: 'object', properties: { text: { type: 'string' } } },
            },
          },
        ],
        stream: true,
      }),
    });
    assert(textRun.code === 0, `text adapter failed: ${textRun.stderr}`);
    const textEventsOut = parseEvents(textRun.stdout);
    assertJson(
      textEventsOut,
      [
        { type: 'text_delta', text: 'adapter-ok' },
        { type: 'done' },
      ],
      'text adapter output',
    );
    assert(requests.length === 1, `expected 1 request, got ${requests.length}`);
    const first = requests[0];
    assert(first.apiKey === 'test-key', `bad api key header: ${first.apiKey}`);
    assert(first.version === '2023-06-01', `bad version header: ${first.version}`);
    assert(first.body.model === 'claude-test', `bad model: ${first.body.model}`);
    assert(first.body.max_tokens === 256, `bad max_tokens: ${first.body.max_tokens}`);
    assert(first.body.stream === true, 'stream must be true');
    assert(first.body.system === 'be helpful', `bad system: ${first.body.system}`);
    assertJson(
      first.body.messages,
      [{ role: 'user', content: [{ type: 'text', text: 'hello' }] }],
      'converted user message',
    );
    assertJson(
      first.body.tools,
      [
        {
          name: 'echo',
          description: 'Echo text',
          input_schema: { type: 'object', properties: { text: { type: 'string' } } },
        },
      ],
      'converted tools',
    );

    // 1b. OpenAI-style image_url blocks translate to Anthropic base64 images.
    requests = [];
    const imageRun = await runProcess(process.execPath, [adapter], {
      env: adapterEnv,
      input: JSON.stringify({
        model: 'claude-test',
        messages: [
          {
            role: 'user',
            content: [
              { type: 'text', text: 'describe' },
              { type: 'image_url', image_url: { url: 'data:image/png;base64,aGVsbG8=' } },
            ],
          },
        ],
        tools: [],
        stream: true,
      }),
    });
    assert(imageRun.code === 0, `image adapter failed: ${imageRun.stderr}`);
    assert(requests.length === 1, `expected 1 image request, got ${requests.length}`);
    assertJson(
      requests[0].body.messages,
      [
        {
          role: 'user',
          content: [
            { type: 'text', text: 'describe' },
            {
              type: 'image',
              source: { type: 'base64', media_type: 'image/png', data: 'aGVsbG8=' },
            },
          ],
        },
      ],
      'converted image message',
    );

    // 2. Assistant tool_calls and tool results translate to Anthropic blocks.
    requests = [];
    const translateRun = await runProcess(process.execPath, [adapter], {
      env: adapterEnv,
      input: JSON.stringify({
        model: 'claude-test',
        messages: [
          { role: 'user', content: 'tool result check' },
          {
            role: 'assistant',
            content: null,
            tool_calls: [
              {
                id: 'call_1',
                type: 'function',
                function: { name: 'echo', arguments: '{"text":"hi"}' },
              },
            ],
          },
          { role: 'tool', tool_call_id: 'call_1', content: 'echo:hi' },
        ],
        tools: [],
        stream: true,
      }),
    });
    assert(translateRun.code === 0, `translation adapter failed: ${translateRun.stderr}`);
    const translateEvents = parseEvents(translateRun.stdout);
    assertJson(
      translateEvents,
      [
        { type: 'text_delta', text: 'final:echo:hi' },
        { type: 'done' },
      ],
      'translation adapter output',
    );
    assert(requests.length === 1, `expected 1 translation request, got ${requests.length}`);
    assertJson(
      requests[0].body.messages,
      [
        { role: 'user', content: [{ type: 'text', text: 'tool result check' }] },
        {
          role: 'assistant',
          content: [{ type: 'tool_use', id: 'call_1', name: 'echo', input: { text: 'hi' } }],
        },
        {
          role: 'user',
          content: [{ type: 'tool_result', tool_use_id: 'call_1', content: 'echo:hi' }],
        },
      ],
      'converted tool transcript',
    );

    // 2b. Tool results with image blocks become Anthropic tool_result content arrays.
    requests = [];
    const toolImageRun = await runProcess(process.execPath, [adapter], {
      env: adapterEnv,
      input: JSON.stringify({
        model: 'claude-test',
        messages: [
          { role: 'user', content: 'tool image check' },
          {
            role: 'assistant',
            content: null,
            tool_calls: [
              {
                id: 'call_img',
                type: 'function',
                function: { name: 'read_image', arguments: '{}' },
              },
            ],
          },
          {
            role: 'tool',
            tool_call_id: 'call_img',
            content: [
              { type: 'text', text: 'read ok' },
              { type: 'image_url', image_url: { url: 'data:image/png;base64,aGVsbG8=' } },
            ],
          },
        ],
        tools: [],
        stream: true,
      }),
    });
    assert(toolImageRun.code === 0, `tool image adapter failed: ${toolImageRun.stderr}`);
    assert(requests.length === 1, `expected 1 tool image request, got ${requests.length}`);
    assertJson(
      requests[0].body.messages,
      [
        { role: 'user', content: [{ type: 'text', text: 'tool image check' }] },
        {
          role: 'assistant',
          content: [{ type: 'tool_use', id: 'call_img', name: 'read_image', input: {} }],
        },
        {
          role: 'user',
          content: [
            {
              type: 'tool_result',
              tool_use_id: 'call_img',
              content: [
                { type: 'text', text: 'read ok' },
                {
                  type: 'image',
                  source: { type: 'base64', media_type: 'image/png', data: 'aGVsbG8=' },
                },
              ],
            },
          ],
        },
      ],
      'converted tool image transcript',
    );

    // 3. End-to-end: mote runs a tool requested by the fake Anthropic server.
    const extensions = path.join(home, 'extensions');
    fs.mkdirSync(extensions, { recursive: true });
    fs.writeFileSync(
      path.join(extensions, 'echo.tool.json'),
      JSON.stringify({
        name: 'echo',
        description: 'Echo the text argument.',
        parameters: {
          type: 'object',
          properties: { text: { type: 'string' } },
          required: ['text'],
        },
        command: 'node',
        args: [
          '-e',
          "let s='';process.stdin.on('data',c=>s+=c).on('end',()=>{let a={};try{a=JSON.parse(s)}catch{}process.stdout.write('echo:'+(a.text||''))})",
        ],
      }),
    );
    fs.writeFileSync(
      path.join(home, 'config.json'),
      JSON.stringify({
        model: 'claude-test',
        extensions: [extensions],
        provider_process: {
          command: 'node',
          args: [adapter],
          env: {
            ANTHROPIC_API_KEY: 'test-key',
            ANTHROPIC_BASE_URL: base,
            ANTHROPIC_VERSION: '2023-06-01',
            ANTHROPIC_MAX_TOKENS: '256',
          },
        },
      }),
    );
    requests = [];
    const run = await runProcess(motebin, ['run', '--session', 'anth', 'want-tool'], {
      cwd: repo,
      env: { ...process.env, MOTE_HOME: home },
      timeoutMs: 30000,
    });
    assert(run.code === 0, `mote run failed (${run.code}): ${run.stderr}\n${run.stdout}`);
    assert(
      run.stdout.includes('final:echo:from-anthropic'),
      `unexpected mote output: ${run.stdout}`,
    );
    assert(requests.length === 2, `expected 2 e2e requests, got ${requests.length}`);
    assert(requests[0].body.tools[0].name === 'echo', 'advertised tool missing');
    assert(
      requests[0].body.tools[0].input_schema.type === 'object',
      'tool schema not translated',
    );
    assertJson(
      requests[1].body.messages,
      [
        { role: 'user', content: [{ type: 'text', text: 'want-tool' }] },
        {
          role: 'assistant',
          content: [
            { type: 'tool_use', id: 'toolu_e2e', name: 'echo', input: { text: 'from-anthropic' } },
          ],
        },
        {
          role: 'user',
          content: [
            { type: 'tool_result', tool_use_id: 'toolu_e2e', content: 'echo:from-anthropic' },
          ],
        },
      ],
      'e2e second Anthropic request',
    );

    console.log('PROVIDER_ANTHROPIC_TEST_OK');
  } finally {
    await new Promise((resolve) => server.close(resolve));
  }
}

main()
  .catch((error) => {
    console.error(error && error.stack ? error.stack : String(error));
    process.exitCode = 1;
  })
  .finally(() => {
    try {
      fs.rmSync(home, { recursive: true, force: true });
    } catch {}
  });
