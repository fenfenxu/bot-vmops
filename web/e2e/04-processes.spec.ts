import { spawn } from 'node:child_process'
import fs from 'node:fs'
import path from 'node:path'
import { expect, test } from '@playwright/test'
import { csrfToken, login, serverInfo } from './support'

test('进程列表展开线程，并且只向本测试拉起的子进程发送 TERM', async ({ page }) => {
  const info = serverInfo()
  const name = `e2esig${process.pid.toString(16).slice(-4)}`
  const executable = path.join(info.procs, name)
  fs.linkSync(info.sleeper, executable)
  const child = spawn(executable, [], { stdio: 'ignore' })
  try {
    // spawn() returns after fork; comm stays "node" until exec finishes.
    await expect.poll(() => {
      try {
        return fs.readFileSync(`/proc/${child.pid}/comm`, 'utf8').trim()
      } catch {
        return ''
      }
    }, { timeout: 5_000 }).toBe(name)
    await login(page)
    await page.getByRole('navigation', { name: '主导航' }).getByRole('button', { name: '进程监控' }).click()
    const search = page.locator('form.search-box')
    await search.getByLabel('搜索进程').fill(name)
    await search.getByRole('button', { name: '搜索' }).click()
    const row = page.locator('tr[data-process-pid]').filter({ hasText: name })
    await expect(row).toBeVisible({ timeout: 20_000 })
    const pid = Number(await row.getAttribute('data-process-pid'))
    expect(pid).toBe(child.pid)
    await row.getByRole('button', { name: '展开线程' }).click()
    const threads = page.getByRole('region', { name: `进程 ${pid} 的线程` })
    await expect(threads.getByText('主线程')).toBeVisible()
    await expect(threads.getByText('可执行文件')).toBeVisible()
    await expect(threads.locator('code').first()).toContainText(name)

    const identity = await page.evaluate(async (target) => {
      const response = await fetch(`/api/processes/${target}`)
      const body = await response.json()
      return { status: response.status, start: body.data?.process?.start_time_unix_seconds as number, pid: body.data?.process?.pid as number }
    }, pid)
    expect(identity.status).toBe(200)
    expect(identity.pid).toBe(child.pid)
    expect(identity.start).toBeGreaterThan(0)

    const denied = await page.evaluate(async ({ target, start }) => {
      const response = await fetch(`/api/processes/${target}/signal`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json' },
        body: JSON.stringify({ start_time_unix_seconds: start, signal: 'TERM' }),
      })
      return response.status
    }, { target: pid, start: identity.start })
    expect(denied).toBe(403)
    await expect(row).toBeVisible()

    const csrf = await csrfToken(page)
    const allowed = await page.evaluate(async ({ target, start, token }) => {
      const response = await fetch(`/api/processes/${target}/signal`, {
        method: 'POST',
        headers: { 'Content-Type': 'application/json', 'X-CSRF-Token': token },
        body: JSON.stringify({ start_time_unix_seconds: start, signal: 'TERM' }),
      })
      return response.status
    }, { target: pid, start: identity.start, token: csrf })
    expect(allowed).toBe(200)
    await expect(page.locator(`tr[data-process-pid="${pid}"]`)).toHaveCount(0, { timeout: 20_000 })

    await page.getByRole('navigation', { name: '主导航' }).getByRole('button', { name: '操作审计' }).click()
    await page.getByLabel('按操作筛选').selectOption({ label: '进程信号' })
    await page.getByRole('button', { name: '查询' }).click()
    await expect(page.locator('table.audit-table')).toContainText('已授权')
    await expect(page.locator('table.audit-table')).toContainText('进程信号')
  } finally {
    if (child.exitCode === null) {
      try { child.kill('SIGKILL') } catch { /* the signal API already ended it */ }
    }
  }
})
