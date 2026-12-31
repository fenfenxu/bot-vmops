'use strict';

const fs = require('node:fs');
const path = require('node:path');
const {spawnSync} = require('node:child_process');
const manifest = require('./package.json');
const args = process.argv.slice(2);
const json = args.includes('--json');
const stable = /^(0|[1-9]\d*)\.(0|[1-9]\d*)\.(0|[1-9]\d*)$/;

function npm(arguments_, timeout = 30000) {
  const result = spawnSync('npm', arguments_, {
    encoding: 'utf8', timeout, maxBuffer: 1024 * 1024,
    // Updating the package can remove this directory while npm is running.
    cwd: path.parse(__dirname).root,
  });
  if (result.error) throw result.error;
  if (result.status !== 0) throw new Error(result.stderr.trim() || `npm exited with ${result.status}`);
  return result;
}

try {
  let check = false;
  let version;
  for (let index = 0; index < args.length; index++) {
    switch (args[index]) {
      case '--check': check = true; break;
      case '--json': break;
      case '--version':
        version = args[++index];
        if (!stable.test(version || '')) throw new Error('--version requires an exact stable X.Y.Z');
        break;
      case '--help':
      case '-h':
        console.log('Usage: bot-vm-ops update [--check] [--version X.Y.Z] [--json]\n\nUpdate this global npm installation to latest, or an exact version.\n--check only checks availability. Restart the service after updating.');
        process.exit(0);
      default: throw new Error(`unknown update argument: ${args[index]}`);
    }
  }
  if (process.platform !== 'linux' || !['x64', 'arm64'].includes(process.arch)) {
    throw new Error('updates require Linux x64 or arm64');
  }
  const suffix = path.join('lib', 'node_modules', ...manifest.name.split('/'));
  if (!__dirname.endsWith(path.sep + suffix)) {
    throw new Error('update requires a global npm installation; reinstall with npm install -g --prefix <directory> ' + manifest.name + '@latest');
  }
  const prefix = __dirname.slice(0, -suffix.length - 1) || path.sep;
  const target = version || JSON.parse(npm(['view', `${manifest.name}@latest`, 'version', '--json']).stdout);
  if (typeof target !== 'string' || !stable.test(target)) throw new Error('registry returned an invalid stable version');
  const compare = (left, right) => {
    const a = left.split('.').map(Number), b = right.split('.').map(Number);
    for (let i = 0; i < 3; i++) if (a[i] !== b[i]) return a[i] > b[i] ? 1 : -1;
    return 0;
  };
  const available = version ? target !== manifest.version : compare(target, manifest.version) > 0;
  const data = {package: manifest.name, current_version: manifest.version, target_version: target,
    update_available: available, updated: false, prefix, restart_required: false};
  if (!check && available) {
    const result = npm(['install', '--global', '--prefix', prefix, '--include=optional', '--ignore-scripts',
      '--no-audit', '--no-fund', `${manifest.name}@${target}`], 180000);
    // Keep stdout machine readable when --json is selected.
    if (result.stdout) process.stderr.write(result.stdout);
    if (result.stderr) process.stderr.write(result.stderr);
    const installed = JSON.parse(fs.readFileSync(path.join(__dirname, 'package.json'), 'utf8'));
    if (installed.version !== target) throw new Error('updated launcher version does not match requested version');
    const resolved = spawnSync(process.execPath, [path.join(__dirname, 'resolve-binary.cjs')], {
      encoding: 'utf8', timeout: 10000, maxBuffer: 65536,
    });
    if (resolved.error || resolved.status !== 0) throw new Error(resolved.stderr || 'updated native package is unavailable');
    data.updated = true;
    data.restart_required = true;
  }
  if (json) console.log(JSON.stringify({schema_version: 1, data}));
  else if (data.updated) console.log(`Updated ${manifest.version} → ${target}. Restart the service to use the new version.`);
  else if (available) console.log(`Update available: ${manifest.version} → ${target}. Run bot-vm-ops update.`);
  else console.log(`Already up to date: ${manifest.version}.`);
} catch (error) {
  console.error(json ? JSON.stringify({schema_version: 1, error: {code: 'update_failed', message: error.message}})
    : `bot-vm-ops: ${error.message}`);
  process.exitCode = 1;
}
