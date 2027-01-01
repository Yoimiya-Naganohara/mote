// Minimal external provider example.
// Reads one JSON request on stdin: {model, messages, tools, stream}
// Writes NDJSON events on stdout: text_delta / tool_call / error / done.
let input = '';
function textOf(content) {
  if (typeof content === 'string') return content;
  if (Array.isArray(content)) {
    return content
      .filter((block) => block && block.type === 'text')
      .map((block) => block.text || '')
      .join('\n');
  }
  return content === null || content === undefined ? '' : String(content);
}
process.stdin.setEncoding('utf8');
process.stdin.on('data', (chunk) => (input += chunk));
process.stdin.on('end', () => {
  let request = {};
  try {
    request = JSON.parse(input || '{}');
  } catch {}
  const lastUser = [...(request.messages || [])].reverse().find((message) => message.role === 'user');
  const text = `provider-echo(${request.model || '?'}): ${textOf(lastUser?.content)}`;
  process.stdout.write(`${JSON.stringify({ type: 'text_delta', text })}\n`);
  process.stdout.write(`${JSON.stringify({ type: 'done' })}\n`);
});
