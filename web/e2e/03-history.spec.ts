import { expect, test } from '@playwright/test'
import { login } from './support'

test('历史监控加载已记录的样本和曲线', async ({ page }) => {
  await login(page)
  await page.getByRole('navigation', { name: '主导航' }).getByRole('button', { name: '历史监控' }).click()
  await expect(page.getByRole('heading', { name: '历史趋势', exact: true })).toBeVisible()
  await expect(page.getByRole('button', { name: '1 小时' })).toHaveAttribute('aria-pressed', 'true')
  await expect(page.locator('.history-caption')).toContainText(/[1-9]\d* 个记录样本/, { timeout: 35_000 })
  await expect(page.getByRole('img', { name: /历史曲线/ }).first()).toBeVisible()
})
