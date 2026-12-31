import { execFileSync } from 'node:child_process'
import { existsSync } from 'node:fs'
import { createServer } from 'node:http'
import { createReadStream, readFileSync, statSync } from 'node:fs'
import path from 'node:path'
import { fileURLToPath } from 'node:url'
import { describe, expect, it } from 'vitest'
import { chromium } from 'playwright'

const chrome = ['/opt/google/chrome/chrome', '/usr/bin/google-chrome', '/usr/bin/google-chrome-stable'].find(candidate => existsSync(candidate))
const runtimeDir = path.dirname(fileURLToPath(import.meta.url))
const runtimePath = path.join(runtimeDir, 'mediaPreviewRuntime.js')
const videojsPath = path.resolve(runtimeDir, '../../src/vendor/videojs-html-10.3.0/videojs-html.js')

describe.skipIf(!chrome)('video controls and unsupported proof', () => {
  it('uses the stock skin and does not warn when a frame exists', async () => {
    const browser = await chromium.launch({
      executablePath: chrome,
      headless: true,
      args: ['--mute-audio', '--autoplay-policy=no-user-gesture-required'],
    })
    const page = await browser.newPage({
      viewport: { width: 844, height: 390 },
      hasTouch: true,
      isMobile: true,
    })
    await page.addInitScript(() => {
      const proto = HTMLMediaElement.prototype
      Object.defineProperty(HTMLVideoElement.prototype, 'videoWidth', { configurable: true, get() { return 1280 } })
      Object.defineProperty(HTMLVideoElement.prototype, 'videoHeight', { configurable: true, get() { return 720 } })
      Object.defineProperty(proto, 'error', {
        configurable: true,
        get() { return (this as HTMLMediaElement & { __err?: { code: number } | null }).__err || null },
      })
      Object.defineProperty(proto, 'src', {
        configurable: true,
        get() { return (this as HTMLMediaElement & { __src?: string }).__src || '' },
        set(value: string) { (this as HTMLMediaElement & { __src?: string }).__src = String(value) },
      })
      Object.defineProperty(proto, 'readyState', {
        configurable: true,
        get() { return (this as HTMLMediaElement & { __ready?: number }).__ready || 0 },
      })
      Object.defineProperty(proto, 'currentTime', {
        configurable: true,
        get() { return (this as HTMLMediaElement & { __time?: number }).__time || 0 },
        set(value: number) { (this as HTMLMediaElement & { __time?: number }).__time = value },
      })
      proto.play = function play(this: HTMLMediaElement) {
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
    })
    await page.goto('about:blank')
    await page.addScriptTag({ path: videojsPath })
    await page.addScriptTag({ path: runtimePath })
    await page.evaluate(() => {
      const host = document.createElement('div')
      host.id = 'host'
      host.style.cssText = 'display:flex;width:624px;height:390px'
      document.body.appendChild(host)
      document.documentElement.setAttribute('data-theme', 'dark')
      ;(window as unknown as { VmopsMediaPreview: { mountMediaPlayer: (host: HTMLElement, options: { url: string, kind: string, fileName: string, videoIdleMs: number }) => void } }).VmopsMediaPreview.mountMediaPlayer(host, {
        url: 'https://example.invalid/成片.mp4',
        kind: 'video',
        fileName: '成片.mp4',
        videoIdleMs: 80,
      })
    })

    const videoText = await page.locator('#host video').evaluate(node => node.textContent || '')
    expect(videoText).not.toContain('不支持播放')
    await page.evaluate(() => {
      const media = document.querySelector('#host video') as HTMLMediaElement & { __err?: { code: number } | null, __ready?: number }
      media.__ready = 0
      media.__err = { code: 4 }
      media.dispatchEvent(new Event('error'))
    })
    await expect.poll(() => page.locator('#host [data-role=status]').textContent()).toContain('不支持播放')

    await page.evaluate(() => {
      const media = document.querySelector('#host video') as HTMLMediaElement & { __ready?: number }
      media.__ready = 2
      media.dispatchEvent(new Event('loadeddata'))
    })
    await expect.poll(() => page.locator('#host [data-role=status]').getAttribute('hidden')).not.toBeNull()
    expect(await page.locator('#host [data-role=status]').textContent()).not.toContain('不支持播放')
    expect(await page.locator('#host video').evaluate(node => node.textContent || '')).not.toContain('不支持播放')

    expect(await page.locator('#host .media-controls, #host .media-jump, #host .media-rate-chip').count()).toBe(0)
    await expect.poll(() => page.locator('#host video-skin').count()).toBe(1)
    await expect.poll(() => page.locator('#host media-play-button').count()).toBeGreaterThan(0)
    const shifted = await page.evaluate(() => {
      const media = document.querySelector('#host video') as HTMLMediaElement
      media.currentTime = 20
      document.querySelector('#host video-player')!.dispatchEvent(new KeyboardEvent('keydown', { key: 'ArrowLeft', shiftKey: true, bubbles: true, cancelable: true }))
      return media.currentTime
    })
    expect(shifted).toBe(5)

    const seek = await page.locator('#host media-seek-button').evaluateAll(nodes => nodes.map(node => ({
      seconds: (node as HTMLElement & { seconds?: number }).seconds,
      box: node.getBoundingClientRect().width,
      hidden: getComputedStyle(node).display === 'none',
    })))
    expect(seek.map(item => item.seconds).sort((a, b) => (a ?? 0) - (b ?? 0))).toEqual([-15, 15])
    expect(seek.every(item => item.box > 8 && !item.hidden)).toBe(true)
    const seekRow = await page.evaluate(() => {
      const shadow = document.querySelector('#host video-skin')!.shadowRoot!
      const buttons = Array.from(shadow.querySelectorAll('.vmops-video-seek'))
      const slider = shadow.querySelector('media-time-slider')!
      const primary = shadow.querySelector('.video-controls-primary')
      const sliderBox = slider.getBoundingClientRect()
      const boxes = buttons.map(node => node.getBoundingClientRect())
      const pairMid = (boxes[0].left + boxes[1].right) / 2
      const sliderMid = sliderBox.left + sliderBox.width / 2
      return {
        above: boxes.every(box => box.bottom <= sliderBox.top + 4),
        centered: Math.abs(pairMid - sliderMid) < 48,
        inSeekRow: buttons.every(node => node.parentElement?.classList.contains('vmops-video-seek-row')),
        primaryIsPlayCluster: !primary || !primary.querySelector(':scope > .vmops-video-seek'),
      }
    })
    expect(seekRow.above).toBe(true)
    expect(seekRow.centered).toBe(true)
    expect(seekRow.inSeekRow).toBe(true)

    const boosted = await page.evaluate(async () => {
      const video = document.querySelector('#host video') as HTMLMediaElement
      video.playbackRate = 1
      const skin = document.querySelector('#host video-skin')!
      const container = skin.shadowRoot!.querySelector('media-container')!
      container.dispatchEvent(new PointerEvent('pointerdown', { bubbles: true, pointerId: 1, pointerType: 'touch', clientX: 40, clientY: 40 }))
      await new Promise(resolve => setTimeout(resolve, 400))
      const during = video.playbackRate
      const label = (document.querySelector('#host .vmops-boost') as HTMLElement).textContent
      container.dispatchEvent(new PointerEvent('pointerup', { bubbles: true, pointerId: 1, pointerType: 'touch', clientX: 40, clientY: 40 }))
      return { during, label, after: video.playbackRate }
    })
    expect(boosted.during).toBe(2)
    expect(boosted.label).toBe('2×')
    expect(boosted.after).toBe(1)

    await browser.close()
  }, 20000)

  it('keeps audio seek buttons visible on a narrow bar', async () => {
    const browser = await chromium.launch({
      executablePath: chrome,
      headless: true,
      args: ['--mute-audio'],
    })
    const page = await browser.newPage({ viewport: { width: 360, height: 640 } })
    await page.goto('about:blank')
    await page.addScriptTag({ path: videojsPath })
    await page.addScriptTag({ path: runtimePath })
    await page.evaluate(() => {
      const host = document.createElement('div')
      host.id = 'host'
      host.style.cssText = 'display:flex;width:320px;height:520px'
      document.body.appendChild(host)
      ;(window as unknown as { VmopsMediaPreview: { mountMediaPlayer: (host: HTMLElement, options: { url: string, kind: string, fileName: string }) => void } }).VmopsMediaPreview.mountMediaPlayer(host, {
        url: 'https://example.invalid/tone.mp3',
        kind: 'audio',
        fileName: 'tone.mp3',
      })
    })
    await expect.poll(() => page.locator('#host media-seek-button').count()).toBe(2)
    const boxes = await page.locator('#host media-seek-button').evaluateAll(nodes => nodes.map(node => {
      const style = getComputedStyle(node)
      const box = node.getBoundingClientRect()
      return { display: style.display, width: box.width, height: box.height, text: node.textContent || '' }
    }))
    expect(boxes).toHaveLength(2)
    for (const box of boxes) {
      expect(box.display).not.toBe('none')
      expect(box.width).toBeGreaterThan(8)
      expect(box.height).toBeGreaterThan(8)
    }
    expect(boxes.some(box => box.text.includes('10'))).toBe(true)
    await expect.poll(() => page.evaluate(() => !!document.querySelector('#host audio-skin')?.shadowRoot?.querySelector('.vmops-audio-seek-row'))).toBe(true)
    const nearSlider = await page.evaluate(() => {
      const shadow = document.querySelector('#host audio-skin')!.shadowRoot!
      const buttons = Array.from(shadow.querySelectorAll('.audio-seek-button'))
      const slider = shadow.querySelector('media-time-slider')!
      const sliderBox = slider.getBoundingClientRect()
      return buttons.every(node => {
        const box = node.getBoundingClientRect()
        const above = box.bottom <= sliderBox.top + 8
        const beside = Math.abs(box.top - sliderBox.top) < 28
        return above || beside
      })
    })
    expect(nearSlider).toBe(true)
    await browser.close()
  }, 20000)

  it('fits a portrait frame in the phone stage and keeps landscape at its own ratio', async () => {
    const ffmpeg = ['/usr/bin/ffmpeg'].find(candidate => existsSync(candidate))
    if (!ffmpeg) return
    const portrait = path.join('/tmp', 'vmops-layout-portrait.mp4')
    const landscape = path.join('/tmp', 'vmops-layout-landscape.mp4')
    execFileSync(ffmpeg, ['-y', '-f', 'lavfi', '-i', 'color=c=0x1a3a4a:s=1080x1920:d=1', '-pix_fmt', 'yuv420p', '-an', portrait], { stdio: 'ignore' })
    execFileSync(ffmpeg, ['-y', '-f', 'lavfi', '-i', 'color=c=0x2a2418:s=1280x720:d=1', '-pix_fmt', 'yuv420p', '-an', landscape], { stdio: 'ignore' })
    const viewer = readFileSync(path.resolve(runtimeDir, '../../src/review_viewer.html'), 'utf8')
    const style = viewer.match(/<style>([\s\S]*?)<\/style>/)?.[1] || ''
    expect(style).not.toMatch(/\.player-mount\s*\{[^}]*72dvh/)
    expect(style).toContain('100svh')
    const shell = `<!doctype html><html><head><meta name="viewport" content="width=device-width, initial-scale=1"><style>${style}</style></head><body>
<div class="app"><div class="body"><main class="stage">
<div class="pathbar"><button class="drawer-toggle" style="display:inline-flex">文件</button><div class="crumbs"><b>风景+钢琴 第二批（50条）</b> / clip.mp4</div></div>
<div class="viewer media-stage" id="viewer"><div class="player-mount" id="host"></div></div>
</main></div><nav class="mobile-nav"><button>‹ 上一个</button><button>下一个 ›</button></nav></div>
<script src="/videojs-html.js"></script><script src="/mediaPreviewRuntime.js"></script></body></html>`
    const files: Record<string, string> = {
      '/portrait.mp4': portrait,
      '/landscape.mp4': landscape,
      '/videojs-html.js': videojsPath,
      '/mediaPreviewRuntime.js': runtimePath,
    }
    const server = createServer((request, response) => {
      const url = (request.url || '/').split('?')[0]
      if (url === '/') {
        response.writeHead(200, { 'Content-Type': 'text/html; charset=utf-8' })
        response.end(shell)
        return
      }
      const file = files[url]
      if (!file) { response.writeHead(404); response.end('missing'); return }
      const size = statSync(file).size
      const type = url.endsWith('.mp4') ? 'video/mp4' : 'text/javascript'
      const header = request.headers.range
      if (header && url.endsWith('.mp4')) {
        const start = Number(String(header).replace('bytes=', '').split('-')[0]) || 0
        const end = size - 1
        response.writeHead(206, {
          'Content-Type': type,
          'Accept-Ranges': 'bytes',
          'Content-Range': `bytes ${start}-${end}/${size}`,
          'Content-Length': String(end - start + 1),
        })
        createReadStream(file, { start, end }).pipe(response)
        return
      }
      response.writeHead(200, { 'Content-Type': type, 'Accept-Ranges': 'bytes', 'Content-Length': String(size) })
      createReadStream(file).pipe(response)
    })
    await new Promise<void>(resolve => server.listen(0, '127.0.0.1', () => resolve()))
    const address = server.address()
    const port = typeof address === 'object' && address ? address.port : 0
    const browser = await chromium.launch({ executablePath: chrome, headless: true, args: ['--mute-audio'] })
    try {
      async function measure(viewport: { width: number, height: number }, src: string) {
        const page = await browser.newPage({ viewport, isMobile: viewport.width < 800, hasTouch: viewport.width < 800 })
        await page.goto(`http://127.0.0.1:${port}/`)
        await page.evaluate((videoSrc) => {
          const preview = (window as unknown as { VmopsMediaPreview: { mountMediaPlayer: (host: HTMLElement, options: { url: string, kind: string, fileName: string, actionsHtml?: string }) => void } }).VmopsMediaPreview
          preview.mountMediaPlayer(document.getElementById('host')!, {
            url: videoSrc,
            kind: 'video',
            fileName: 'clip.mp4',
            actionsHtml: '<div class="player-actions"><a href="#download">下载</a></div>',
          })
        }, src)
        await page.waitForFunction(() => {
          const video = document.querySelector('video') as HTMLVideoElement | null
          return !!video && video.videoWidth > 0
        })
        await expect.poll(() => page.locator('#host .vmops-video-seek').count()).toBe(2)
        const box = await page.evaluate(() => {
          const nav = document.querySelector('.mobile-nav')!.getBoundingClientRect()
          const host = document.querySelector('.player-mount')!.getBoundingClientRect()
          const skin = document.querySelector('video-skin')!.getBoundingClientRect()
          const shadow = document.querySelector('video-skin')!.shadowRoot!
          const play = shadow.querySelector('media-play-button')!.getBoundingClientRect()
          const slider = shadow.querySelector('media-time-slider')!.getBoundingClientRect()
          const seeks = Array.from(shadow.querySelectorAll('.vmops-video-seek')).map(node => node.getBoundingClientRect())
          const video = document.querySelector('video') as HTMLVideoElement
          const fit = document.querySelector('.video-media-preview')!.className
          const objectFit = getComputedStyle(video).objectFit
          return {
            navTop: nav.top,
            navH: nav.height,
            hostH: host.height,
            hostBottom: host.bottom,
            skinH: skin.height,
            skinW: skin.width,
            skinBottom: skin.bottom,
            playTop: play.top,
            playBottom: play.bottom,
            playH: play.height,
            sliderTop: slider.top,
            sliderBottom: slider.bottom,
            sliderH: slider.height,
            seeks: seeks.map(item => ({ top: item.top, bottom: item.bottom, h: item.height })),
            fit,
            objectFit,
            scrollH: document.documentElement.scrollHeight,
            innerH: window.innerHeight,
          }
        })
        await page.close()
        return box
      }
      const portraitBox = await measure({ width: 390, height: 844 }, `http://127.0.0.1:${port}/portrait.mp4`)
      expect(portraitBox.scrollH).toBeLessThanOrEqual(portraitBox.innerH + 1)
      expect(portraitBox.fit).toContain('vmops-fit-stage')
      expect(portraitBox.objectFit).toBe('contain')
      expect(portraitBox.playH).toBeGreaterThan(8)
      expect(portraitBox.sliderH).toBeGreaterThan(8)
      expect(portraitBox.playBottom).toBeLessThanOrEqual(portraitBox.navTop + 1)
      expect(portraitBox.sliderBottom).toBeLessThanOrEqual(portraitBox.navTop + 1)
      expect(portraitBox.skinBottom).toBeLessThanOrEqual(portraitBox.navTop + 1)
      expect(portraitBox.playTop).toBeGreaterThan(40)
      expect(portraitBox.seeks).toHaveLength(2)
      for (const seek of portraitBox.seeks) {
        expect(seek.h).toBeGreaterThan(8)
        expect(seek.bottom).toBeLessThanOrEqual(portraitBox.sliderTop + 4)
        expect(seek.bottom).toBeLessThanOrEqual(portraitBox.navTop + 1)
      }
      expect(portraitBox.skinH).toBeGreaterThan(portraitBox.hostH * 0.7)

      const landscapeBox = await measure({ width: 390, height: 844 }, `http://127.0.0.1:${port}/landscape.mp4`)
      expect(landscapeBox.fit).toContain('vmops-fit-frame')
      expect(landscapeBox.objectFit).toBe('contain')
      expect(landscapeBox.skinH).toBeLessThan(landscapeBox.hostH * 0.55)
      const landscapeRatio = landscapeBox.skinH / landscapeBox.skinW
      expect(landscapeRatio).toBeGreaterThan(0.52)
      expect(landscapeRatio).toBeLessThan(0.62)
      expect(landscapeBox.playBottom).toBeLessThanOrEqual(landscapeBox.navTop + 1)
      expect(landscapeBox.sliderBottom).toBeLessThanOrEqual(landscapeBox.navTop + 1)
      expect(landscapeBox.playH).toBeGreaterThan(8)
      for (const seek of landscapeBox.seeks) {
        expect(seek.h).toBeGreaterThan(8)
        expect(seek.bottom).toBeLessThanOrEqual(landscapeBox.sliderTop + 4)
      }

      const desktopBox = await measure({ width: 1280, height: 900 }, `http://127.0.0.1:${port}/landscape.mp4`)
      expect(desktopBox.navH).toBe(0)
      expect(desktopBox.fit).toContain('vmops-fit-frame')
      expect(desktopBox.skinH).toBeLessThan(desktopBox.hostH * 0.9)
      expect(desktopBox.skinH).toBeGreaterThan(400)
      expect(desktopBox.playBottom).toBeLessThanOrEqual(desktopBox.innerH)
      expect(desktopBox.sliderBottom).toBeLessThanOrEqual(desktopBox.skinBottom + 1)
      expect(desktopBox.scrollH).toBeLessThanOrEqual(desktopBox.innerH + 1)
    } finally {
      await browser.close()
      await new Promise<void>(resolve => server.close(() => resolve()))
    }
  }, 30000)

  it('shows a captured frame in the stock slider thumbnail while scrubbing', async () => {
    const ffmpeg = ['/usr/bin/ffmpeg'].find(candidate => existsSync(candidate))
    if (!ffmpeg) return
    const file = path.join('/tmp', 'vmops-scrub-preview.mp4')
    execFileSync(ffmpeg, ['-y', '-f', 'lavfi', '-i', 'testsrc=size=320x180:rate=8:duration=2', '-pix_fmt', 'yuv420p', '-an', file], { stdio: 'ignore' })
    const server = createServer((request, response) => {
      if (!request.url || !request.url.includes('.mp4')) {
        response.writeHead(200, { 'Content-Type': 'text/html; charset=utf-8' })
        response.end('<!doctype html><html><body></body></html>')
        return
      }
      const size = statSync(file).size
      const header = request.headers.range
      if (header) {
        const start = Number(String(header).replace('bytes=', '').split('-')[0]) || 0
        const end = size - 1
        response.writeHead(206, {
          'Content-Type': 'video/mp4',
          'Accept-Ranges': 'bytes',
          'Content-Range': `bytes ${start}-${end}/${size}`,
          'Content-Length': String(end - start + 1),
        })
        createReadStream(file, { start, end }).pipe(response)
        return
      }
      response.writeHead(200, { 'Content-Type': 'video/mp4', 'Accept-Ranges': 'bytes', 'Content-Length': String(size) })
      createReadStream(file).pipe(response)
    })
    await new Promise<void>(resolve => server.listen(0, '127.0.0.1', () => resolve()))
    const address = server.address()
    const port = typeof address === 'object' && address ? address.port : 0
    const browser = await chromium.launch({
      executablePath: chrome,
      headless: true,
      args: ['--mute-audio', '--autoplay-policy=no-user-gesture-required'],
    })
    try {
      const page = await browser.newPage({ viewport: { width: 800, height: 450 } })
      await page.goto(`http://127.0.0.1:${port}/`)
      await page.addScriptTag({ path: videojsPath })
      await page.addScriptTag({ path: runtimePath })
      await page.evaluate((src) => {
        const host = document.createElement('div')
        host.id = 'host'
        host.style.cssText = 'display:flex;width:760px;height:420px'
        document.body.appendChild(host)
        ;(window as unknown as { VmopsMediaPreview: { mountMediaPlayer: (host: HTMLElement, options: { url: string, kind: string, fileName: string }) => void } }).VmopsMediaPreview.mountMediaPlayer(host, {
          url: src,
          kind: 'video',
          fileName: 'scrub.mp4',
        })
      }, `http://127.0.0.1:${port}/scrub.mp4`)
      await page.waitForFunction(() => {
        const video = document.querySelector('video-skin video') as HTMLVideoElement | null
        return !!video && Number.isFinite(video.duration) && video.duration > 0
      })
      await page.evaluate(() => {
        const slider = document.querySelector('video-skin')!.shadowRoot!.querySelector('media-time-slider')!
        const box = slider.getBoundingClientRect()
        const point = { bubbles: true, clientX: box.left + box.width * 0.5, clientY: box.top + box.height * 0.5, pointerId: 1, pointerType: 'mouse' }
        slider.dispatchEvent(new PointerEvent('pointerdown', point))
        slider.dispatchEvent(new PointerEvent('pointermove', point))
      })
      await expect.poll(async () => page.evaluate(() => {
        const image = document.querySelector('video-skin')!.shadowRoot!.querySelector('media-slider-thumbnail img') as HTMLImageElement | null
        return image?.src || ''
      }), { timeout: 8000 }).toMatch(/^blob:/)
    } finally {
      await browser.close()
      await new Promise<void>(resolve => server.close(() => resolve()))
    }
  }, 20000)
})
