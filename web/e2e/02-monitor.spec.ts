import { expect, test } from '@playwright/test'
import { login, shot } from './support'

test('实时总览显示 CPU、内存、磁盘，并且实时连接已建立', async ({ page }) => {
  await login(page)
  await expect(page.getByText('实时连接').first()).toBeVisible()
  const cpu = page.locator('.live-panel').filter({ has: page.getByRole('heading', { name: 'CPU 用量', exact: true }) })
  const memory = page.locator('.live-panel').filter({ has: page.getByRole('heading', { name: '内存用量', exact: true }) })
  const diskIo = page.locator('.live-panel').filter({ has: page.getByRole('heading', { name: '磁盘 I/O', exact: true }) })
  await expect(cpu.locator('.live-reading strong').first()).toHaveText(/%/)
  await expect(memory.locator('.live-reading strong').first()).toHaveText(/\d/)
  await expect(page.getByRole('heading', { name: '磁盘空间', exact: true })).toBeVisible()
  await expect(page.locator('.disk-item').first()).toContainText(/\d/)
  await expect(diskIo.locator('.live-reading strong').first()).toHaveText(/\d/, { timeout: 25_000 })
  await expect(page.getByRole('img', { name: /CPU 用量曲线，[1-9]/ })).toBeVisible()
  await expect(page.locator('.live-chart')).toHaveCount(6)
  await shot(page, 'live-metrics.png')
})
