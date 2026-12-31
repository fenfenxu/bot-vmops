import { expect, test } from '@playwright/test'
import { login, shot } from './support'

test('文本、Markdown、图片、音频和视频可以预览，媒体请求返回 206', async ({ page }) => {
  await login(page)
  await page.getByRole('navigation', { name: '主导航' }).getByRole('button', { name: '文件管理' }).click()
  await page.getByRole('button', { name: 'fixtures', exact: true }).click()

  await page.getByRole('button', { name: 'readme.md', exact: true }).click()
  const editor = page.getByRole('dialog', { name: '文本编辑器' })
  await expect(editor).toContainText('预览标题')
  await editor.getByRole('button', { name: '渲染预览' }).click()
  const frame = editor.frameLocator('iframe.rendered-text-preview')
  await expect(frame.getByRole('heading', { name: '预览标题' })).toBeVisible()
  await expect(frame.getByText('渲染后的 Markdown')).toBeVisible()
  await editor.getByRole('button', { name: '关闭（Esc）' }).click()

  await page.getByRole('button', { name: 'pixel.png', exact: true }).click()
  const image = page.getByRole('dialog', { name: '文件预览' })
  await expect(image.locator('img')).toBeVisible()
  await expect.poll(async () => image.locator('img').evaluate(element => (element as HTMLImageElement).naturalWidth)).toBeGreaterThan(0)
  await image.getByRole('button', { name: '关闭（Esc）' }).click()

  await page.getByRole('button', { name: 'tone.wav', exact: true }).click()
  const audio = page.getByRole('dialog', { name: '文件预览' })
  await expect(audio.locator('audio-player')).toBeVisible()
  await audio.getByRole('button', { name: '关闭（Esc）' }).click()

  const ranged = page.waitForResponse(response =>
    response.url().includes('/api/files/preview')
    && response.status() === 206
    && (response.request().headers().range ?? '').startsWith('bytes='))
  await page.getByRole('button', { name: 'clip.mp4', exact: true }).click()
  const video = page.getByRole('dialog', { name: '文件预览' })
  await expect(video.locator('video-player')).toBeVisible()
  expect((await ranged).status()).toBe(206)
  await shot(page, 'preview-video.png')
})
