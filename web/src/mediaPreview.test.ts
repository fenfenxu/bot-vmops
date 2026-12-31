import { describe, expect, it } from 'vitest'
import { clampTime, durationText, isMp3Name, mediaFailureText, mediaKeyAction, parseId3Cover, previewHostCss, timeLabel, unsupportedProven, videoFitMode } from './mediaPreview'

function syncSafe(size: number): number[] {
  return [(size >> 21) & 0x7f, (size >> 14) & 0x7f, (size >> 7) & 0x7f, size & 0x7f]
}

function id3(body: Uint8Array, flags = 0, version = 3): Uint8Array {
  const tag = new Uint8Array(10 + body.length)
  tag.set([0x49, 0x44, 0x33, version, 0, flags, ...syncSafe(body.length)])
  tag.set(body, 10)
  return tag
}

function apic(mime: string, pictureType: number, image: Uint8Array, version = 3): Uint8Array {
  const mimeBytes = new TextEncoder().encode(mime)
  const payload = new Uint8Array(1 + mimeBytes.length + 1 + 1 + 1 + image.length)
  payload[0] = 0
  payload.set(mimeBytes, 1)
  payload[1 + mimeBytes.length] = 0
  payload[1 + mimeBytes.length + 1] = pictureType
  payload[1 + mimeBytes.length + 2] = 0
  payload.set(image, 1 + mimeBytes.length + 3)
  const frame = new Uint8Array(10 + payload.length)
  frame.set(new TextEncoder().encode('APIC'))
  const size = payload.length
  if (version === 4) frame.set(syncSafe(size), 4)
  else frame.set([(size >> 24) & 0xff, (size >> 16) & 0xff, (size >> 8) & 0xff, size & 0xff], 4)
  frame.set(payload, 10)
  return frame
}

describe('shared media preview', () => {
  it('reads an ID3 front cover and falls back to another picture', async () => {
    const png = new Uint8Array([1, 2, 3, 4])
    const front = parseId3Cover(id3(apic('image/png', 3, png)))
    expect(front?.type).toBe('image/png')
    expect(new Uint8Array(await front!.arrayBuffer())).toEqual(png)

    const other = new Uint8Array([9, 8, 7])
    const fallback = parseId3Cover(id3(apic('image/jpeg', 0, other, 4), 0, 4))
    expect(fallback?.type).toBe('image/jpeg')
    expect(new Uint8Array(await fallback!.arrayBuffer())).toEqual(other)

    const frames = new Uint8Array(apic('image/png', 0, other).length + apic('image/jpeg', 3, png).length)
    frames.set(apic('image/png', 0, other))
    frames.set(apic('image/jpeg', 3, png), apic('image/png', 0, other).length)
    const preferred = parseId3Cover(id3(frames))
    expect(preferred?.type).toBe('image/jpeg')
    expect(new Uint8Array(await preferred!.arrayBuffer())).toEqual(png)
  })

  it('ignores unsynchronised tags, non-images, and missing headers', () => {
    const png = new Uint8Array([1, 2, 3])
    expect(parseId3Cover(id3(apic('image/png', 3, png), 0x80))).toBeUndefined()
    expect(parseId3Cover(id3(apic('image/gif', 3, png)))).toBeUndefined()
    expect(parseId3Cover(new Uint8Array([1, 2, 3, 4]))).toBeUndefined()
    expect(parseId3Cover(id3(new Uint8Array(0)))).toBeUndefined()
  })

  it('formats time and keyboard seek the same way as the console', () => {
    expect(timeLabel(0)).toBe('0:00')
    expect(timeLabel(65)).toBe('1:05')
    expect(timeLabel(3661)).toBe('1:01:01')
    expect(timeLabel(Number.NaN)).toBe('0:00')
    expect(durationText(Number.NaN)).toBe('—')
    expect(durationText(Number.POSITIVE_INFINITY)).toBe('—')
    expect(durationText(12.09)).toBe('0:12')
    expect(durationText(0)).toBe('0:00')
    const failureLabels = {
      videoAborted: 'aborted',
      videoNetwork: 'network',
      videoDecode: 'decode',
      videoUnsupported: 'unsupported',
      videoPlayFailed: 'play-failed',
      videoGesture: 'gesture',
    }
    expect(mediaFailureText({ code: 1 }, failureLabels, 'video')).toBe('aborted')
    expect(mediaFailureText({ code: 2 }, failureLabels, 'video')).toBe('network')
    expect(mediaFailureText({ code: 3 }, failureLabels, 'video')).toBe('decode')
    expect(mediaFailureText({ code: 4 }, failureLabels, 'video')).toBe('unsupported')
    expect(mediaFailureText({ name: 'NotAllowedError' }, failureLabels, 'audio')).toBe('gesture')
    expect(mediaFailureText({ name: 'NotSupportedError' }, failureLabels, 'audio')).toBe('play-failed')
    expect(mediaFailureText(null, failureLabels, 'audio')).toBe('')
    expect(mediaFailureText({ code: 2 }, undefined, 'audio')).toContain('音频')
    expect(mediaFailureText({ code: 2 }, undefined, 'audio')).not.toContain('视频')
    expect(mediaFailureText({ code: 3 }, undefined, 'audio')).toContain('音频解码')
    expect(mediaFailureText({ code: 1 }, undefined, 'audio')).toContain('音频读取已中断')
    expect(mediaFailureText({ code: 4 }, undefined, 'audio')).toContain('此音频')
    expect(mediaFailureText({ code: 2 }, undefined, 'video')).toContain('视频读取')
    expect(mediaFailureText({ code: 4 }, undefined, 'video')).toContain('此视频')
    expect(unsupportedProven({ code: 4 }, { readyState: 0 })).toBe(true)
    expect(unsupportedProven({ code: 4 }, null)).toBe(true)
    expect(unsupportedProven({ code: 4 }, { readyState: 2 })).toBe(false)
    expect(unsupportedProven({ code: 4 }, { readyState: 1, played: true })).toBe(false)
    expect(unsupportedProven({ code: 3 }, { readyState: 0 })).toBe(false)
    expect(unsupportedProven(null, { readyState: 0 })).toBe(false)
    expect(clampTime(90, 60)).toBe(60)
    expect(clampTime(-4, 60)).toBe(0)
    const plain = { matches: () => false }
    expect(mediaKeyAction({ key: 'ArrowLeft', shiftKey: true, target: plain })).toEqual({ type: 'skip', seconds: -15 })
    expect(mediaKeyAction({ key: 'ArrowRight', shiftKey: true, target: plain })).toEqual({ type: 'skip', seconds: 15 })
    expect(mediaKeyAction({ key: 'ArrowRight', target: plain })).toBeNull()
    expect(mediaKeyAction({ key: ' ', target: plain })).toBeNull()
    expect(mediaKeyAction({ key: 'ArrowLeft', shiftKey: true, target: { matches: () => true } })).toBeNull()
    expect(isMp3Name('B-podcast/episode.mp3')).toBe(true)
    expect(isMp3Name('episode.MP3?download=1')).toBe(true)
    expect(isMp3Name('voice.m4a')).toBe(false)
  })

  it('styles the host around the stock player and does not rebuild a control bar', () => {
    const css = previewHostCss()
    expect(css).toContain(':root[data-theme="dark"] .media-preview')
    expect(css).toContain('background:var(--m-bg)')
    expect(css).toContain('.video-media-preview video-skin{display:block;flex:1 1 auto;width:100%;min-height:0;height:100%}')
    expect(css).toContain('.video-media-preview.vmops-fit-stage{')
    expect(css).toContain('.video-media-preview.vmops-fit-frame{')
    expect(videoFitMode(1080, 1920, 360, 600)).toBe('stage')
    expect(videoFitMode(1080, 1920, 360, 800)).toBe('stage')
    expect(videoFitMode(1280, 720, 360, 180)).toBe('stage')
    expect(videoFitMode(1280, 720, 960, 640)).toBe('frame')
    expect(videoFitMode(0, 0, 360, 600)).toBe('stage')
    expect(css).toContain('.audio-artwork{')
    expect(css).toContain('.media-status{')
    expect(css).toContain('color-scheme:light')
    expect(css).toContain('color-scheme:dark')
    expect(css).not.toContain('.media-controls')
    expect(css).not.toContain('.media-jump')
    expect(css).not.toContain('.media-rate-chip')
    expect(css).not.toContain('.media-skip')
  })
})