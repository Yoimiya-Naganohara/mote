// External provider adapter: translates mote's OpenAI-style request into the
// Anthropic Messages streaming API and emits mote NDJSON events on stdout.
// Env: ANTHROPIC_API_KEY (or MOTE_ANTHROPIC_API_KEY), ANTHROPIC_BASE_URL,
//      ANTHROPIC_VERSION, ANTHROPIC_MAX_TOKENS.
const apiKey = process.env.ANTHROPIC_API_KEY || process.env.MOTE_ANTHROPIC_API_KEY || '';
const baseUrl = (process.env.ANTHROPIC_BASE_URL || 'https://api.anthropic.com').replace(/\/+$/, '');
const anthropicVersion = process.env.ANTHROPIC_VERSION || '2023-06-01';
const maxTokens = Number(process.env.ANTHROPIC_MAX_TOKENS || 4096);

function emit(event) {
  process.stdout.write(`${JSON.stringify(event)}\n`);
}

function textOf(content) {
  if (typeof content === 'string') return content;
  if (content === null || content === undefined) return '';
  return typeof content === 'object' ? JSON.stringify(content) : String(content);
}

function dataUrlImage(url) {
  if (typeof url !== 'string') return null;
  const match = /^data:([^;,]+);base64,(.*)$/s.exec(url);
  if (!match) return null;
  return { type: 'image', source: { type: 'base64', media_type: match[1], data: match[2] } };
}

function contentBlocks(content) {
  if (typeof content === 'string') {
    return content.length ? [{ type: 'text', text: content }] : [];
  }
  if (Array.isArray(content)) {
    const blocks = [];
    for (const block of content) {
      if (!block || typeof block !== 'object') continue;
      if (block.type === 'text') {
        if (typeof block.text === 'string' && block.text.length) {
          blocks.push({ type: 'text', text: block.text });
        }
        continue;
      }
      if (block.type === 'image_url') {
        const url = block.image_url && block.image_url.url;
        const image = dataUrlImage(url);
        if (image) blocks.push(image);
        else if (url) blocks.push({ type: 'text', text: `[image ${url}]` });
        continue;
      }
      if (block.type === 'input_audio') {
        blocks.push({ type: 'text', text: '[audio omitted]' });
        continue;
      }
      if (block.type === 'file') {
        const file = block.file || {};
        const image = dataUrlImage(file.file_data);
        if (image && String(image.source.media_type).startsWith('image/')) blocks.push(image);
        else blocks.push({ type: 'text', text: `[file${file.filename ? `: ${file.filename}` : ''}]` });
        continue;
      }
      blocks.push(block);
    }
    return blocks;
  }
  if (content === null || content === undefined) return [];
  return [{ type: 'text', text: String(content) }];
}

function parseArguments(raw) {
  if (raw && typeof raw === 'object' && !Array.isArray(raw)) return raw;
  if (typeof raw !== 'string' || !raw.trim()) return {};
  try {
    const parsed = JSON.parse(raw);
    if (parsed && typeof parsed === 'object' && !Array.isArray(parsed)) return parsed;
    return { value: parsed };
  } catch {
    return { raw };
  }
}

function pushMessage(messages, role, blocks) {
  if (blocks.length === 0) return;
  const last = messages[messages.length - 1];
  if (last && last.role === role) {
    last.content.push(...blocks);
  } else {
    messages.push({ role, content: blocks });
  }
}

function convertMessages(inputMessages) {
  const systemParts = [];
  const messages = [];
  for (const message of inputMessages || []) {
    if (!message || typeof message !== 'object') continue;
    const role = message.role || 'user';
    if (role === 'system') {
      const text = textOf(message.content).trim();
      if (text) systemParts.push(text);
      continue;
    }
    if (role === 'assistant') {
      const blocks = contentBlocks(message.content);
      for (const call of message.tool_calls || []) {
        const fn = call.function || call;
        blocks.push({
          type: 'tool_use',
          id: call.id || `toolu_${blocks.length}`,
          name: fn.name || '',
          input: parseArguments(fn.arguments),
        });
      }
      pushMessage(messages, 'assistant', blocks);
      continue;
    }
    if (role === 'tool') {
      const blocks = contentBlocks(message.content);
      const content =
        blocks.length === 0
          ? ''
          : blocks.length === 1 && blocks[0].type === 'text'
            ? blocks[0].text
            : blocks;
      pushMessage(messages, 'user', [
        {
          type: 'tool_result',
          tool_use_id: message.tool_call_id || '',
          content,
        },
      ]);
      continue;
    }
    pushMessage(messages, 'user', contentBlocks(message.content));
  }
  return { system: systemParts.join('\n\n'), messages };
}

function convertTools(tools) {
  return (tools || []).map((tool) => {
    if (tool && tool.type === 'function' && tool.function) {
      return {
        name: tool.function.name || '',
        description: tool.function.description || '',
        input_schema: tool.function.parameters || { type: 'object', properties: {} },
      };
    }
    return {
      name: tool.name || '',
      description: tool.description || '',
      input_schema: tool.input_schema || { type: 'object', properties: {} },
    };
  });
}

function handleSseBlock(block, state) {
  const dataLines = [];
  for (const rawLine of block.split(/\r?\n/)) {
    const line = rawLine.trimEnd();
    if (line.startsWith('data:')) dataLines.push(line.slice(5).trimStart());
  }
  if (dataLines.length === 0) return;
  const dataText = dataLines.join('\n');
  if (dataText === '[DONE]') return;
  let data;
  try {
    data = JSON.parse(dataText);
  } catch {
    return;
  }
  const type = data.type;
  if (type === 'content_block_start') {
    const blockInfo = data.content_block || {};
    if (blockInfo.type === 'tool_use') {
      state.tools.set(data.index, {
        id: blockInfo.id || `toolu_${data.index}`,
        name: blockInfo.name || '',
        initialInput:
          blockInfo.input && Object.keys(blockInfo.input).length ? blockInfo.input : null,
        partial: '',
      });
    }
    return;
  }
  if (type === 'content_block_delta') {
    const delta = data.delta || {};
    if (delta.type === 'text_delta' && typeof delta.text === 'string') {
      emit({ type: 'text_delta', text: delta.text });
    } else if (delta.type === 'input_json_delta') {
      const entry = state.tools.get(data.index);
      if (entry && typeof delta.partial_json === 'string') entry.partial += delta.partial_json;
    }
    return;
  }
  if (type === 'content_block_stop') {
    const entry = state.tools.get(data.index);
    if (!entry) return;
    let input = entry.initialInput || {};
    if (entry.partial.trim()) {
      try {
        input = JSON.parse(entry.partial);
      } catch {
        input = { raw: entry.partial };
      }
    }
    emit({ type: 'tool_call', id: entry.id, name: entry.name, arguments: input });
    state.tools.delete(data.index);
    return;
  }
  if (type === 'message_stop') {
    if (!state.done) {
      state.done = true;
      emit({ type: 'done' });
    }
    return;
  }
  if (type === 'error') {
    const message =
      (data.error && (data.error.message || data.error.type)) || 'anthropic stream error';
    state.errored = true;
    emit({ type: 'error', message });
  }
}

async function readStreamingResponse(response) {
  const state = { tools: new Map(), done: false, errored: false };
  const contentType = response.headers.get('content-type') || '';
  if (contentType.includes('application/json')) {
    const data = await response.json();
    for (const block of data.content || []) {
      if (block.type === 'text' && typeof block.text === 'string') {
        emit({ type: 'text_delta', text: block.text });
      } else if (block.type === 'tool_use') {
        emit({
          type: 'tool_call',
          id: block.id || 'toolu_0',
          name: block.name || '',
          arguments: block.input || {},
        });
      }
    }
    emit({ type: 'done' });
    return;
  }
  const reader = response.body.getReader();
  const decoder = new TextDecoder();
  let buffer = '';
  const flush = (final) => {
    const blocks = buffer.split(/\r?\n\r?\n/);
    buffer = final ? '' : blocks.pop() || '';
    for (const block of blocks) {
      if (block.trim()) handleSseBlock(block, state);
    }
  };
  while (true) {
    const { value, done } = await reader.read();
    if (done) break;
    buffer += decoder.decode(value, { stream: true });
    flush(false);
  }
  buffer += decoder.decode();
  if (buffer.trim()) handleSseBlock(buffer, state);
  if (!state.done && !state.errored) emit({ type: 'done' });
}

async function main() {
  let input = '';
  process.stdin.setEncoding('utf8');
  for await (const chunk of process.stdin) input += chunk;
  let request;
  try {
    request = JSON.parse(input || '{}');
  } catch (error) {
    console.error(`provider-anthropic: invalid request JSON: ${error.message}`);
    process.exit(2);
  }
  if (!apiKey) {
    emit({ type: 'error', message: 'ANTHROPIC_API_KEY is not set' });
    return;
  }
  const { system, messages } = convertMessages(request.messages || []);
  const body = {
    model: request.model || 'claude-sonnet-4-20250514',
    max_tokens: Number.isFinite(maxTokens) && maxTokens > 0 ? Math.trunc(maxTokens) : 4096,
    messages,
    stream: true,
  };
  if (system) body.system = system;
  const tools = convertTools(request.tools || []);
  if (tools.length > 0) body.tools = tools;

  let response;
  try {
    response = await fetch(`${baseUrl}/v1/messages`, {
      method: 'POST',
      headers: {
        'content-type': 'application/json',
        accept: 'text/event-stream',
        'x-api-key': apiKey,
        'anthropic-version': anthropicVersion,
      },
      body: JSON.stringify(body),
    });
  } catch (error) {
    emit({ type: 'error', message: `anthropic request failed: ${error.message}` });
    return;
  }
  if (!response.ok) {
    const detail = (await response.text()).trim().slice(0, 500);
    emit({
      type: 'error',
      message: `anthropic http ${response.status}${detail ? `: ${detail}` : ''}`,
    });
    return;
  }
  await readStreamingResponse(response);
}

main().catch((error) => {
  console.error(error && error.stack ? error.stack : String(error));
  process.exit(1);
});
