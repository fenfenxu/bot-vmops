#!/usr/bin/env node
// Isolated launch, doctor, and one web-console drive for Bot VM Ops.
// Evidence is written under .artifacts/verify-bot-vm-ops/ and is not deleted by cleanup.
import { spawn, spawnSync } from 'node:child_process'
import fs from 'node:fs'
import net from 'node:net'
import os from 'node:os'
import path from 'node:path'
import { setTimeout as delay } from 'node:timers/promises'

const repo = path.resolve(import.meta.dirname, '../../../..')
const statePath = path.join(os.homedir(), '.cache', 'bot-vm-ops-verify', 'latest.json')
const phrase = 'verify-note body 52b5'

function fail(message) {
  console.error(message)
  process.exitCode = 1
}

function readState() {
  if (!fs.existsSync(statePath)) throw new Error(`no verification instance; missing ${statePath}`)
  return JSON.parse(fs.readFileSync(statePath, 'utf8'))
}

function writeState(state) {
  fs.mkdirSync(path.dirname(statePath), { recursive: true, mode: 0o700 })
  const next = `${statePath}.tmp`
  fs.writeFileSync(next, `${JSON.stringify(state, null, 2)}\n`, { mode: 0o600 })
  fs.renameSync(next, statePath)
  fs.chmodSync(statePath, 0o600)
}

function crateVersion() {
  const match = fs.readFileSync(path.join(repo, 'Cargo.toml'), 'utf8').match(/^version = "([^"]+)"/m)
  if (!match) throw new Error('Cargo.toml has no package version')
  return match[1]
}

function binaryPath() {
  const binary = path.join(repo, 'target', 'debug', 'bot-vm-ops')
  if (!fs.existsSync(binary)) {
    throw new Error(
      `missing ${binary}. From ${repo} run: test -f web/dist/index.html || npm --prefix web run build; cargo build --offline --locked --bin bot-vm-ops`,
    )
  }
  if (!fs.existsSync(path.join(repo, 'web', 'dist', 'index.html'))) {
    throw new Error('web/dist/index.html is missing, so the embedded console is not the current frontend. Run: npm --prefix web run build && cargo build --offline --locked --bin bot-vm-ops')
  }
  return binary
}

function cmdline(pid) {
  try {
    return fs.readFileSync(`/proc/${pid}/cmdline`)
  } catch {
    return null
  }
}

function ownedByUs(state) {
  const raw = cmdline(state.pid)
  if (!raw) return false
  const text = raw.toString('utf8')
  return text.includes(state.dataDir) && text.includes(`127.0.0.1:${state.port}`) && text.includes('serve')
}

async function freePort() {
  const server = net.createServer()
  await new Promise((resolve, reject) => {
    server.once('error', reject)
    server.listen(0, '127.0.0.1', resolve)
  })
  const port = server.address().port
  await new Promise((resolve, reject) => server.close((error) => (error ? reject(error) : resolve())))
  return port
}

function mkdirPrivate(dir) {
  fs.mkdirSync(dir, { recursive: true, mode: 0o700 })
  fs.chmodSync(dir, 0o700)
}

async function waitForReady(state, version) {
  const deadline = Date.now() + 30000
  let last = 'no response'
  while (Date.now() < deadline) {
    const log = fs.existsSync(state.logFile) ? fs.readFileSync(state.logFile, 'utf8') : ''
    if (log.includes('error:') && !log.includes(`listening on http://127.0.0.1:${state.port}`)) {
      throw new Error(`serve failed before listen:\n${log.slice(-2000)}`)
    }
    try {
      const response = await fetch(`${state.origin}/api/health`)
      const body = await response.json()
      last = `${response.status} ${body.data?.status} ${body.data?.version}`
      if (response.status === 200 && body.data?.status === 'ready' && body.data?.version === version) return body.data
    } catch (error) {
      last = error instanceof Error ? error.message : String(error)
    }
    await delay(400)
  }
  throw new Error(`serve did not become ready (${version}): ${last}`)
}

async function launch() {
  const version = crateVersion()
  const binary = binaryPath()
  const runId = new Date().toISOString().replace(/[:.]/g, '-')
  const scratch = fs.mkdtempSync(path.join(os.tmpdir(), 'bot-vm-ops-verify-'))
  const dataDir = path.join(scratch, 'data')
  const fileRoot = path.join(scratch, 'files')
  mkdirPrivate(dataDir)
  mkdirPrivate(fileRoot)
  fs.writeFileSync(path.join(fileRoot, 'seed-welcome.txt'), 'seeded-for-verify\n', { mode: 0o644 })
  const port = await freePort()
  const origin = `http://127.0.0.1:${port}`
  const evidence = path.join(repo, '.artifacts', 'verify-bot-vm-ops', runId)
  fs.mkdirSync(evidence, { recursive: true })
  const logFile = path.join(scratch, 'serve.log')
  const logFd = fs.openSync(logFile, 'a')
  const args = [
    'serve',
    '--bind', `127.0.0.1:${port}`,
    '--token-file', path.join(dataDir, 'token'),
    '--data-dir', dataDir,
    '--file-root', fileRoot,
    '--web-origin', origin,
    '--no-grok-discovery',
  ]
  const child = spawn(binary, args, { detached: true, stdio: ['ignore', logFd, logFd], cwd: scratch })
  child.unref()
  fs.closeSync(logFd)
  const state = {
    runId,
    pid: child.pid,
    port,
    origin,
    scratch,
    dataDir,
    fileRoot,
    tokenFile: path.join(dataDir, 'token'),
    evidence,
    logFile,
    binary,
    version,
    startedAt: new Date().toISOString(),
  }
  writeState(state)
  try {
    await waitForReady(state, version)
  } catch (error) {
    cleanupProcess(state)
    throw error
  }
  process.stdout.write(`${JSON.stringify({ runId, pid: state.pid, origin, evidence, fileRoot, dataDir, version })}\n`)
}

function tokenValue(state) {
  const value = fs.readFileSync(state.tokenFile, 'utf8').trim()
  if (!/^[0-9a-f]{64}$/.test(value)) throw new Error('token file is not 64 hexadecimal characters')
  const mode = fs.statSync(state.tokenFile).mode & 0o777
  if (mode !== 0o600) throw new Error(`token file mode is ${mode.toString(8)}, want 600`)
  return value
}

async function doctor() {
  const state = readState()
  const version = crateVersion()
  if (!ownedByUs(state)) throw new Error(`pid ${state.pid} is not the serve process started for ${state.dataDir}`)
  const listed = spawnSync('lsof', ['-nP', '-a', '-p', String(state.pid), `-iTCP:${state.port}`, '-sTCP:LISTEN'], { encoding: 'utf8' })
  if (listed.status !== 0 || !listed.stdout.includes(String(state.pid))) {
    throw new Error(`pid ${state.pid} is not listening on 127.0.0.1:${state.port}`)
  }
  const healthResponse = await fetch(`${state.origin}/api/health`)
  const health = await healthResponse.json()
  if (healthResponse.status !== 200 || health.data?.status !== 'ready' || health.data?.version !== version) {
    throw new Error(`health is not a usable ${version} instance: HTTP ${healthResponse.status} ${JSON.stringify(health.data)}`)
  }
  const token = tokenValue(state)
  const current = await fetch(`${state.origin}/api/system/current`, { headers: { Authorization: `Bearer ${token}` } })
  if (current.status !== 200) throw new Error(`bearer token was rejected by /api/system/current: HTTP ${current.status}`)
  const report = {
    ok: true,
    runId: state.runId,
    pid: state.pid,
    origin: state.origin,
    version: health.data.version,
    status: health.data.status,
    dataDir: state.dataDir,
    fileRoot: state.fileRoot,
    tokenMode: '0600',
    bearer: 'accepted',
  }
  fs.writeFileSync(path.join(state.evidence, 'doctor.json'), `${JSON.stringify(report, null, 2)}\n`)
  process.stdout.write(`${JSON.stringify(report)}\n`)
}

async function drive() {
  const state = readState()
  await doctor()
  const token = tokenValue(state)
  const playwrightPath = path.join(repo, 'web', 'node_modules', 'playwright', 'index.js')
  if (!fs.existsSync(playwrightPath)) throw new Error(`missing ${playwrightPath}. Run npm ci in web/`)
  const loaded = await import(playwrightPath)
  const chromium = loaded.chromium ?? loaded.default?.chromium
  if (!chromium?.launch) throw new Error(`playwright at ${playwrightPath} did not export chromium`)
  const browser = await chromium.launch({
    channel: 'chrome',
    headless: true,
    args: ['--no-sandbox', '--disable-dev-shm-usage'],
  })
  const page = await browser.newPage({ locale: 'zh-CN', viewport: { width: 1440, height: 900 } })
  page.setDefaultTimeout(20000)
  const steps = []
  const shot = async (name) => {
    const file = path.join(state.evidence, name)
    await page.screenshot({ path: file })
    steps.push(name)
  }
  try {
    await page.addInitScript(() => localStorage.setItem('bot-vm-ops.locale', 'zh-CN'))
    await page.goto(state.origin, { waitUntil: 'domcontentloaded' })
    const tokenInput = page.locator('#token')
    await tokenInput.waitFor()
    await page.getByRole('button', { name: '进入监控面板', exact: true }).waitFor()
    await tokenInput.fill(token)
    await page.getByRole('button', { name: '进入监控面板', exact: true }).click()
    await page.getByRole('navigation', { name: '主导航' }).waitFor()
    await page.getByRole('button', { name: '文件管理', exact: true }).waitFor()
    await shot('01-overview.png')
    const storage = await page.evaluate((secret) => ({
      localStorage: Object.keys(localStorage),
      sessionStorage: Object.keys(sessionStorage),
      cookie: document.cookie,
      tokenInLocal: Object.values(localStorage).some((value) => value.includes(secret)),
      tokenInSession: Object.values(sessionStorage).some((value) => value.includes(secret)),
      sessionCookieVisible: document.cookie.includes('bot_vm_ops_session'),
    }), token)
    await page.getByRole('button', { name: '文件管理', exact: true }).click()
    await page.getByRole('button', { name: '新建文件', exact: true }).click()
    const dialog = page.getByRole('dialog', { name: '新建文件' })
    await dialog.locator('#file-target').fill('verify-note.txt')
    await dialog.getByRole('button', { name: '确认', exact: true }).click()
    await page.getByRole('status').filter({ hasText: '操作已完成' }).waitFor()
    const created = page.getByRole('button', { name: 'verify-note.txt', exact: true })
    await created.waitFor()
    await shot('02-file-created.png')
    await created.click()
    const editor = page.locator('.cm-content')
    await editor.waitFor()
    await editor.click()
    await page.keyboard.type(phrase)
    await page.getByRole('button', { name: '保存修改', exact: true }).click()
    await page.getByRole('status').filter({ hasText: '文件已保存' }).waitFor()
    await shot('03-file-saved.png')
    const diskPath = path.join(state.fileRoot, 'verify-note.txt')
    const disk = fs.readFileSync(diskPath, 'utf8')
    if (!disk.includes(phrase)) throw new Error(`disk file does not contain the saved phrase: ${JSON.stringify(disk)}`)
    // The default 列表 view keeps the editor in a modal that covers the sidebar.
    await page.getByRole('button', { name: '关闭（Esc）', exact: true }).click()
    await page.getByRole('dialog', { name: '文本编辑器' }).waitFor({ state: 'hidden' })
    await page.getByRole('button', { name: '实时总览', exact: true }).click()
    await page.getByRole('button', { name: '文件管理', exact: true }).click()
    await page.getByRole('button', { name: 'verify-note.txt', exact: true }).click()
    await editor.waitFor()
    const reopened = await editor.innerText()
    if (!reopened.includes(phrase)) throw new Error(`reopened editor does not show the saved phrase: ${JSON.stringify(reopened)}`)
    const proof = {
      feature: 'file-manager',
      entry: 'sidebar 文件管理 → 新建文件 → 保存修改 → 离开后再打开',
      runId: state.runId,
      origin: state.origin,
      pid: state.pid,
      version: state.version,
      file: 'verify-note.txt',
      diskPath,
      disk,
      reopened,
      storage,
      screenshots: steps,
    }
    fs.writeFileSync(path.join(state.evidence, 'drive.json'), `${JSON.stringify(proof, null, 2)}\n`)
    process.stdout.write(`${JSON.stringify({ evidence: state.evidence, file: diskPath, screenshots: steps })}\n`)
  } catch (error) {
    try { await shot('failure.png') } catch { /* page may already be closed */ }
    throw error
  } finally {
    await browser.close()
  }
}

function cleanupProcess(state) {
  if (state?.pid && ownedByUs(state)) {
    try { process.kill(state.pid, 'SIGTERM') } catch { /* already gone */ }
    const deadline = Date.now() + 5000
    while (Date.now() < deadline && cmdline(state.pid)) {
      spawnSync('sleep', ['0.1'])
    }
    if (cmdline(state.pid) && ownedByUs(state)) {
      try { process.kill(state.pid, 'SIGKILL') } catch { /* already gone */ }
    }
  }
  if (state?.scratch && state.scratch.startsWith(os.tmpdir()) && fs.existsSync(state.scratch)) {
    fs.rmSync(state.scratch, { recursive: true, force: true })
  }
}

function cleanup() {
  const state = fs.existsSync(statePath) ? readState() : null
  if (!state) {
    process.stdout.write('{"cleaned":false,"reason":"no instance"}\n')
    return
  }
  const evidence = state.evidence
  cleanupProcess(state)
  if (fs.existsSync(statePath)) {
    const current = JSON.parse(fs.readFileSync(statePath, 'utf8'))
    if (current.runId === state.runId) fs.rmSync(statePath, { force: true })
  }
  process.stdout.write(`${JSON.stringify({ cleaned: true, runId: state.runId, evidenceKept: evidence })}\n`)
}

function evidencePresent(dir) {
  for (const name of ['doctor.json', 'drive.json', '01-overview.png', '02-file-created.png', '03-file-saved.png']) {
    const file = path.join(dir, name)
    if (!fs.existsSync(file) || fs.statSync(file).size === 0) throw new Error(`missing proof file ${file}`)
  }
}

async function prove() {
  let evidence = null
  try {
    await launch()
    const state = readState()
    evidence = state.evidence
    await doctor()
    await drive()
    evidencePresent(evidence)
  } finally {
    try { cleanup() } catch (error) { console.error(error) }
  }
  if (process.exitCode) return
  evidencePresent(evidence)
  process.stdout.write(`${JSON.stringify({ proved: true, evidence })}\n`)
}

const command = process.argv[2]
try {
  if (command === 'launch') await launch()
  else if (command === 'doctor') await doctor()
  else if (command === 'drive') await drive()
  else if (command === 'cleanup') cleanup()
  else if (command === 'prove') await prove()
  else {
    fail('usage: verify-bot-vm-ops.mjs launch|doctor|drive|cleanup|prove')
  }
} catch (error) {
  fail(error instanceof Error ? error.stack || error.message : String(error))
}
