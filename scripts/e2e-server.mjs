// Isolated bot-vm-ops instance for the Playwright suite.
// Creates 0700 directories, never touches /workspace/bot-vm-ops or port 9876,
// and records only the pid this process spawned so teardown can stop that pid.
import { spawn, execFileSync } from 'node:child_process'
import fs from 'node:fs'
import os from 'node:os'
import path from 'node:path'
import net from 'node:net'
import { fileURLToPath } from 'node:url'

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..')
export const statePath = path.join(repoRoot, '.artifacts', 'e2e', 'server.json')

function mkdir0700(directory) {
  fs.mkdirSync(directory, { recursive: true })
  fs.chmodSync(directory, 0o700)
}

function delay(ms) {
  return new Promise(resolve => setTimeout(resolve, ms))
}

function alive(pid) {
  try {
    process.kill(pid, 0)
    return true
  } catch {
    return false
  }
}

export function killPid(pid, signal = 'SIGTERM') {
  if (!Number.isInteger(pid) || pid <= 1) return
  try {
    process.kill(pid, signal)
  } catch (error) {
    if (error.code !== 'ESRCH') throw error
  }
}

async function waitForExit(pid, timeoutMs) {
  const deadline = Date.now() + timeoutMs
  while (alive(pid) && Date.now() < deadline) await delay(50)
  return !alive(pid)
}

function freePort() {
  return new Promise((resolve, reject) => {
    const server = net.createServer()
    server.once('error', reject)
    server.listen(0, '127.0.0.1', () => {
      const address = server.address()
      const port = typeof address === 'object' && address ? address.port : 0
      server.close(error => error ? reject(error) : resolve(port))
    })
  })
}

async function reservePort() {
  for (let attempt = 0; attempt < 5; attempt += 1) {
    const port = await freePort()
    if (port && port !== 9876) return port
  }
  throw new Error('could not reserve a loopback port other than 9876')
}

function compileSleeper(destination) {
  const source = `${destination}.c`
  fs.writeFileSync(source, '#include <unistd.h>\nint main(void) { for (;;) pause(); }\n')
  execFileSync('cc', ['-O2', '-o', destination, source], { stdio: 'inherit' })
  fs.chmodSync(destination, 0o755)
}

function readComm(pid) {
  try {
    return fs.readFileSync(`/proc/${pid}/comm`, 'utf8').trim()
  } catch {
    return ''
  }
}

function waitForComm(pid, name, timeoutMs = 2000) {
  const deadline = Date.now() + timeoutMs
  let comm = readComm(pid)
  while (comm !== name && Date.now() < deadline) {
    Atomics.wait(new Int32Array(new SharedArrayBuffer(4)), 0, 0, 20)
    comm = readComm(pid)
  }
  return comm
}

function spawnNamed(binary, name, directory) {
  const executable = path.join(directory, name)
  fs.linkSync(binary, executable)
  fs.chmodSync(executable, 0o755)
  const child = spawn(executable, [], { detached: true, stdio: 'ignore' })
  child.unref()
  // spawn() returns after fork; comm stays "node" until exec finishes.
  const comm = waitForComm(child.pid, name)
  if (comm !== name) {
    killPid(child.pid, 'SIGKILL')
    throw new Error(`spawned comm ${comm} did not match ${name}`)
  }
  return { pid: child.pid, name, executable }
}

function writeMedia(directory) {
  mkdir0700(directory)
  const png = Buffer.from(
    'iVBORw0KGgoAAAANSUhEUgAAAAEAAAABCAYAAAAfFcSJAAAADUlEQVR42mP8z8BQDwAEhQGAhKmMIQAAAABJRU5ErkJggg==',
    'base64',
  )
  fs.writeFileSync(path.join(directory, 'pixel.png'), png)
  const samples = 8000
  const pcm = Buffer.alloc(samples * 2)
  for (let index = 0; index < samples; index += 1) {
    pcm.writeInt16LE(Math.round(Math.sin((2 * Math.PI * 440 * index) / 8000) * 8000), index * 2)
  }
  const header = Buffer.alloc(44)
  header.write('RIFF', 0)
  header.writeUInt32LE(36 + pcm.length, 4)
  header.write('WAVE', 8)
  header.write('fmt ', 12)
  header.writeUInt32LE(16, 16)
  header.writeUInt16LE(1, 20)
  header.writeUInt16LE(1, 22)
  header.writeUInt32LE(8000, 24)
  header.writeUInt32LE(16000, 28)
  header.writeUInt16LE(2, 32)
  header.writeUInt16LE(16, 34)
  header.write('data', 36)
  header.writeUInt32LE(pcm.length, 40)
  fs.writeFileSync(path.join(directory, 'tone.wav'), Buffer.concat([header, pcm]))
  const clip = path.join(directory, 'clip.mp4')
  execFileSync('ffmpeg', [
    '-y', '-hide_banner', '-loglevel', 'error',
    '-f', 'lavfi', '-i', 'sine=frequency=440:duration=0.6',
    '-f', 'lavfi', '-i', 'color=c=black:s=64x64:d=0.6:r=10',
    '-shortest',
    '-c:v', 'libx264', '-pix_fmt', 'yuv420p', '-preset', 'ultrafast',
    '-c:a', 'aac',
    '-movflags', '+faststart',
    clip,
  ], { stdio: 'inherit', env: { ...process.env, LD_LIBRARY_PATH: '' } })
  fs.writeFileSync(path.join(directory, 'story.md'), '# 审阅标题\n\nE2E 审阅正文\n')
  fs.writeFileSync(path.join(directory, 'readme.md'), '# 预览标题\n\n**渲染后的 Markdown**\n')
  return directory
}

function hardlinkInto(fixtures, directory, names) {
  mkdir0700(directory)
  for (const name of names) {
    const target = path.join(directory, name)
    fs.linkSync(path.join(fixtures, name), target)
    const source = fs.statSync(path.join(fixtures, name))
    const linked = fs.statSync(target)
    if (source.ino !== linked.ino || linked.nlink < 2) {
      throw new Error(`expected a hard link for ${name}`)
    }
  }
}

export async function startIsolatedServer() {
  if (fs.existsSync(statePath)) await stopIsolatedServer()
  const root = fs.mkdtempSync(path.join(os.tmpdir(), 'bot-vm-ops-e2e-'))
  if (root.includes(`${path.sep}workspace${path.sep}bot-vm-ops`)) {
    throw new Error(`refusing to use a production-like temporary directory: ${root}`)
  }
  const configDir = path.join(root, 'config')
  const dataDir = path.join(root, 'data')
  const logDir = path.join(root, 'log')
  const filesRoot = path.join(root, 'files')
  const home = path.join(root, 'home')
  const procs = path.join(root, 'procs')
  for (const directory of [configDir, dataDir, logDir, filesRoot, home, procs, path.join(root, 'xdg-config'), path.join(root, 'xdg-data'), path.join(root, 'xdg-state')]) mkdir0700(directory)
  const port = await reservePort()
  const origin = `http://127.0.0.1:${port}`
  const mediaSrc = writeMedia(path.join(root, 'media-src'))
  const fixtures = path.join(filesRoot, 'fixtures')
  mkdir0700(fixtures)
  for (const name of fs.readdirSync(mediaSrc)) {
    fs.copyFileSync(path.join(mediaSrc, name), path.join(fixtures, name))
  }
  const packDir = path.join(filesRoot, 'review-pack')
  const narrowDir = path.join(filesRoot, 'review-narrow')
  hardlinkInto(mediaSrc, packDir, ['story.md', 'pixel.png', 'clip.mp4', 'tone.wav'])
  hardlinkInto(mediaSrc, narrowDir, ['story.md', 'pixel.png'])
  const work = path.join(filesRoot, 'e2e-work', 'child')
  mkdir0700(work)
  fs.writeFileSync(path.join(work, 'marker.txt'), 'nested marker\n')
  const botsDir = path.join(filesRoot, 'bots', 'e2e', 'logs')
  mkdir0700(botsDir)
  fs.writeFileSync(path.join(botsDir, 'app.log'), '')
  const sleeper = path.join(procs, 'sleeper')
  compileSleeper(sleeper)
  const bot = spawnNamed(sleeper, `e2ebot${process.pid.toString(16).slice(-4)}`, procs)
  const registry = {
    bots: [{
      id: 'e2e-fixture',
      name: 'E2E Fixture Bot',
      adapter_kind: 'generic',
      working_dir: 'bots/e2e',
      log_root: 'bots/e2e/logs',
      match_conditions: { process_name: bot.name },
      capabilities: {
        process_discovery: { status: 'supported' },
        resource_usage: { status: 'supported' },
        logs: { status: 'supported' },
        diagnostics: { status: 'supported' },
      },
    }],
  }
  fs.writeFileSync(path.join(configDir, 'bots.json'), `${JSON.stringify(registry, null, 2)}\n`, { mode: 0o600 })
  const binary = process.env.BOT_VM_E2E_BINARY || path.join(repoRoot, 'target', 'e2e', 'release', 'bot-vm-ops')
  if (!fs.existsSync(binary)) throw new Error(`missing e2e binary ${binary}; run make e2e`)
  const tokenFile = path.join(configDir, 'token')
  const artifacts = path.dirname(statePath)
  mkdir0700(artifacts)
  const logPath = path.join(artifacts, 'server.log')
  const logFd = fs.openSync(logPath, 'w')
  const child = spawn(binary, [
    'serve',
    '--bind', `127.0.0.1:${port}`,
    '--token-file', tokenFile,
    '--config-dir', configDir,
    '--data-dir', dataDir,
    '--log-dir', logDir,
    '--file-root', filesRoot,
    '--web-origin', origin,
    '--no-grok-discovery',
    '--sample-interval-ms', '1000',
    '--process-interval-ms', '1000',
    '--disk-interval-ms', '1000',
  ], {
    cwd: root,
    detached: true,
    stdio: ['ignore', 'ignore', logFd],
    env: {
      ...process.env,
      HOME: home,
      XDG_CONFIG_HOME: path.join(root, 'xdg-config'),
      XDG_DATA_HOME: path.join(root, 'xdg-data'),
      XDG_STATE_HOME: path.join(root, 'xdg-state'),
      BOT_REVIEW_PUBLIC_BASE: origin,
    },
  })
  child.unref()
  fs.closeSync(logFd)
  const state = {
    baseUrl: origin,
    token: '',
    pid: child.pid,
    botPid: bot.pid,
    botName: bot.name,
    fixtureSource: fs.realpathSync(mediaSrc),
    fileRoot: fs.realpathSync(filesRoot),
    packDir: fs.realpathSync(packDir),
    narrowDir: fs.realpathSync(narrowDir),
    logRoot: fs.realpathSync(botsDir),
    sleeper,
    procs,
    root,
    logPath,
  }
  try {
    const deadline = Date.now() + 30_000
    let listening = ''
    while (Date.now() < deadline) {
      const text = fs.existsSync(logPath) ? fs.readFileSync(logPath, 'utf8') : ''
      const match = text.match(/listening on (http:\/\/\S+)/)
      if (match) {
        listening = match[1]
        break
      }
      if (!alive(child.pid)) throw new Error(`service exited before listening\n${text}`)
      await delay(100)
    }
    if (listening !== origin) throw new Error(`expected ${origin}, service log:\n${fs.readFileSync(logPath, 'utf8')}`)
    let health = ''
    while (Date.now() < deadline) {
      const response = await fetch(`${origin}/api/health`).catch(() => null)
      if (response) {
        const body = await response.json()
        health = body.data?.status || ''
        if (health === 'ready') break
      }
      if (!alive(child.pid)) throw new Error(fs.readFileSync(logPath, 'utf8'))
      await delay(200)
    }
    if (health !== 'ready') throw new Error(`collector did not become ready (${health})`)
    const token = fs.readFileSync(tokenFile, 'utf8').trim()
    if (!/^[0-9a-f]{64}$/i.test(token)) throw new Error('token file is not a 64-hex credential')
    state.token = token
    fs.writeFileSync(statePath, `${JSON.stringify(state, null, 2)}\n`, { mode: 0o600 })
    return state
  } catch (error) {
    killPid(child.pid, 'SIGTERM')
    killPid(bot.pid, 'SIGKILL')
    throw error
  }
}

export async function stopIsolatedServer() {
  if (!fs.existsSync(statePath)) return
  const state = JSON.parse(fs.readFileSync(statePath, 'utf8'))
  killPid(state.pid, 'SIGTERM')
  if (state.pid && !(await waitForExit(state.pid, 4_000))) killPid(state.pid, 'SIGKILL')
  killPid(state.botPid, 'SIGKILL')
  state.token = 'redacted'
  fs.writeFileSync(statePath, `${JSON.stringify(state, null, 2)}\n`, { mode: 0o600 })
  if (state.root && state.root.startsWith(os.tmpdir())) fs.rmSync(state.root, { recursive: true, force: true })
}
