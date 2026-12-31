'use strict';

const fs = require('node:fs');
const path = require('node:path');
const manifest = require('./package.json');

try {
  if (process.platform !== 'linux' || !['x64', 'arm64'].includes(process.arch)) {
    throw new Error(`unsupported platform: ${process.platform}/${process.arch}; Linux x64 or arm64 is required`);
  }
  const dependency = `${manifest.name}-linux-${process.arch}`;
  let packagePath;
  try {
    packagePath = require.resolve(`${dependency}/package.json`);
  } catch {
    throw new Error(`missing ${dependency}@${manifest.version}; reinstall with optional dependencies enabled, or use the binary installer`);
  }
  const installed = JSON.parse(fs.readFileSync(packagePath, 'utf8'));
  if (installed.version !== manifest.version) {
    throw new Error(`version mismatch: launcher ${manifest.version}, binary ${installed.version}; reinstall the same version`);
  }
  const binary = path.join(path.dirname(packagePath), 'bin', 'bot-vm-ops');
  if (!fs.statSync(binary).isFile()) throw new Error('native binary is not a regular file');
  fs.accessSync(binary, fs.constants.X_OK);
  process.stdout.write(binary);
} catch (error) {
  console.error(`bot-vm-ops: ${error.message}`);
  process.exitCode = 1;
}
