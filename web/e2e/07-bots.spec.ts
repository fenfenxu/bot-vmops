import fs from 'node:fs'
import path from 'node:path'
import { expect, test } from '@playwright/test'
import { login, serverInfo } from './support'

test('Bot 列表、详情、日志和诊断使用夹具注册表渲染', async ({ page }) => {
  const info = serverInfo()
  const stamp = new Date().toISOString()
  fs.writeFileSync(path.join(info.logRoot, 'app.log'), `${stamp} e2e-fixture-log\n`)
  await login(page)
  await page.getByRole('navigation', { name: '主导航' }).getByRole('button', { name: 'Bot 概览' }).click()
  const card = page.locator('article[data-bot-id="e2e-fixture"]')
  await expect(card.getByRole('heading', { name: 'E2E Fixture Bot' })).toBeVisible()
  await expect(card).toContainText(`进程名 ${info.botName}`)
  await card.getByRole('link', { name: '查看详情' }).click()
  await expect(page.getByRole('heading', { name: '资源曲线', exact: true })).toBeVisible()
  await expect(page.getByRole('img', { name: /Bot CPU/ })).toBeVisible()
  await expect(page.getByRole('heading', { name: '有限日志', exact: true })).toBeVisible()
  await expect(page.getByRole('heading', { name: '诊断证据', exact: true })).toBeVisible()
  await page.getByLabel('Bot 日志相对路径').fill('app.log')
  await page.getByRole('button', { name: '读取日志' }).click()
  await expect(page.getByRole('list', { name: 'Bot 日志内容' })).toContainText('e2e-fixture-log')
  await expect(page.getByText(/服务未返回诊断发现|分析于/)).toBeVisible()
})
