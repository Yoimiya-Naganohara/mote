// Deterministic provider for the Rune GUI end-to-end smoke test.
let input = '';
process.stdin.setEncoding('utf8');
process.stdin.on('data', (chunk) => (input += chunk));
process.stdin.on('end', () => {
  let request = {};
  try {
    request = JSON.parse(input || '{}');
  } catch {}
  const lastUser = [...(request.messages || [])].reverse().find((message) => message.role === 'user');
  const text = String(lastUser?.content ?? '');
  const write = (value) => process.stdout.write(`${JSON.stringify(value)}\n`);
  if (text.includes('slow')) {
    let count = 0;
    const timer = setInterval(() => {
      if (count >= 80) {
        clearInterval(timer);
        write({ type: 'done' });
        return;
      }
      write({ type: 'text_delta', text: `chunk${count} ` });
      count += 1;
    }, 150);
  } else {
    write({ type: 'text_delta', text: 'echo: ' });
    setTimeout(() => {
      write({ type: 'text_delta', text });
      write({ type: 'done' });
    }, 100);
  }
});
