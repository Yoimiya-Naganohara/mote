#!/usr/bin/env node
// Repeatable Android APK build and verification for examples/mote-chat-rune.
//
// Installs a pinned Kotlin compiler home from SHA-256-verified Maven jars,
// builds a pinned Rune CLI when needed, runs `rune android build --abi
// arm64-v8a`, then verifies contents, manifest metadata and signatures.
const crypto = require('node:crypto');
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');
const { spawnSync } = require('node:child_process');

const repo = path.resolve(__dirname, '../../..');
const exampleDir = path.resolve(__dirname, '..');
const exeSuffix = process.platform === 'win32' ? '.exe' : '';

const KOTLIN_HOME_VERSION = '2.5.0';
const kotlinJars = [
  {
    file: 'compiler/kotlin-compiler-embeddable-2.5.0.jar',
    url: 'https://repo1.maven.org/maven2/org/jetbrains/kotlin/kotlin-compiler-embeddable/2.5.0/kotlin-compiler-embeddable-2.5.0.jar',
    sha256: '16f389272d6bfd2a02dde9b2f5b99048de8a55ffa03877accb45ec46fba15b81',
  },
  {
    file: 'lib/kotlin-stdlib.jar',
    url: 'https://repo1.maven.org/maven2/org/jetbrains/kotlin/kotlin-stdlib/2.5.0/kotlin-stdlib-2.5.0.jar',
    sha256: '6163cdd7e635d01bf9f0329f9b4e7f67bb46454497c235e82d129fee470183a7',
  },
  {
    file: 'lib/kotlin-reflect.jar',
    url: 'https://repo1.maven.org/maven2/org/jetbrains/kotlin/kotlin-reflect/2.5.0/kotlin-reflect-2.5.0.jar',
    sha256: 'ab765c9368e133d98b6de21f90c629248733b1a844147d0631321e4a79d8ca75',
  },
  {
    file: 'lib/kotlin-script-runtime.jar',
    url: 'https://repo1.maven.org/maven2/org/jetbrains/kotlin/kotlin-script-runtime/2.5.0/kotlin-script-runtime-2.5.0.jar',
    sha256: 'a990932c6a7e24c06da8138f1641366f3ccf6b767c79a703c893e4d198789e21',
  },
  {
    file: 'lib/kotlinx-coroutines-core-jvm-1.8.0.jar',
    url: 'https://repo1.maven.org/maven2/org/jetbrains/kotlinx/kotlinx-coroutines-core-jvm/1.8.0/kotlinx-coroutines-core-jvm-1.8.0.jar',
    sha256: '9860906a1937490bf5f3b06d2f0e10ef451e65b95b269f22daf68a3d1f5065c5',
  },
  {
    file: 'lib/trove4j-1.0.20200330.jar',
    url: 'https://repo1.maven.org/maven2/org/jetbrains/intellij/deps/trove4j/1.0.20200330/trove4j-1.0.20200330.jar',
    sha256: 'c5fd725bffab51846bf3c77db1383c60aaaebfe1b7fe2f00d23fe1b7df0a439d',
  },
  {
    file: 'lib/annotations-13.0.jar',
    url: 'https://repo1.maven.org/maven2/org/jetbrains/annotations/13.0/annotations-13.0.jar',
    sha256: 'ace2a10dc8e2d5fd34925ecac03e4988b2c0f851650c94b8cef49ba1bd111478',
  },
];

function usage() {
  console.error(
    [
      'Usage: node examples/mote-chat-rune/scripts/android-apk-check.js [options]',
      '',
      'Options:',
      '  --rune-bin PATH  Existing Rune CLI executable (default: cargo install pinned rune-cli)',
      '  --work-dir DIR   Keep downloads/artifacts in an explicit work directory',
      '  --keep           Do not delete the temporary work directory',
      '  --help           Show this help',
    ].join('\n'),
  );
  process.exit(2);
}

function assert(condition, message) {
  if (!condition) throw new Error(message);
}

function sha256(buffer) {
  return crypto.createHash('sha256').update(buffer).digest('hex');
}

function fileSha256(file) {
  return sha256(fs.readFileSync(file));
}

function tail(text, lines = 80) {
  return String(text || '')
    .split(/\r?\n/)
    .slice(-lines)
    .join('\n');
}

function run(command, args, options = {}) {
  return spawnSync(command, args, {
    cwd: options.cwd || repo,
    env: options.env || process.env,
    encoding: 'utf8',
    maxBuffer: 64 * 1024 * 1024,
    timeout: options.timeout || 900000,
  });
}

async function sleep(ms) {
  await new Promise((resolve) => setTimeout(resolve, ms));
}

async function downloadVerified(url, destination, expectedSha256) {
  if (fs.existsSync(destination) && fileSha256(destination) === expectedSha256) {
    return;
  }
  fs.mkdirSync(path.dirname(destination), { recursive: true });
  let lastError = null;
  for (let attempt = 1; attempt <= 3; attempt += 1) {
    try {
      const response = await fetch(url, {
        headers: { 'User-Agent': 'mote-android-apk-check' },
        signal: AbortSignal.timeout(120000),
      });
      if (!response.ok) throw new Error(`HTTP ${response.status} for ${url}`);
      const bytes = Buffer.from(await response.arrayBuffer());
      const actual = sha256(bytes);
      if (actual !== expectedSha256) {
        throw new Error(
          `SHA-256 mismatch for ${url}: expected ${expectedSha256}, got ${actual}`,
        );
      }
      fs.writeFileSync(destination, bytes);
      return;
    } catch (error) {
      lastError = error;
      if (attempt < 3) await sleep(500 * attempt);
    }
  }
  throw new Error(
    `download failed for ${url}: ${lastError instanceof Error ? lastError.message : String(lastError)}`,
  );
}

function createKotlincWrapper(kotlinHome) {
  const cp = kotlinJars
    .map((jar) => path.join(kotlinHome, jar.file))
    .join(path.delimiter);
  const binDir = path.join(kotlinHome, 'bin');
  fs.mkdirSync(binDir, { recursive: true });
  if (process.platform === 'win32') {
    const wrapper = path.join(binDir, 'kotlinc.cmd');
    const content = [
      '@echo off',
      `java -cp "${cp}" org.jetbrains.kotlin.cli.jvm.K2JVMCompiler -kotlin-home "${kotlinHome}" %*`,
      '',
    ].join('\r\n');
    fs.writeFileSync(wrapper, content, 'ascii');
  } else {
    const wrapper = path.join(binDir, 'kotlinc');
    const content = [
      '#!/usr/bin/env bash',
      `exec java -cp "${cp}" org.jetbrains.kotlin.cli.jvm.K2JVMCompiler -kotlin-home "${kotlinHome}" "$@"`,
      '',
    ].join('\n');
    fs.writeFileSync(wrapper, content, 'utf8');
    fs.chmodSync(wrapper, 0o755);
  }
}

function ensureRuneCli(workDir, explicitRuneBin) {
  if (explicitRuneBin) {
    const resolved = path.resolve(process.cwd(), explicitRuneBin);
    assert(fs.existsSync(resolved), `--rune-bin does not exist: ${resolved}`);
    return resolved;
  }
  if (process.env.RUNE_BIN) {
    const resolved = path.resolve(process.cwd(), process.env.RUNE_BIN);
    if (fs.existsSync(resolved)) return resolved;
  }
  const pin = JSON.parse(fs.readFileSync(path.join(exampleDir, '.rune-pin.json'), 'utf8'));
  assert(pin.repo && pin.rev, '.rune-pin.json must declare repo and rev');
  const root = path.join(workDir, 'rune-cli');
  const binary = path.join(root, 'bin', `rune${exeSuffix}`);
  if (fs.existsSync(binary)) return binary;
  console.log(`Installing pinned rune CLI (${pin.rev.slice(0, 12)})...`);
  const cargo = process.env.CARGO || 'cargo';
  const result = run(
    cargo,
    [
      'install',
      '--debug',
      '--locked',
      '--git',
      pin.repo,
      '--rev',
      pin.rev,
      '--root',
      root,
      'rune-cli',
    ],
    {
      cwd: repo,
      env: {
        ...process.env,
        CARGO_TARGET_DIR: path.join(exampleDir, 'target'),
      },
      timeout: 1200000,
    },
  );
  if (result.status !== 0) {
    throw new Error(
      `failed to install pinned rune CLI\n${tail(result.stdout)}\n${tail(result.stderr)}`,
    );
  }
  assert(fs.existsSync(binary), `rune CLI was not installed at ${binary}`);
  return binary;
}

function findAndroidSdk() {
  const candidates = [
    process.env.ANDROID_HOME,
    process.env.ANDROID_SDK_ROOT,
    process.platform === 'win32' ? 'C:\\Android\\android-sdk' : null,
    process.platform === 'win32'
      ? path.join(process.env.LOCALAPPDATA || '', 'Android', 'Sdk')
      : null,
    process.platform === 'win32'
      ? 'C:\\Program Files (x86)\\Android\\android-sdk'
      : null,
    process.platform === 'win32' ? null : path.join(os.homedir(), 'Android', 'Sdk'),
    process.platform === 'win32' ? null : '/usr/local/lib/android/sdk',
  ].filter(Boolean);
  for (const candidate of candidates) {
    const buildTools = path.join(candidate, 'build-tools');
    if (fs.existsSync(buildTools)) return candidate;
  }
  throw new Error(
    `Android SDK not found (set ANDROID_HOME; checked ${candidates.join(', ')})`,
  );
}

function latestBuildTool(sdkDir, base) {
  const buildTools = path.join(sdkDir, 'build-tools');
  const versions = fs
    .readdirSync(buildTools)
    .filter((name) => /^\d+\.\d+\.\d+$/.test(name))
    .sort((left, right) => {
      const a = left.split('.').map(Number);
      const b = right.split('.').map(Number);
      for (let index = 0; index < 3; index += 1) {
        if (a[index] !== b[index]) return b[index] - a[index];
      }
      return 0;
    });
  for (const version of versions) {
    for (const suffix of process.platform === 'win32' ? ['.exe', '.bat', '.cmd', ''] : ['']) {
      const candidate = path.join(buildTools, version, `${base}${suffix}`);
      if (fs.existsSync(candidate)) return candidate;
    }
  }
  throw new Error(`Android build-tool ${base} not found under ${buildTools}`);
}

function latestBuildToolJar(sdkDir, relativePath) {
  const buildTools = path.join(sdkDir, 'build-tools');
  const versions = fs
    .readdirSync(buildTools)
    .filter((name) => /^\d+\.\d+\.\d+$/.test(name))
    .sort((left, right) => {
      const a = left.split('.').map(Number);
      const b = right.split('.').map(Number);
      for (let index = 0; index < 3; index += 1) {
        if (a[index] !== b[index]) return b[index] - a[index];
      }
      return 0;
    });
  for (const version of versions) {
    const candidate = path.join(buildTools, version, relativePath);
    if (fs.existsSync(candidate)) return candidate;
  }
  throw new Error(`Android build-tool jar ${relativePath} not found under ${buildTools}`);
}

function assertTool(tool, args, cwd, env = process.env) {
  const result = run(tool, args, { cwd, env, timeout: 180000 });
  if (result.status !== 0) {
    throw new Error(
      `${path.basename(tool)} ${args.join(' ')} failed\n${tail(result.stdout)}\n${tail(result.stderr)}`,
    );
  }
  return `${result.stdout || ''}\n${result.stderr || ''}`;
}

async function main() {
  const args = process.argv.slice(2);
  let runeBin = null;
  let explicitWorkDir = null;
  let keep = false;
  for (let index = 0; index < args.length; index += 1) {
    const arg = args[index];
    if (arg === '--rune-bin') {
      index += 1;
      runeBin = args[index] || null;
    } else if (arg === '--work-dir') {
      index += 1;
      explicitWorkDir = args[index] || null;
    } else if (arg === '--keep') {
      keep = true;
    } else if (arg === '--help' || arg === '-h') {
      usage();
    } else {
      usage();
    }
  }

  const workDir = explicitWorkDir
    ? path.resolve(process.cwd(), explicitWorkDir)
    : fs.mkdtempSync(path.join(os.tmpdir(), 'mote-android-check-'));
  fs.mkdirSync(workDir, { recursive: true });
  try {
    console.log(`Preparing pinned Kotlin ${KOTLIN_HOME_VERSION} compiler...`);
    const kotlinHome = path.join(workDir, 'kotlin-home');
    for (const jar of kotlinJars) {
      await downloadVerified(
        jar.url,
        path.join(kotlinHome, jar.file),
        jar.sha256,
      );
    }
    createKotlincWrapper(kotlinHome);

    const sdkDir = findAndroidSdk();
    const ndkDir = path.join(sdkDir, 'ndk');
    assert(fs.existsSync(ndkDir), `Android NDK not found under ${ndkDir}`);
    const aapt2 = latestBuildTool(sdkDir, 'aapt2');
    const apksignerJar = latestBuildToolJar(sdkDir, path.join('lib', 'apksigner.jar'));
    const java =
      process.env.JAVA_HOME &&
      fs.existsSync(
        path.join(process.env.JAVA_HOME, 'bin', `java${exeSuffix}`),
      )
        ? path.join(process.env.JAVA_HOME, 'bin', `java${exeSuffix}`)
        : 'java';

    console.log('Ensuring aarch64-linux-android Rust target...');
    const rustup = run('rustup', ['target', 'add', 'aarch64-linux-android'], {
      cwd: repo,
      env: process.env,
      timeout: 300000,
    });
    if (rustup.status !== 0) {
      throw new Error(
        `rustup target add aarch64-linux-android failed\n${tail(rustup.stdout)}\n${tail(rustup.stderr)}`,
      );
    }

    const rune = ensureRuneCli(workDir, runeBin);
    console.log(`Building Android APK with ${rune}...`);
    const buildEnv = {
      ...process.env,
      ANDROID_HOME: sdkDir,
      ANDROID_SDK_ROOT: sdkDir,
      KOTLIN_HOME: kotlinHome,
      CARGO_TARGET_DIR: path.join(exampleDir, 'target'),
      PATH: `${path.join(kotlinHome, 'bin')}${path.delimiter}${process.env.PATH || ''}`,
    };
    const build = run(
      rune,
      ['android', 'build', '--abi', 'arm64-v8a'],
      { cwd: exampleDir, env: buildEnv, timeout: 1200000 },
    );
    const buildOutput = `${build.stdout || ''}\n${build.stderr || ''}`;
    if (build.status !== 0) {
      throw new Error(`rune android build failed\n${tail(buildOutput, 140)}`);
    }
    const builtLine = buildOutput
      .split(/\r?\n/)
      .find((line) => line.includes('Built APK:'));
    assert(builtLine, `rune android build did not report an APK path\n${tail(buildOutput)}`);

    const apk = path.join(exampleDir, 'target', 'android', 'app', 'app-arm64-v8a.apk');
    assert(fs.existsSync(apk), `APK not found at ${apk}`);
    const size = fs.statSync(apk).size;
    assert(size > 1024 * 1024, `APK is unexpectedly small: ${size} bytes`);

    const entries = assertTool('jar', ['tf', apk], repo);
    for (const required of [
      'AndroidManifest.xml',
      'classes.dex',
      'lib/arm64-v8a/libmote_chat_rune.so',
    ]) {
      assert(
        entries.split(/\r?\n/).includes(required),
        `APK is missing entry ${required}`,
      );
    }

    const badging = assertTool(aapt2, ['dump', 'badging', apk], repo);
    for (const required of [
      "package: name='com.yoimiya.mote'",
      "launchable-activity: name='dev.rune.RuneActivity'",
      "uses-permission: name='android.permission.INTERNET'",
      "native-code: 'arm64-v8a'",
    ]) {
      assert(badging.includes(required), `APK badging is missing ${required}`);
    }

    const signature = assertTool(
      java,
      ['-jar', apksignerJar, 'verify', '--verbose', apk],
      repo,
    );
    assert(signature.includes('Verifies'), 'apksigner did not verify the APK');
    assert(
      /Verified using v2 scheme \(APK Signature Scheme v2\): true/.test(signature),
      'APK is missing a verified v2 signature',
    );
    assert(
      /Verified using v3 scheme \(APK Signature Scheme v3\): true/.test(signature),
      'APK is missing a verified v3 signature',
    );

    console.log(
      `ANDROID_APK_CHECK_OK (${size} bytes, package=com.yoimiya.mote, abi=arm64-v8a, signed=v2/v3)`,
    );
  } finally {
    if (explicitWorkDir || keep) {
      console.log(`Work directory: ${workDir}`);
    } else {
      fs.rmSync(workDir, { recursive: true, force: true });
    }
  }
}

main().catch((error) => {
  console.error(error instanceof Error ? error.message : String(error));
  process.exitCode = 1;
});
