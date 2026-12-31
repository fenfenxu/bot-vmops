import { existsSync } from 'node:fs'
import path from 'node:path'
import { fileURLToPath } from 'node:url'
import { describe, expect, it } from 'vitest'
import { chromium } from 'playwright'

const chrome = ['/opt/google/chrome/chrome', '/usr/bin/google-chrome', '/usr/bin/google-chrome-stable'].find(candidate => existsSync(candidate))
const runtimeDir = path.dirname(fileURLToPath(import.meta.url))
const runtimePath = path.join(runtimeDir, 'mediaPreviewRuntime.js')
const videojsPath = path.resolve(runtimeDir, '../../src/vendor/videojs-html-10.3.0/videojs-html.js')

describe.skipIf(!chrome)('media preview error recovery', () => {
  it('uses audio wording, drops a stale play rejection, and keeps a real decode error', async () => {
    const browser = await chromium.launch({
      executablePath: chrome,
      headless: true,
      args: ['--mute-audio', '--autoplay-policy=no-user-gesture-required'],
    })
    const page = await browser.newPage({ viewport: { width: 900, height: 700 } })
    await page.addInitScript(() => {
      const proto = HTMLMediaElement.prototype
      Object.defineProperty(proto, 'error', {
        configurable: true,
        get() { return (this as HTMLMediaElement & { __err?: { code: number } | null }).__err || null },
      })
      Object.defineProperty(proto, 'src', {
        configurable: true,
        get() { return (this as HTMLMediaElement & { __src?: string }).__src || '' },
        set(value: string) { (this as HTMLMediaElement & { __src?: string }).__src = String(value) },
      })
      let mode = 'reject'
      let rejectLate: ((error: Error) => void) | null = null
      proto.play = function play(this: HTMLMediaElement) {
        if (mode === 'reject') return Promise.reject(Object.assign(new Error('refused'), { name: 'NotSupportedError' }))
        if (mode === 'late') {
          return new Promise((_resolve, reject) => { rejectLate = reject })
        }
        if (mode === 'decode') {
          ;(this as HTMLMediaElement & { __err?: { code: number } }).__err = { code: 3 }
          this.dispatchEvent(new Event('error'))
          return Promise.reject(Object.assign(new Error('decode'), { name: 'NotSupportedError' }))
        }
        ;(this as HTMLMediaElement & { __paused?: boolean }).__paused = false
        queueMicrotask(() => {
          this.dispatchEvent(new Event('play'))
          this.dispatchEvent(new Event('playing'))
        })
        return Promise.resolve()
      }
      proto.pause = function pause(this: HTMLMediaElement) {
        ;(this as HTMLMediaElement & { __paused?: boolean }).__paused = true
        this.dispatchEvent(new Event('pause'))
      }
      const paused = Object.getOwnPropertyDescriptor(proto, 'paused')
      Object.defineProperty(proto, 'paused', {
        configurable: true,
        get() { return (this as HTMLMediaElement & { __paused?: boolean }).__paused !== false && (paused?.get ? paused.get.call(this) : true) },
      })
      ;(window as unknown as { __setPlayMode: (next: string) => void }).__setPlayMode = (next) => { mode = next }
      ;(window as unknown as { __rejectLate: () => void }).__rejectLate = () => {
        const error = Object.assign(new Error('late'), { name: 'AbortError' })
        rejectLate?.(error)
      }
    })
    await page.goto('about:blank')
    await page.addScriptTag({ path: videojsPath })
    await page.addScriptTag({ path: runtimePath })
    await page.evaluate(() => {
      const host = document.createElement('div')
      host.id = 'host'
      host.style.cssText = 'display:flex;height:640px'
      document.body.appendChild(host)
      ;(window as unknown as { VmopsMediaPreview: { mountMediaPlayer: (host: HTMLElement, options: { url: string, kind: string, fileName: string }) => void } }).VmopsMediaPreview.mountMediaPlayer(host, {
        url: 'https://example.invalid/clip.mp3',
        kind: 'audio',
        fileName: 'clip.mp3',
      })
    })

    await page.evaluate(() => (window as unknown as { __setPlayMode: (next: string) => void }).__setPlayMode('reject'))
    await expect.poll(() => page.locator('#host media-play-button').count()).toBeGreaterThan(0)
    await page.locator('#host media-play-button').first().click()
    await expect.poll(() => page.locator('[data-role=status]').textContent()).toContain('无法开始播放')

    await page.evaluate(() => (window as unknown as { __setPlayMode: (next: string) => void }).__setPlayMode('ok'))
    await page.locator('#host media-play-button').first().click()
    await expect.poll(() => page.locator('[data-role=status]').getAttribute('hidden')).not.toBeNull()

    await page.evaluate(() => {
      const media = document.querySelector('audio') as HTMLMediaElement & { __paused?: boolean }
      media.__paused = true
      media.dispatchEvent(new Event('pause'))
      ;(window as unknown as { __setPlayMode: (next: string) => void }).__setPlayMode('late')
    })
    await page.locator('#host media-play-button').first().click()
    await page.evaluate(() => {
      const media = document.querySelector('audio') as HTMLMediaElement & { __paused?: boolean }
      media.__paused = true
      media.dispatchEvent(new Event('pause'))
      ;(window as unknown as { __setPlayMode: (next: string) => void }).__setPlayMode('ok')
    })
    await page.locator('#host media-play-button').first().click()
    await expect.poll(() => page.locator('[data-role=status]').getAttribute('hidden')).not.toBeNull()
    await page.evaluate(() => (window as unknown as { __rejectLate: () => void }).__rejectLate())
    await page.waitForTimeout(50)
    expect(await page.locator('[data-role=status]').getAttribute('hidden')).not.toBeNull()

    await page.evaluate(() => {
      const media = document.querySelector('audio') as HTMLMediaElement & { __paused?: boolean, __err?: { code: number } }
      media.__paused = true
      media.dispatchEvent(new Event('pause'))
      Object.defineProperty(media, 'error', { configurable: true, get() { return this.__err || null } })
      Object.defineProperty(media, 'readyState', { configurable: true, get() { return 4 } })
      ;(window as unknown as { __setPlayMode: (next: string) => void }).__setPlayMode('decode')
    })
    await page.locator('#host media-play-button').first().click()
    await expect.poll(() => page.locator('[data-role=status]').textContent()).toContain('音频解码失败')
    expect(await page.locator('[data-role=status]').textContent()).not.toContain('视频')
    await page.evaluate(() => {
      const media = document.querySelector('audio') as HTMLMediaElement & { __paused?: boolean }
      media.__paused = false
      media.dispatchEvent(new Event('playing'))
    })
    await expect.poll(() => page.locator('[data-role=status]').textContent()).toContain('音频解码失败')

    await page.evaluate(() => {
      document.getElementById('host')!.replaceChildren()
      const host = document.createElement('div')
      host.id = 'video-host'
      host.style.cssText = 'display:flex;height:420px'
      document.body.appendChild(host)
      ;(window as unknown as { VmopsMediaPreview: { mountMediaPlayer: (host: HTMLElement, options: { url: string, kind: string, fileName: string }) => void } }).VmopsMediaPreview.mountMediaPlayer(host, {
        url: 'https://example.invalid/clip.mp4',
        kind: 'video',
        fileName: '成片.mp4',
      })
    })
    const videoText = await page.locator('#video-host video').evaluate(node => node.textContent || '')
    expect(videoText).not.toContain('不支持播放')
    await page.evaluate(() => {
      const media = document.querySelector('#video-host video') as HTMLMediaElement & { __err?: { code: number } }
      Object.defineProperty(media, 'error', { configurable: true, get() { return this.__err || null } })
      media.__err = { code: 2 }
      media.dispatchEvent(new Event('error'))
    })
    await expect.poll(() => page.locator('#video-host [data-role=status]').textContent()).toContain('视频读取失败')

    await browser.close()
  }, 20000)
})
