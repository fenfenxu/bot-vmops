import fs from 'node:fs'
import path from 'node:path'
import { fileURLToPath } from 'node:url'
import { expect, type Page } from '@playwright/test'

export interface ServerInfo {
  baseUrl: string
  token: string
  pid: number
  botPid: number
  botName: string
  fixtureSource: string
  fileRoot: string
  packDir: string
  narrowDir: string
  logRoot: string
  sleeper: string
  procs: string
  root: string
}

const repoRoot = path.resolve(path.dirname(fileURLToPath(import.meta.url)), '../..')

export function serverInfo(): ServerInfo {
  const file = path.join(repoRoot, '.artifacts', 'e2e', 'server.json')
  return JSON.parse(fs.readFileSync(file, 'utf8')) as ServerInfo
}

export async function login(page: Page): Promise<ServerInfo> {
  const info = serverInfo()
  await page.goto(info.baseUrl)
  await page.getByLabel('访问凭据').fill(info.token)
  await page.getByRole('button', { name: '进入监控面板' }).click()
  await expect(page.getByRole('heading', { name: '实时总览', exact: true })).toBeVisible()
  return info
}

export async function shot(page: Page, name: string): Promise<void> {
  const directory = path.join(repoRoot, '.artifacts', 'e2e', 'shots')
  fs.mkdirSync(directory, { recursive: true })
  await page.screenshot({ path: path.join(directory, name), fullPage: true })
}

export async function csrfToken(page: Page): Promise<string> {
  return page.evaluate(async () => {
    const response = await fetch('/api/session')
    const body = await response.json()
    if (!response.ok) throw new Error(`session ${response.status}`)
    return body.data.csrf_token as string
  })
}
