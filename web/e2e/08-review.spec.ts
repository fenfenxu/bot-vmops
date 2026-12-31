import fs from 'node:fs'
import path from 'node:path'
import { expect, test } from '@playwright/test'
import { csrfToken, login, serverInfo, shot } from './support'

test('审阅包经管理接口登记后可匿名预览，失效令牌和撤销都会进入失效页', async ({ page, browser }) => {
  const info = serverInfo()
  const story = fs.statSync(path.join(info.packDir, 'story.md'))
  const source = fs.statSync(path.join(info.fixtureSource, 'story.md'))
  expect(story.ino).toBe(source.ino)
  expect(story.nlink).toBeGreaterThanOrEqual(2)

  await login(page)
  const csrf = await csrfToken(page)
  const registered = await page.evaluate(async ({ directory, token }) => {
    const response = await fetch('/api/admin/packs', {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', 'X-CSRF-Token': token },
      body: JSON.stringify({ title: 'E2E 审阅包', creator: 'e2e', path: directory }),
    })
    const body = await response.json()
    return { status: response.status, id: body.data?.pack_id as string, error: body.error?.message as string | undefined }
  }, { directory: info.packDir, token: csrf })
  expect(registered.status, registered.error).toBe(200)
  const minted = await page.evaluate(async ({ id, token }) => {
    const response = await fetch(`/api/admin/packs/${id}/preview`, {
      method: 'POST',
      headers: { 'Content-Type': 'application/json', 'X-CSRF-Token': token },
      body: JSON.stringify({ ttl_hours: 24 }),
    })
    const body = await response.json()
    return { status: response.status, url: body.data?.pack_url as string, error: body.error?.message as string | undefined }
  }, { id: registered.id, token: csrf })
  expect(minted.status, minted.error).toBe(200)
  expect(minted.url).toContain(`/review/packs/${registered.id}/`)

  await page.getByRole('navigation', { name: '主导航' }).getByRole('button', { name: '审阅包' }).click()
  const row = page.locator('table.review-table').getByRole('row', { name: 'E2E 审阅包' })
  await expect(row).toContainText('有效')

  const anon = await browser.newContext({ locale: 'zh-CN' })
  const review = await anon.newPage()
  try {
    const ranged = review.waitForResponse(response =>
      response.status() === 206 && (response.request().headers().range ?? '').startsWith('bytes='))
    await review.goto(minted.url)
    await expect(review.locator('video-player')).toBeVisible()
    expect((await ranged).status()).toBe(206)
    await expect(review.getByRole('button', { name: /pixel\.png/ })).toBeVisible()
    await review.getByRole('button', { name: /story\.md/ }).click()
    await expect(review.getByRole('heading', { name: '审阅标题' })).toBeVisible()
    await expect(review.getByText('E2E 审阅正文')).toBeVisible()
    await shot(review, 'review-pack.png')

    const invalid = new URL(minted.url)
    invalid.pathname = invalid.pathname.replace(/[0-9a-f]{64}/i, 'ab'.repeat(32))
    await review.goto(invalid.toString())
    await expect(review.getByText('链接无效或已失效')).toBeVisible()
  } finally {
    await anon.close()
  }

  await row.getByRole('button', { name: '撤销' }).click()
  const confirm = page.getByRole('dialog', { name: '撤销访问' })
  await confirm.getByRole('button', { name: '确认撤销' }).click()
  await expect(page.getByRole('status')).toContainText('已撤销访问')
  const revoked = await page.request.get(minted.url)
  expect(revoked.status()).toBe(404)
  expect(await revoked.text()).toContain('链接无效或已失效')
})
