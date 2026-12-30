// Example persistent tool worker.
// Reads one JSON request per line: {"arguments": {...}}
// Writes one JSON response per line: {"result": "..."} or {"error": "..."}
const readline = require('node:readline');
const rl = readline.createInterface({ input: process.stdin });
let calls = 0;
rl.on('line', (line) => {
  let message;
  try {
    message = JSON.parse(line);
  } catch (error) {
    process.stdout.write(JSON.stringify({ error: `invalid request JSON: ${error.message}` }) + '\n');
    return;
  }
  const args = message.arguments || {};
  calls += 1;
  process.stdout.write(
    JSON.stringify({ result: `${args.text ?? ''}:pid=${process.pid}:call=${calls}` }) + '\n',
  );
});
