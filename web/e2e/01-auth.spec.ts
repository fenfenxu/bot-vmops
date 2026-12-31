import { expect, test } from '@playwright/test'
import { login, serverInfo, shot } from './support'

test('错误凭据被拒绝，正确凭据写入 HttpOnly 会话', async ({ page }) => {
  const info = serverInfo()
  await page.goto(info.baseUrl)
  await expect(page.getByRole('heading', { name: '连接你的主机' })).toBeVisible()
  await page.getByLabel('访问凭据').fill('0'.repeat(64))
  await page.getByRole('button', { name: '进入监控面板' }).click()
  await expect(page.getByRole('alert')).toContainText('凭据不正确')
  await expect(page.getByRole('heading', { name: '连接你的主机' })).toBeVisible()

  await page.getByLabel('访问凭据').fill(info.token)
  await page.getByRole('button', { name: '进入监控面板' }).click()
  await expect(page.getByRole('heading', { name: '实时总览', exact: true })).toBeVisible()
  const cookies = await page.context().cookies()
  const session = cookies.find(cookie => cookie.name === 'bot_vm_ops_session')
  expect(session?.httpOnly).toBe(true)
  expect(session?.value).toBeTruthy()
  expect(await page.evaluate(() => document.cookie.includes('bot_vm_ops_session'))).toBe(false)
  await page.reload()
  await expect(page.getByRole('heading', { name: '实时总览', exact: true })).toBeVisible()
  await shot(page, 'console-overview.png')
})

test('退出登录没有 CSRF 时会话仍在，按钮退出后回到登录页', async ({ page }) => {
  await login(page)
  const denied = await page.evaluate(async () => {
    const response = await fetch('/api/session', { method: 'DELETE' })
    return response.status
  })
  expect(denied).toBe(403)
  await expect(page.getByRole('heading', { name: '实时总览', exact: true })).toBeVisible()
  await page.getByRole('button', { name: '退出登录' }).click()
  await expect(page.getByRole('heading', { name: '连接你的主机' })).toBeVisible()
  const after = await page.evaluate(async () => (await fetch('/api/session')).status)
  expect(after).toBe(401)
})
