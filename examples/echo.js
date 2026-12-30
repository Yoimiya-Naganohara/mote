// Example tool: read one JSON object on stdin and print a result on stdout.
let input = '';
process.stdin.setEncoding('utf8');
process.stdin.on('data', (chunk) => (input += chunk));
process.stdin.on('end', () => {
  let args = {};
  try {
    args = JSON.parse(input || '{}');
  } catch (error) {
    process.stdout.write(`invalid arguments JSON: ${error.message}\n`);
    process.exit(2);
  }
  process.stdout.write(String(args.text ?? JSON.stringify(args)));
});
