import { expect, test } from '@playwright/test'
import { csrfToken, login, serverInfo, shot } from './support'

test('控制台可以切换浅色和深色，窄屏下控制台与审阅页仍可操作', async ({ page, browser }) => {
  const info = serverInfo()
  await login(page)
  await page.getByRole('button', { name: '主题' }).click()
  await page.getByRole('button', { name: '深色', exact: true }).click()
  await expect(page.locator('html')).toHaveAttribute('data-theme', 'dark')
  await page.getByRole('button', { name: '主题' }).click()
  await page.getByRole('button', { name: '浅色', exact: true }).click()
  await expect(page.locator('html')).toHaveAttribute('data-theme', 'light')

  await page.setViewportSize({ width: 375, height: 812 })
  await expect(page.getByRole('heading', { name: '实时总览', exact: true })).toBeVisible()
  await expect(page.getByRole('navigation', { name: '主导航' }).getByRole('button', { name: '文件管理' })).toBeVisible()
  await shot(page, 'console-narrow.png')

  const csrf = await csrfToken(page)
  const minted = await page.evaluate(async ({ directory, token }) => {
    const created = await fetch('/api/admin/packs', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', 'X-CSRF-Token': token },
      body: JSON.stringify({ title: '窄屏审阅', creator: 'e2e', path: directory }),
    })
    const pack = await created.json()
    if (!created.ok) throw new Error(pack.error?.message || `register ${created.status}`)
    const preview = await fetch(`/api/admin/packs/${pack.data.pack_id}/preview`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', 'X-CSRF-Token': token },
      body: JSON.stringify({ ttl_hours: 24 }),
    })
    const body = await preview.json()
    if (!preview.ok) throw new Error(body.error?.message || `preview ${preview.status}`)
    return body.data.pack_url as string
  }, { directory: info.narrowDir, token: csrf })

  const anon = await browser.newContext({ locale: 'zh-CN', viewport: { width: 375, height: 812 } })
  const review = await anon.newPage()
  try {
    await review.goto(minted)
    await review.getByRole('button', { name: '主题' }).click()
    await review.getByRole('button', { name: '深色', exact: true }).click()
    await expect(review.locator('html')).toHaveAttribute('data-theme', 'dark')
    await review.getByRole('button', { name: '打开文件列表' }).click()
    await expect(review.getByRole('button', { name: /story\.md/ })).toBeVisible()
    await shot(review, 'review-narrow.png')
  } finally {
    await anon.close()
  }
})
