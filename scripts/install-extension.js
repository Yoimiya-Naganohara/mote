#!/usr/bin/env node
// Versioned local extension package installer for mote.
// Usage:
//   node scripts/install-extension.js install <package-dir> [--target DIR] [--force]
//   node scripts/install-extension.js list [--target DIR]
//   node scripts/install-extension.js remove <name> [--target DIR]
const fs = require('node:fs');
const os = require('node:os');
const path = require('node:path');

function usage() {
  console.error(
    [
      'Usage:',
      '  node scripts/install-extension.js install <package-dir> [--target DIR] [--force]',
      '  node scripts/install-extension.js list [--target DIR]',
      '  node scripts/install-extension.js remove <name> [--target DIR]',
    ].join('\n'),
  );
  process.exit(2);
}

function parseArgs(argv) {
  const flags = { force: false, target: null, positional: [] };
  for (let index = 0; index < argv.length; index += 1) {
    const arg = argv[index];
    if (arg === '--force') flags.force = true;
    else if (arg === '--target') {
      index += 1;
      if (index >= argv.length) usage();
      flags.target = argv[index];
    } else if (arg === '--help' || arg === '-h') usage();
    else flags.positional.push(arg);
  }
  return flags;
}

function moteHome() {
  if (process.env.MOTE_HOME && process.env.MOTE_HOME.trim()) return process.env.MOTE_HOME.trim();
  if (process.env.TINY_AGENT_HOME && process.env.TINY_AGENT_HOME.trim()) {
    return process.env.TINY_AGENT_HOME.trim();
  }
  const home = os.homedir();
  const current = path.join(home, '.mote');
  const legacy = path.join(home, '.tiny-agent');
  if (!fs.existsSync(current) && fs.existsSync(legacy)) return legacy;
  return current;
}

function validateName(name) {
  if (typeof name !== 'string' || !/^[A-Za-z0-9._-]+$/.test(name)) {
    throw new Error(`invalid package name: ${JSON.stringify(name)}`);
  }
}

function readManifest(dir) {
  const file = path.join(dir, 'mote-package.json');
  if (!fs.existsSync(file)) throw new Error(`missing ${file}`);
  const manifest = JSON.parse(fs.readFileSync(file, 'utf8'));
  validateName(manifest.name);
  if (typeof manifest.version !== 'string' || !manifest.version.trim()) {
    throw new Error('package manifest needs a non-empty version');
  }
  if (!Array.isArray(manifest.files) || manifest.files.length === 0) {
    throw new Error('package manifest needs a non-empty files array');
  }
  for (const rel of manifest.files) {
    if (typeof rel !== 'string' || !rel || path.isAbsolute(rel)) {
      throw new Error(`invalid package file entry: ${JSON.stringify(rel)}`);
    }
    const normalized = path.normalize(rel);
    if (normalized === '..' || normalized.startsWith(`..${path.sep}`)) {
      throw new Error(`package file escapes package dir: ${rel}`);
    }
  }
  return manifest;
}

function targetDir(flags) {
  return flags.target ? path.resolve(flags.target) : path.join(moteHome(), 'extensions');
}

function installedPackages(target) {
  if (!fs.existsSync(target)) return [];
  const result = [];
  for (const entry of fs.readdirSync(target, { withFileTypes: true })) {
    if (!entry.isDirectory()) continue;
    const dir = path.join(target, entry.name);
    if (!fs.existsSync(path.join(dir, 'mote-package.json'))) continue;
    const manifest = readManifest(dir);
    result.push({
      name: manifest.name,
      version: manifest.version,
      description: manifest.description || '',
      path: dir,
    });
  }
  result.sort((a, b) => a.name.localeCompare(b.name));
  return result;
}

function install(packageDir, target, force) {
  const source = path.resolve(packageDir);
  const manifest = readManifest(source);
  const destination = path.join(target, manifest.name);
  const previous = fs.existsSync(path.join(destination, 'mote-package.json'))
    ? readManifest(destination)
    : null;
  if (previous && previous.version === manifest.version && !force) {
    return {
      ok: true,
      changed: false,
      name: manifest.name,
      version: manifest.version,
      path: destination,
      reason: 'already installed',
    };
  }
  fs.mkdirSync(target, { recursive: true });
  const stage = path.join(target, `.${manifest.name}.tmp-${process.pid}`);
  fs.rmSync(stage, { recursive: true, force: true });
  fs.mkdirSync(stage, { recursive: true });
  try {
    for (const rel of manifest.files) {
      const from = path.resolve(source, rel);
      const to = path.resolve(stage, rel);
      if (!to.startsWith(path.resolve(stage) + path.sep)) {
        throw new Error(`package file escapes stage dir: ${rel}`);
      }
      fs.mkdirSync(path.dirname(to), { recursive: true });
      fs.copyFileSync(from, to);
    }
    fs.writeFileSync(
      path.join(stage, 'mote-package.json'),
      JSON.stringify(manifest, null, 2) + '\n',
    );
    fs.rmSync(destination, { recursive: true, force: true });
    fs.renameSync(stage, destination);
  } catch (error) {
    fs.rmSync(stage, { recursive: true, force: true });
    throw error;
  }
  return {
    ok: true,
    changed: true,
    previous_version: previous ? previous.version : null,
    name: manifest.name,
    version: manifest.version,
    path: destination,
  };
}

function main() {
  const flags = parseArgs(process.argv.slice(2));
  const [command, arg] = flags.positional;
  if (!command) usage();
  const target = targetDir(flags);
  if (command === 'install') {
    if (!arg) usage();
    console.log(JSON.stringify(install(arg, target, flags.force)));
  } else if (command === 'list') {
    console.log(JSON.stringify({ ok: true, target, packages: installedPackages(target) }));
  } else if (command === 'remove') {
    if (!arg) usage();
    validateName(arg);
    const dir = path.join(target, arg);
    const existed = fs.existsSync(dir);
    if (existed) fs.rmSync(dir, { recursive: true, force: true });
    console.log(JSON.stringify({ ok: true, name: arg, removed: existed, path: dir }));
  } else {
    usage();
  }
}

try {
  main();
} catch (error) {
  console.error(error.message);
  process.exit(1);
}
