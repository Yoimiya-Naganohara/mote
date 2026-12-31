// Integration test for scripts/install.js using a local mock release server.
const { spawn, spawnSync } = require('node:child_process');
const crypto = require('node:crypto');
const fs = require('node:fs');
const http = require('node:http');
const os = require('node:os');
const path = require('node:path');

const repo = path.resolve(__dirname, '..');
const installer = path.join(repo, 'scripts', 'install.js');
const home = fs.mkdtempSync(path.join(os.tmpdir(), 'mote-install-script-'));

function platformTarget() {
  if (process.platform === 'win32' && process.arch === 'x64') {
    return { target: 'x86_64-pc-windows-msvc', extension: 'zip', binary: 'mote.exe' };
  }
  if (process.platform === 'linux' && process.arch === 'x64') {
    return { target: 'x86_64-unknown-linux-gnu', extension: 'tar.gz', binary: 'mote' };
  }
  if (process.platform === 'darwin' && process.arch === 'arm64') {
    return { target: 'aarch64-apple-darwin', extension: 'tar.gz', binary: 'mote' };
  }
  if (process.platform === 'darwin' && process.arch === 'x64') {
    return { target: 'x86_64-apple-darwin', extension: 'tar.gz', binary: 'mote' };
  }
  throw new Error(`unsupported test platform ${process.platform}/${process.arch}`);
}

function assert(condition, message) {
  if (!condition) throw new Error(message);
}

function assertJson(actual, expected, message) {
  const a = JSON.stringify(actual);
  const e = JSON.stringify(expected);
  if (a !== e) throw new Error(`${message}: ${a} != ${e}`);
}

function buildArchive(target, assetName, binaryName) {
  const stage = path.join(home, 'stage');
  const folderName = `mote-v9.9.9-${target.target}`;
  const folder = path.join(stage, folderName);
  fs.mkdirSync(folder, { recursive: true });
  fs.writeFileSync(path.join(folder, binaryName), 'fake-binary-v9');
  const archive = path.join(home, assetName);
  let result;
  if (target.extension === 'zip') {
    const quote = (value) => `'${String(value).replace(/'/g, "''")}'`;
    result = spawnSync(
      'powershell.exe',
      [
        '-NoProfile',
        '-NonInteractive',
        '-Command',
        `Compress-Archive -Path ${quote(path.join(folder, '*'))} -DestinationPath ${quote(archive)} -Force`,
      ],
      { encoding: 'utf8' },
    );
  } else {
    result = spawnSync('tar', ['-czf', archive, '-C', stage, folderName], {
      encoding: 'utf8',
    });
  }
  if (result.status !== 0) {
    throw new Error(`failed to build archive: ${result.stderr || result.stdout}`);
  }
  return archive;
}

function runInstaller(args, env) {
  return new Promise((resolve, reject) => {
    const child = spawn(process.execPath, [installer, ...args], {
      cwd: repo,
      env,
      stdio: ['ignore', 'pipe', 'pipe'],
    });
    let stdout = '';
    let stderr = '';
    child.stdout.setEncoding('utf8');
    child.stderr.setEncoding('utf8');
    child.stdout.on('data', (chunk) => (stdout += chunk));
    child.stderr.on('data', (chunk) => (stderr += chunk));
    child.on('error', reject);
    child.on('close', (code) => resolve({ code, stdout, stderr }));
  });
}

async function main() {
  const target = platformTarget();
  const assetName = `mote-v9.9.9-${target.target}.${target.extension}`;
  const archive = buildArchive(target, assetName, target.binary);
  const archiveBytes = fs.readFileSync(archive);
  const goodHash = crypto.createHash('sha256').update(archiveBytes).digest('hex');
  const goodChecksum = `${goodHash}  ${assetName}\n`;
  const sbomName = 'mote-v9.9.9-sbom.cdx.json';
  const sbomContent = `${JSON.stringify({
    bomFormat: 'CycloneDX',
    specVersion: '1.5',
    version: 1,
  })}\n`;
  let corruptChecksum = false;
  let base = '';
  const server = http.createServer((req, res) => {
    const url = req.url || '/';
    if (url === '/repos/test/repo/releases/latest') {
      const body = JSON.stringify({
        tag_name: 'v9.9.9',
        assets: [
          {
            name: assetName,
            browser_download_url: `${base}/test/repo/releases/download/v9.9.9/${assetName}`,
          },
          {
            name: sbomName,
            browser_download_url: `${base}/test/repo/releases/download/v9.9.9/${sbomName}`,
          },
        ],
      });
      res.writeHead(200, { 'content-type': 'application/json' });
      res.end(body);
      return;
    }
    if (url === `/test/repo/releases/download/v9.9.9/${assetName}`) {
      res.writeHead(200, { 'content-type': 'application/octet-stream' });
      res.end(archiveBytes);
      return;
    }
    if (url === `/test/repo/releases/download/v9.9.9/${sbomName}`) {
      res.writeHead(200, { 'content-type': 'application/json' });
      res.end(sbomContent);
      return;
    }
    if (url === `/test/repo/releases/download/v9.9.9/${assetName}.sha256`) {
      res.writeHead(200, { 'content-type': 'text/plain' });
      res.end(corruptChecksum ? `${'0'.repeat(64)}  ${assetName}\n` : goodChecksum);
      return;
    }
    res.writeHead(404);
    res.end('not found');
  });
  await new Promise((resolve, reject) => {
    server.once('error', reject);
    server.listen(0, '127.0.0.1', resolve);
  });
  base = `http://127.0.0.1:${server.address().port}`;
  const fakeGh = path.join(home, 'fake-gh.js');
  fs.writeFileSync(
    fakeGh,
    [
      "const fs = require('node:fs');",
      'if (process.env.FAKE_GH_LOG) {',
      "  fs.appendFileSync(process.env.FAKE_GH_LOG, JSON.stringify(process.argv.slice(2)) + '\\n');",
      '}',
      "const failMatch = process.env.FAKE_GH_FAIL_MATCH || '';",
      "if (process.env.FAKE_GH_FAIL === '1' || (failMatch && process.argv.slice(2).some((value) => value.includes(failMatch)))) {",
      "  console.error('fake gh verification failed');",
      '  process.exit(1);',
      '}',
      '',
    ].join('\n'),
  );
  const baseEnv = {
    ...process.env,
    MOTE_HOME: home,
    MOTE_VERIFY_ATTESTATION: '',
    MOTE_GH_BIN: '',
  };
  try {
    const installDir = path.join(home, 'bin1');
    const latest = await runInstaller(
      ['--repo', 'test/repo', '--api-base', base, '--dir', installDir],
      baseEnv,
    );
    assert(latest.code === 0, `latest install failed: ${latest.stderr}`);
    const info = JSON.parse(latest.stdout.trim());
    const destination = path.join(installDir, target.binary);
    assert(info.ok === true && info.version === 'v9.9.9', `bad install result: ${latest.stdout}`);
    assert(info.path === destination, `bad install path: ${info.path}`);
    assert(
      fs.readFileSync(destination, 'utf8') === 'fake-binary-v9',
      'installed binary content mismatch',
    );
    if (process.platform !== 'win32') {
      assert((fs.statSync(destination).mode & 0o111) !== 0, 'installed binary is not executable');
    }

    const duplicate = await runInstaller(
      ['--repo', 'test/repo', '--api-base', base, '--dir', installDir],
      baseEnv,
    );
    assert(duplicate.code !== 0, 'duplicate install without --force should fail');
    assert(duplicate.stderr.includes('already exists'), `bad duplicate error: ${duplicate.stderr}`);

    const explicit = await runInstaller(
      [
        '--version',
        '9.9.9',
        '--repo',
        'test/repo',
        '--download-base',
        base,
        '--dir',
        installDir,
        '--force',
      ],
      baseEnv,
    );
    assert(explicit.code === 0, `explicit --force install failed: ${explicit.stderr}`);

    const ghLog = path.join(home, 'gh.log');
    const attestedDir = path.join(home, 'bin3');
    const attested = await runInstaller(
      [
        '--version',
        'v9.9.9',
        '--repo',
        'test/repo',
        '--download-base',
        base,
        '--dir',
        attestedDir,
        '--verify-attestation',
      ],
      { ...baseEnv, MOTE_GH_BIN: fakeGh, FAKE_GH_LOG: ghLog },
    );
    assert(attested.code === 0, `attestation install failed: ${attested.stderr}`);
    const ghCalls = fs
      .readFileSync(ghLog, 'utf8')
      .trim()
      .split(/\r?\n/)
      .map((line) => JSON.parse(line));
    assert(ghCalls.length === 1, `expected one gh call, got ${ghCalls.length}`);
    const ghArgs = ghCalls[0];
    assert(
      ghArgs[0] === 'attestation' && ghArgs[1] === 'verify' && ghArgs[2].endsWith(assetName),
      `unexpected gh verify args: ${JSON.stringify(ghArgs)}`,
    );
    assertJson(
      ghArgs.slice(3),
      [
        '--repo',
        'test/repo',
        '--signer-workflow',
        'test/repo/.github/workflows/release.yml',
      ],
      'gh attestation flags',
    );
    assert(
      fs.existsSync(path.join(attestedDir, target.binary)),
      'attested install missing binary',
    );

    const sbomDir = path.join(home, 'sbom1');
    const sbomLog = path.join(home, 'gh-sbom.log');
    const sbomBinDir = path.join(home, 'bin5');
    const withSbom = await runInstaller(
      [
        '--version',
        'v9.9.9',
        '--repo',
        'test/repo',
        '--download-base',
        base,
        '--dir',
        sbomBinDir,
        '--sbom-dir',
        sbomDir,
        '--verify-attestation',
      ],
      { ...baseEnv, MOTE_GH_BIN: fakeGh, FAKE_GH_LOG: sbomLog },
    );
    assert(withSbom.code === 0, `SBOM install failed: ${withSbom.stderr}`);
    const sbomInfo = JSON.parse(withSbom.stdout.trim());
    const sbomDest = path.join(sbomDir, sbomName);
    assert(sbomInfo.sbom === sbomDest, `bad SBOM path: ${sbomInfo.sbom}`);
    assert(fs.readFileSync(sbomDest, 'utf8') === sbomContent, 'SBOM content mismatch');
    const sbomCalls = fs
      .readFileSync(sbomLog, 'utf8')
      .trim()
      .split(/\r?\n/)
      .map((line) => JSON.parse(line));
    assert(sbomCalls.length === 2, `expected two gh calls, got ${sbomCalls.length}`);
    assert(
      sbomCalls[0][2].endsWith(assetName) && sbomCalls[1][2].endsWith(sbomName),
      `unexpected SBOM gh verify order: ${JSON.stringify(sbomCalls)}`,
    );
    assertJson(
      sbomCalls[1].slice(3),
      [
        '--repo',
        'test/repo',
        '--signer-workflow',
        'test/repo/.github/workflows/release.yml',
      ],
      'SBOM gh attestation flags',
    );

    const failedSbomDir = path.join(home, 'sbom2');
    const failedSbomBinDir = path.join(home, 'bin6');
    const failedSbom = await runInstaller(
      [
        '--version',
        'v9.9.9',
        '--repo',
        'test/repo',
        '--download-base',
        base,
        '--dir',
        failedSbomBinDir,
        '--sbom-dir',
        failedSbomDir,
        '--verify-attestation',
      ],
      {
        ...baseEnv,
        MOTE_GH_BIN: fakeGh,
        FAKE_GH_FAIL_MATCH: '.cdx.json',
      },
    );
    assert(failedSbom.code !== 0, 'failed SBOM attestation should abort install');
    assert(
      failedSbom.stderr.includes('attestation verification failed'),
      `bad SBOM attestation error: ${failedSbom.stderr}`,
    );
    assert(
      !fs.existsSync(path.join(failedSbomBinDir, target.binary)),
      'failed SBOM attestation left a binary',
    );
    assert(
      !fs.existsSync(path.join(failedSbomDir, sbomName)),
      'failed SBOM attestation left an SBOM',
    );

    const failedAttestDir = path.join(home, 'bin4');
    const failedAttest = await runInstaller(
      [
        '--version',
        'v9.9.9',
        '--repo',
        'test/repo',
        '--download-base',
        base,
        '--dir',
        failedAttestDir,
      ],
      {
        ...baseEnv,
        MOTE_VERIFY_ATTESTATION: '1',
        MOTE_GH_BIN: fakeGh,
        FAKE_GH_FAIL: '1',
      },
    );
    assert(failedAttest.code !== 0, 'failed attestation should abort install');
    assert(
      failedAttest.stderr.includes('attestation verification failed'),
      `bad attestation error: ${failedAttest.stderr}`,
    );
    assert(
      !fs.existsSync(path.join(failedAttestDir, target.binary)),
      'failed attestation left a binary',
    );

    corruptChecksum = true;
    const badDir = path.join(home, 'bin2');
    const tampered = await runInstaller(
      ['--version', 'v9.9.9', '--repo', 'test/repo', '--download-base', base, '--dir', badDir],
      baseEnv,
    );
    assert(tampered.code !== 0, 'tampered checksum should fail');
    assert(tampered.stderr.includes('checksum mismatch'), `bad checksum error: ${tampered.stderr}`);
    assert(!fs.existsSync(path.join(badDir, target.binary)), 'tampered install left a binary');

    console.log('INSTALL_SCRIPT_TEST_OK');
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
