// One local entry for the browser suite: frontend, release binary, Chromium, Playwright.
import { spawnSync } from 'node:child_process'
import fs from 'node:fs'
import path from 'node:path'
import { fileURLToPath } from 'node:url'

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '..')
const web = path.join(repoRoot, 'web')

function run(command, args, options = {}) {
  const result = spawnSync(command, args, { stdio: 'inherit', cwd: repoRoot, ...options })
  if (result.error) throw result.error
  if (result.status !== 0) process.exit(result.status ?? 1)
}

const skipBuild = process.env.BOT_VM_E2E_SKIP_BUILD === '1'
if (!skipBuild) {
  if (!fs.existsSync(path.join(web, 'node_modules', '@playwright', 'test'))) {
    run('npm', ['ci', '--prefix', 'web'])
  }
  run('npm', ['--prefix', 'web', 'run', 'build'])
  run('sh', ['scripts/cargo.sh', 'build', '--release', '--locked'], {
    env: { ...process.env, CARGO_TARGET_DIR: path.join(repoRoot, 'target', 'e2e') },
  })
}
run('npx', ['playwright', 'install', 'chromium'], { cwd: web })
const extra = process.argv.slice(2)
run('npx', ['playwright', 'test', ...extra], { cwd: web })
