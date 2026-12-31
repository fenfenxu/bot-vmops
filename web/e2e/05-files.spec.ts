import fs from 'node:fs'
import path from 'node:path'
import { expect, test } from '@playwright/test'
import { login, serverInfo, shot } from './support'

test('文件管理可以进入子目录并完成新建、编辑、重命名、上传、下载和删除', async ({ page }) => {
  const info = serverInfo()
  await login(page)
  await page.getByRole('navigation', { name: '主导航' }).getByRole('button', { name: '文件管理' }).click()
  await expect(page.getByRole('heading', { name: '文件管理', exact: true })).toBeVisible()
  await page.getByRole('button', { name: 'e2e-work', exact: true }).click()
  await page.getByRole('button', { name: 'child', exact: true }).click()
  await expect(page.getByRole('button', { name: 'marker.txt', exact: true })).toBeVisible()
  await page.getByRole('button', { name: '返回上级目录' }).click()
  await expect(page.getByRole('button', { name: 'child', exact: true })).toBeVisible()

  await page.getByRole('button', { name: '新建目录' }).click()
  const mkdir = page.getByRole('dialog', { name: '新建目录' })
  await mkdir.getByLabel('名称').fill('made')
  await mkdir.getByRole('button', { name: '确认' }).click()
  await expect(page.getByRole('status')).toContainText('操作已完成')
  await expect(page.getByRole('button', { name: 'made', exact: true })).toBeVisible()

  await page.getByRole('button', { name: '新建文件' }).click()
  const create = page.getByRole('dialog', { name: '新建文件' })
  await create.getByLabel('名称').fill('note.txt')
  await create.getByRole('button', { name: '确认' }).click()
  await expect(page.getByRole('button', { name: 'note.txt', exact: true })).toBeVisible()
  await page.getByRole('button', { name: 'note.txt', exact: true }).click()
  const editor = page.getByRole('dialog', { name: '文本编辑器' })
  await editor.locator('.cm-content').click()
  await page.keyboard.type('saved from the browser')
  await editor.getByRole('button', { name: '保存修改' }).click()
  await expect(page.getByRole('status')).toContainText('文件已保存')
  await editor.getByRole('button', { name: '关闭（Esc）' }).click()

  await page.getByRole('button', { name: '移动或重命名 note.txt' }).click()
  const move = page.getByRole('dialog', { name: '移动或重命名' })
  await move.getByLabel('目标路径（相对于授权目录）').fill('e2e-work/renamed.txt')
  await move.getByRole('button', { name: '确认' }).click()
  await expect(page.getByRole('button', { name: 'renamed.txt', exact: true })).toBeVisible()
  expect(fs.readFileSync(path.join(info.fileRoot, 'e2e-work', 'renamed.txt'), 'utf8')).toBe('saved from the browser')

  await page.locator('input[type="file"]').setInputFiles({
    name: 'uploaded.txt',
    mimeType: 'text/plain',
    buffer: Buffer.from('uploaded from e2e'),
  })
  await expect(page.getByRole('status')).toContainText('已上传 uploaded.txt')
  await expect(page.getByRole('button', { name: 'uploaded.txt', exact: true })).toBeVisible()

  const downloadPromise = page.waitForEvent('download')
  await page.getByRole('link', { name: '下载 renamed.txt' }).click()
  const download = await downloadPromise
  expect(fs.readFileSync(await download.path(), 'utf8')).toBe('saved from the browser')

  await page.getByRole('button', { name: '删除 renamed.txt' }).click()
  const remove = page.getByRole('dialog', { name: '确认删除' })
  await remove.getByRole('button', { name: '确认删除' }).click()
  await expect(page.getByRole('button', { name: 'renamed.txt', exact: true })).toHaveCount(0)
  await shot(page, 'files.png')
})

test('越界路径被拒绝，授权目录外不会出现新文件', async ({ page }) => {
  const info = serverInfo()
  await login(page)
  await page.getByRole('navigation', { name: '主导航' }).getByRole('button', { name: '文件管理' }).click()
  await page.getByRole('button', { name: 'e2e-work', exact: true }).click()
  await page.getByRole('button', { name: '新建目录' }).click()
  const dialog = page.getByRole('dialog', { name: '新建目录' })
  await dialog.getByLabel('名称').fill('../outside')
  await dialog.getByRole('button', { name: '确认' }).click()
  await expect(dialog.getByRole('alert')).toContainText('仅允许授权目录内的相对路径')
  await dialog.getByRole('button', { name: '取消' }).click()

  await page.getByRole('button', { name: '移动或重命名 child' }).click()
  const move = page.getByRole('dialog', { name: '移动或重命名' })
  await move.getByLabel('目标路径（相对于授权目录）').fill('../escaped')
  await move.getByRole('button', { name: '确认' }).click()
  await expect(move.getByRole('alert')).toContainText('仅允许授权目录内的相对路径')
  expect(fs.existsSync(path.join(info.fileRoot, '..', 'outside'))).toBe(false)
  await expect(page.getByRole('button', { name: 'child', exact: true })).toBeVisible()
})
