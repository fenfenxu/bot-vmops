/* Shared by the console file preview and the Style 3 review viewer.
   No imports or exports: the console loads it as a module for the side effect,
   and the review page inlines this file into its classic script.
   Controls come from Video.js default skins. This file only mounts them,
   reads an MP3 cover, and keeps the error line outside the player. */
(function () {
  const MAX_TAG_BYTES = 4 * 1024 * 1024
  const MAX_IMAGE_BYTES = 2 * 1024 * 1024
  const VIDEO_SEEK_SECONDS = 15
  const HOLD_MS = 320
  const BOOST_RATE = 2
  const FALLBACK_BARS = [18, 29, 42, 56, 37, 49, 26, 16]
  const DEFAULT_LABELS = {
    audioPreview: '音频预览',
    embeddedCover: '音频文件内嵌封面',
    videoUnsupported: '当前浏览器不支持播放此视频。',
    audioUnsupported: '当前浏览器不支持播放此音频。',
    videoLoading: '正在读取视频…',
    audioLoading: '正在读取音频…',
    videoNetwork: '视频读取失败。网络中断，或文件暂时打不开。',
    audioNetwork: '音频读取失败。网络中断，或文件暂时打不开。',
    videoDecode: '视频解码失败。浏览器无法解析这个画面。',
    audioDecode: '音频解码失败。浏览器无法解析这段声音。',
    videoAborted: '视频读取已中断。',
    audioAborted: '音频读取已中断。',
    videoPlayFailed: '无法开始播放。',
    videoGesture: '浏览器拦截了播放。请再按一次播放。',
    videoDurationUnknown: '已打开文件，但读不到有效时长。',
  }
  let styleReady = false

  function syncSafe(bytes, offset) {
    const a = bytes[offset], b = bytes[offset + 1], c = bytes[offset + 2], d = bytes[offset + 3]
    if (a === undefined || b === undefined || c === undefined || d === undefined || (a | b | c | d) & 0x80) return -1
    return (a << 21) | (b << 14) | (c << 7) | d
  }

  function frameSize(bytes, offset, version) {
    if (version === 4) return syncSafe(bytes, offset)
    const a = bytes[offset], b = bytes[offset + 1], c = bytes[offset + 2], d = bytes[offset + 3]
    if (a === undefined || b === undefined || c === undefined || d === undefined) return -1
    return a * 0x1000000 + (b << 16) + (c << 8) + d
  }

  function findDescriptionEnd(bytes, start, encoding) {
    if (encoding === 1 || encoding === 2) {
      for (let i = start; i + 1 < bytes.length; i += 2) if (bytes[i] === 0 && bytes[i + 1] === 0) return i + 2
    } else {
      for (let i = start; i < bytes.length; i++) if (bytes[i] === 0) return i + 1
    }
    return -1
  }

  function parseId3Cover(tag) {
    if (!tag || tag.length < 10 || tag[0] !== 0x49 || tag[1] !== 0x44 || tag[2] !== 0x33) return
    const version = tag[3]
    if (version !== 3 && version !== 4) return
    const flags = tag[5]
    if (flags === undefined || flags & 0x80 || flags & 0x20) return
    const tagBodySize = syncSafe(tag, 6)
    if (tagBodySize < 0 || tagBodySize > MAX_TAG_BYTES || tag.length < 10 + tagBodySize) return
    const end = 10 + tagBodySize
    let offset = 10
    if (flags & 0x40) {
      const extendedSize = version === 4 ? syncSafe(tag, offset) : frameSize(tag, offset, 3)
      if (extendedSize <= 0) return
      offset += version === 4 ? extendedSize : 4 + extendedSize
    }
    let fallback
    while (offset + 10 <= end) {
      const id = String.fromCharCode(tag[offset], tag[offset + 1], tag[offset + 2], tag[offset + 3])
      if (!/^[A-Z0-9]{4}$/.test(id)) break
      const size = frameSize(tag, offset + 4, version)
      const formatFlags = tag[offset + 9] || 0
      const dataStart = offset + 10
      const dataEnd = dataStart + size
      if (size <= 0 || dataEnd > end) break
      if (id === 'APIC' && formatFlags === 0) {
        const body = tag.subarray(dataStart, dataEnd)
        const encoding = body[0]
        if (encoding === undefined) { offset = dataEnd; continue }
        const mimeEnd = body.indexOf(0, 1)
        if (mimeEnd < 0 || mimeEnd + 1 >= body.length) { offset = dataEnd; continue }
        const mime = new TextDecoder('ascii').decode(body.subarray(1, mimeEnd)).toLowerCase()
        const pictureType = body[mimeEnd + 1]
        const descriptionEnd = findDescriptionEnd(body, mimeEnd + 2, encoding)
        const image = body.subarray(descriptionEnd)
        if (descriptionEnd >= 0 && image.length > 0 && image.length <= MAX_IMAGE_BYTES && (mime === 'image/jpeg' || mime === 'image/png')) {
          const imageBuffer = new ArrayBuffer(image.length)
          new Uint8Array(imageBuffer).set(image)
          const cover = new Blob([imageBuffer], { type: mime })
          if (pictureType === 3) return cover
          if (!fallback) fallback = cover
        }
      }
      offset = dataEnd
    }
    return fallback
  }

  function timeLabel(value) {
    if (!Number.isFinite(value) || value < 0) return '0:00'
    const seconds = Math.floor(value)
    const hours = Math.floor(seconds / 3600)
    const minutes = Math.floor(seconds % 3600 / 60)
    const rest = seconds % 60
    return hours ? hours + ':' + String(minutes).padStart(2, '0') + ':' + String(rest).padStart(2, '0') : minutes + ':' + String(rest).padStart(2, '0')
  }

  function durationText(value) {
    if (!Number.isFinite(value) || value < 0) return '—'
    return timeLabel(value)
  }

  function mediaFailureText(error, labels, kind) {
    const text = Object.assign({}, DEFAULT_LABELS, labels || {})
    const audioKind = kind === 'audio'
    if (!error) return ''
    if (error.code === 1) return audioKind ? text.audioAborted : text.videoAborted
    if (error.code === 2) return audioKind ? text.audioNetwork : text.videoNetwork
    if (error.code === 3) return audioKind ? text.audioDecode : text.videoDecode
    if (error.code === 4) return audioKind ? text.audioUnsupported : text.videoUnsupported
    if (error.name === 'NotAllowedError') return text.videoGesture
    if (error.name) return text.videoPlayFailed
    return ''
  }

  // Code 4 is proof only while nothing has decoded. Phone Chrome can leave
  // MEDIA_ERR_SRC_NOT_SUPPORTED on an element that already has a frame.
  function unsupportedProven(error, media) {
    if (!error || Number(error.code) !== 4) return false
    if (!media) return true
    if (Number(media.readyState) >= 2) return false
    if (media.played) return false
    return true
  }

  function clampTime(value, duration) {
    if (!Number.isFinite(value)) return null
    const max = Number.isFinite(duration) && duration > 0 ? duration : value
    return Math.max(0, Math.min(value, max))
  }

  // Stock Video.js arrows seek 10 seconds and ignore Shift. Shift+Arrow is the
  // one extra binding: 15 seconds, with no second control bar.
  function mediaKeyAction(event) {
    if (!event || !event.shiftKey) return null
    const target = event.target
    if (target && typeof target.matches === 'function' && target.matches('input, select, textarea, [contenteditable="true"]')) return null
    if (event.key === 'ArrowLeft' || event.key === 'ArrowRight') {
      return { type: 'skip', seconds: event.key === 'ArrowLeft' ? -15 : 15 }
    }
    return null
  }

  function isMp3Name(fileName) {
    const path = String(fileName || '').split(/[?#]/, 1)[0]
    return /\.mp3$/i.test(path)
  }

  // Portrait frames, and any frame taller than the stage, use the whole stage
  // with object-fit:contain so the controls stay on that stage. A landscape
  // frame that already fits keeps its own aspect ratio instead of letterboxing
  // inside a tall stage.
  function videoFitMode(videoWidth, videoHeight, stageWidth, stageHeight) {
    if (!(videoWidth > 0 && videoHeight > 0 && stageWidth > 0 && stageHeight > 0)) return 'stage'
    const intrinsicH = stageWidth * videoHeight / videoWidth
    if (videoHeight > videoWidth || intrinsicH > stageHeight + 1) return 'stage'
    return 'frame'
  }

  function previewHostCss() {
    return [
      '.media-preview{--m-bg:#f4f7f5;--m-fg:#1c2b26;--m-controls:#fff;--m-line:#d7e2dc;--m-art-0:#e5f2eb;--m-art-1:#f7faf8;--m-art-2:#eef4f1;--m-cover-0:#d5e8de;--m-cover-1:#edf5f1;--m-cover-line:#b7d4c6;--m-bar:#1f8f72;--m-name:#1c2b26;--m-caption:#5c7268;display:flex;flex:1;width:100%;min-width:0;min-height:0;flex-direction:column;background:var(--m-bg);color:var(--m-fg);color-scheme:light}',
      ':root[data-theme="dark"] .media-preview{--m-bg:#18221f;--m-fg:#e9f0ed;--m-controls:#202b26;--m-line:#ffffff10;--m-art-0:#31423b;--m-art-1:#202b26;--m-art-2:#17201c;--m-cover-0:#293e33;--m-cover-1:#1c2a24;--m-cover-line:#486251;--m-bar:#75b695;--m-name:#f0f5f2;--m-caption:#a8b9b1;color-scheme:dark}',
      '.media-preview,.media-preview *{box-sizing:border-box}',
      '.media-preview video-player,.media-preview audio-player,.media-preview media-i18n{display:contents}',
      '.video-media-preview{position:relative;background:#000;color-scheme:dark;min-width:0;min-height:0;max-height:100%}',
      '.video-media-preview video-skin{display:block;flex:1 1 auto;width:100%;min-height:0;height:100%}',
      '.video-media-preview.vmops-fit-stage{display:flex;flex-direction:column;flex:1 1 auto;width:100%;height:100%;min-height:0;max-height:100%}',
      '.video-media-preview.vmops-fit-stage video-skin{flex:1 1 auto;height:auto;min-height:0}',
      '.video-media-preview.vmops-fit-frame{display:flex;flex-direction:column;flex:0 0 auto;width:100%;min-height:0;max-height:100%}',
      '.video-media-preview.vmops-fit-frame video-skin{flex:1 1 auto;height:auto;min-height:0}',
      '.audio-media-preview audio-skin{display:block;flex:0 0 auto;width:100%}',
      '.audio-artwork{display:flex;flex:1 1 auto;min-height:0;flex-direction:column;align-items:center;justify-content:center;gap:14px;padding:18px 20px 14px;background:radial-gradient(ellipse at center,var(--m-art-0) 0,var(--m-art-1) 48%,var(--m-art-2) 100%)}',
      '.audio-cover{display:block;width:min(34vh,240px);max-width:42vw;aspect-ratio:1;object-fit:cover;border-radius:14px;box-shadow:0 14px 32px #0005}',
      '.audio-cover-fallback{display:flex;align-items:center;justify-content:center;gap:7px;background:linear-gradient(145deg,var(--m-cover-0),var(--m-cover-1));border:1px solid var(--m-cover-line);box-shadow:0 12px 28px #0003}',
      '.audio-cover-fallback span{width:5px;max-height:64px;border-radius:6px;background:var(--m-bar)}',
      '.audio-file-name{max-width:min(76%,620px);overflow:hidden;color:var(--m-name);font-size:15px;font-weight:600;text-align:center;text-overflow:ellipsis;white-space:nowrap}',
      '.audio-artwork p{margin:0;color:var(--m-caption);font-size:12px}',
      '.media-status{margin:8px 12px 0;padding:8px 10px;border:1px solid var(--m-line);border-radius:8px;background:var(--m-controls);color:var(--m-fg);font-size:13px;line-height:1.45}',
      '.media-status[hidden]{display:none}',
      '.video-media-preview .media-status{position:absolute;z-index:3;top:12px;right:12px;left:12px;margin:0}',
      '.vmops-boost{position:absolute;z-index:4;top:18px;left:50%;transform:translateX(-50%);padding:6px 12px;border-radius:999px;background:#000c;color:#fff;font-size:14px;font-weight:700;letter-spacing:.02em;pointer-events:none}',
      '.vmops-boost[hidden]{display:none}',
      '.vmops-scrub-source{position:absolute;width:2px;height:2px;opacity:0;pointer-events:none}',
      '.media-preview .player-actions{display:flex;justify-content:flex-end;flex:0 0 auto;padding:8px 12px 10px}',
      '.media-preview .player-actions a{display:inline-flex;align-items:center;padding:6px 12px;border:1px solid var(--m-line);border-radius:8px;background:var(--m-controls);color:var(--m-fg);text-decoration:none;font-size:12px}',
      '@media(max-width:720px){',
      '.audio-media-preview{overflow:auto;overscroll-behavior:contain}',
      '.audio-artwork{flex:1 1 auto;min-height:140px;padding:14px 14px 8px;gap:10px}',
      '.audio-cover{width:min(48vw,190px);max-width:190px}',
      '.audio-file-name{max-width:92%;font-size:14px}',
      '.audio-artwork p{font-size:11px}',
      '}',
    ].join('')
  }

  function ensureStyle() {
    if (styleReady || typeof document === 'undefined') return
    if (document.getElementById('vmops-media-preview-style')) { styleReady = true; return }
    const style = document.createElement('style')
    style.id = 'vmops-media-preview-style'
    style.textContent = previewHostCss()
    document.head.appendChild(style)
    styleReady = true
  }

  function defined(name) {
    return !!(globalThis.customElements && customElements.get(name))
  }

  function withShadow(skin, apply) {
    if (!skin) return
    if (skin.shadowRoot) { apply(skin.shadowRoot); return }
    queueMicrotask(function () {
      if (skin.isConnected && skin.shadowRoot) apply(skin.shadowRoot)
    })
  }

  // Stock audio-skin hides .audio-seek-button below 32rem. On a narrow bar,
  // move those same buttons into a row directly above the time slider.
  function layoutAudioSeek(shadow) {
    const start = shadow.querySelector('.audio-controls-start')
    const group = shadow.querySelector('.audio-time-slider-group')
    const buttons = Array.from(shadow.querySelectorAll('.audio-seek-button'))
    if (!start || !group || buttons.length < 2) return
    const narrow = shadow.host.getBoundingClientRect().width < 512
    let row = shadow.querySelector('.vmops-audio-seek-row')
    if (narrow) {
      if (!row) {
        row = document.createElement('div')
        row.className = 'vmops-audio-seek-row'
        group.prepend(row)
      }
      buttons.forEach(function (button) { row.appendChild(button) })
      return
    }
    if (!row) return
    const play = start.querySelector('.audio-play-button')
    if (play) play.after(buttons[0], buttons[1])
    else start.append(buttons[0], buttons[1])
    row.remove()
  }

  function keepAudioSeekVisible(skin) {
    withShadow(skin, function (shadow) {
      if (!shadow.getElementById('vmops-audio-seek-visible')) {
        const style = document.createElement('style')
        style.id = 'vmops-audio-seek-visible'
        style.textContent = [
          ':where(.audio-seek-button){display:grid !important;}',
          '.audio-time-slider-group:has(.vmops-audio-seek-row){flex-wrap:wrap;overflow:visible;}',
          '.vmops-audio-seek-row{flex:1 0 100%;display:flex;justify-content:center;align-items:center;gap:12px;order:-1;}',
        ].join('')
        shadow.appendChild(style)
      }
      const apply = function () { layoutAudioSeek(shadow) }
      apply()
      requestAnimationFrame(apply)
      if (typeof ResizeObserver !== 'undefined' && !skin.__vmopsAudioSeekObserver) {
        const observer = new ResizeObserver(apply)
        observer.observe(skin)
        skin.__vmopsAudioSeekObserver = observer
      }
    })
  }

  function seekButton(seconds) {
    const button = document.createElement('media-seek-button')
    const backward = seconds < 0
    button.seconds = seconds
    button.setAttribute('seconds', String(seconds))
    button.className = 'media-button media-seek-button vmops-video-seek'
    button.innerHTML = '<div class="media-seek-button-content"><media-icon name="seek" class="media-button-icon' + (backward ? ' media-seek-button-backward-icon' : '') + '"></media-icon><span class="media-seek-button-label ' + (backward ? 'media-seek-button-backward-label' : 'media-seek-button-forward-label') + '">' + Math.abs(seconds) + '</span></div>'
    return button
  }

  function mountVideoSeek(skin) {
    if (!defined('media-seek-button')) return
    withShadow(skin, function (shadow) {
      const group = shadow.querySelector('.video-time-slider-group')
      if (!group || group.querySelector('.vmops-video-seek')) return
      if (!shadow.getElementById('vmops-video-seek-style')) {
        const style = document.createElement('style')
        style.id = 'vmops-video-seek-style'
        style.textContent = [
          '.video-time-slider-group{flex-wrap:wrap;}',
          '.vmops-video-seek-row{flex:1 0 100%;display:flex;justify-content:center;align-items:center;gap:3.25rem;order:-1;min-height:var(--media-control-size,2.25rem);}',
          '.vmops-video-seek{display:grid;place-items:center;width:var(--media-control-size,2.25rem);height:var(--media-control-size,2.25rem);color:inherit;flex:0 0 auto;position:relative;background:transparent;border:0;padding:0;}',
          '.vmops-video-seek .media-seek-button-content{display:grid;position:relative;}',
          '.vmops-video-seek .media-button-icon{width:1.15rem;height:1.15rem;grid-area:1/1;}',
          '.vmops-video-seek .media-seek-button-backward-icon{scale:-1 1;}',
          '.vmops-video-seek .media-seek-button-label{position:absolute;bottom:-2px;font-size:.65em;font-weight:650;font-variant-numeric:tabular-nums;line-height:1;}',
          '.vmops-video-seek .media-seek-button-backward-label{left:1px;}',
          '.vmops-video-seek .media-seek-button-forward-label{right:1px;}',
        ].join('')
        shadow.appendChild(style)
      }
      const row = document.createElement('div')
      row.className = 'vmops-video-seek-row'
      row.append(seekButton(-VIDEO_SEEK_SECONDS), seekButton(VIDEO_SEEK_SECONDS))
      group.prepend(row)
    })
  }

  function controlTarget(event) {
    const path = event.composedPath ? event.composedPath() : []
    for (let i = 0; i < path.length; i += 1) {
      const node = path[i]
      const name = node && node.localName
      if (name === 'media-controls' || name === 'media-time-slider' || name === 'media-seek-button' || name === 'media-play-button' || name === 'media-mute-button' || name === 'media-volume-slider' || name === 'media-playback-rate-button' || name === 'button' || name === 'input' || name === 'a') return true
    }
    return false
  }

  // Video.js gestures are tap and double-tap only. A hold past the tap window
  // temporarily raises the rate, then restores whatever rate was active.
  function mountHoldBoost(container, media, badge) {
    let timer = 0
    let holding = false
    let previousRate = 1
    function endHold() {
      if (timer) { clearTimeout(timer); timer = 0 }
      if (!holding) return
      holding = false
      try { media.playbackRate = previousRate || 1 } catch { /* element may be gone */ }
      badge.hidden = true
    }
    function onDown(event) {
      if (event.pointerType === 'mouse' && event.button !== 0) return
      if (controlTarget(event)) return
      endHold()
      previousRate = media.playbackRate || 1
      timer = setTimeout(function () {
        timer = 0
        holding = true
        try { media.playbackRate = BOOST_RATE } catch { /* ignore */ }
        badge.hidden = false
        badge.textContent = BOOST_RATE + '×'
      }, HOLD_MS)
    }
    container.addEventListener('pointerdown', onDown)
    container.addEventListener('pointerup', endHold)
    container.addEventListener('pointercancel', endHold)
    return endHold
  }

  function timeFromClient(slider, clientX, length) {
    const rect = slider.getBoundingClientRect()
    if (!(rect.width > 0) || !(length > 0)) return null
    const ratio = Math.min(1, Math.max(0, (clientX - rect.left) / rect.width))
    return ratio * length
  }

  // Stock scrub previews read a storyboard. Local Range MP4s have no VTT sprite,
  // so a second muted video seeks to the pointer time and the skin thumbnail
  // displays that one captured frame.
  function mountScrubPreview(root, shadow, media) {
    const slider = shadow.querySelector('media-time-slider')
    const thumbnail = shadow.querySelector('media-slider-thumbnail')
    if (!slider || !thumbnail) return function () {}
    let preview = null
    const canvas = document.createElement('canvas')
    let token = 0
    let timer = 0
    let lastUrl = ''
    let primed = false
    function paint(time) {
      const current = ++token
      function draw() {
        if (current !== token) return
        const width = preview.videoWidth
        const height = preview.videoHeight
        if (!(width > 0 && height > 0)) return
        const target = 160
        canvas.width = target
        canvas.height = Math.max(1, Math.round(target * height / width))
        const context = canvas.getContext('2d')
        if (!context) return
        context.drawImage(preview, 0, 0, canvas.width, canvas.height)
        canvas.toBlob(function (blob) {
          if (!blob || current !== token) return
          const url = URL.createObjectURL(blob)
          const previous = lastUrl
          lastUrl = url
          thumbnail.thumbnails = [{ url: url, startTime: 0, endTime: Math.max(time, preview.duration || time) + 1, width: canvas.width, height: canvas.height }]
          if (previous) URL.revokeObjectURL(previous)
        }, 'image/jpeg', 0.72)
      }
      function seek() {
        if (Math.abs((preview.currentTime || 0) - time) < 0.25 && preview.readyState >= 2) { draw(); return }
        const onSeeked = function () {
          preview.removeEventListener('seeked', onSeeked)
          draw()
        }
        preview.addEventListener('seeked', onSeeked)
        try { preview.currentTime = time } catch { preview.removeEventListener('seeked', onSeeked) }
      }
      if (!preview) {
        preview = document.createElement('video')
        preview.className = 'vmops-scrub-source'
        preview.muted = true
        preview.playsInline = true
        preview.preload = 'auto'
        preview.setAttribute('aria-hidden', 'true')
        root.appendChild(preview)
      }
      if (!primed) {
        primed = true
        preview.src = media.currentSrc || media.src
        if (preview.readyState >= 1) seek()
        else preview.addEventListener('loadeddata', seek, { once: true })
        return
      }
      seek()
    }
    function queue(event) {
      const length = Number.isFinite(media.duration) ? media.duration : 0
      const time = timeFromClient(slider, event.clientX, length)
      if (time == null) return
      if (timer) clearTimeout(timer)
      timer = setTimeout(function () { timer = 0; paint(time) }, 80)
    }
    slider.addEventListener('pointerdown', queue)
    slider.addEventListener('pointermove', queue)
    return function disposeScrub() {
      token += 1
      if (timer) clearTimeout(timer)
      slider.removeEventListener('pointerdown', queue)
      slider.removeEventListener('pointermove', queue)
      if (lastUrl) URL.revokeObjectURL(lastUrl)
      lastUrl = ''
      if (preview) {
        try { preview.pause() } catch { /* gone */ }
        preview.removeAttribute('src')
        try { preview.load() } catch { /* gone */ }
        preview.remove()
      }
    }
  }

  async function loadMp3Cover(url, signal) {
    const headerResponse = await fetch(url, { credentials: 'same-origin', headers: { Range: 'bytes=0-9' }, signal: signal })
    if (headerResponse.status !== 206) return
    const header = new Uint8Array(await headerResponse.arrayBuffer())
    if (signal.aborted || header.length !== 10 || header[0] !== 0x49 || header[1] !== 0x44 || header[2] !== 0x33) return
    const tagBodySize = ((header[6] & 0x7f) << 21) | ((header[7] & 0x7f) << 14) | ((header[8] & 0x7f) << 7) | (header[9] & 0x7f)
    if (tagBodySize > MAX_TAG_BYTES) return
    let tag = header
    if (tagBodySize) {
      const tagResponse = await fetch(url, { credentials: 'same-origin', headers: { Range: 'bytes=10-' + (9 + tagBodySize) }, signal: signal })
      if (tagResponse.status !== 206) return
      const body = new Uint8Array(await tagResponse.arrayBuffer())
      if (signal.aborted || body.length !== tagBodySize) return
      tag = new Uint8Array(10 + body.length)
      tag.set(header)
      tag.set(body, 10)
    }
    return parseId3Cover(tag)
  }

  function prepareStageHost(host) {
    host.style.display = 'flex'
    host.style.flexDirection = 'column'
    host.style.alignItems = 'stretch'
    host.style.justifyContent = 'center'
    host.style.minWidth = '0'
    host.style.minHeight = '0'
  }

  function layoutVideoFrame(host, root, media) {
    const stageW = host.clientWidth
    const stageH = host.clientHeight
    const actions = root.querySelector('.player-actions')
    const actionsH = actions ? actions.offsetHeight : 0
    const available = Math.max(0, stageH - actionsH)
    const mode = videoFitMode(media.videoWidth || 0, media.videoHeight || 0, stageW, available)
    const skin = root.querySelector('video-skin')
    root.classList.toggle('vmops-fit-stage', mode !== 'frame')
    root.classList.toggle('vmops-fit-frame', mode === 'frame')
    root.style.width = '100%'
    root.style.maxHeight = '100%'
    if (mode === 'frame' && skin && stageW > 0 && media.videoWidth > 0) {
      const height = Math.min(available, stageW * media.videoHeight / media.videoWidth)
      skin.style.flex = '0 0 auto'
      skin.style.height = Math.max(1, Math.round(height)) + 'px'
      root.style.flex = '0 0 auto'
      root.style.height = 'auto'
      return
    }
    if (skin) {
      skin.style.flex = ''
      skin.style.height = ''
    }
    root.style.flex = '1 1 auto'
    root.style.height = '100%'
  }

  function mountMediaPlayer(host, options) {
    if (!host || !options || (options.kind !== 'audio' && options.kind !== 'video')) throw new Error('media preview unavailable')
    const audio = options.kind === 'audio'
    const playerTag = audio ? 'audio-player' : 'video-player'
    const skinTag = audio ? 'audio-skin' : 'video-skin'
    if (!defined(playerTag) || !defined(skinTag) || !defined('media-i18n')) throw new Error('video.js unavailable')
    ensureStyle()
    prepareStageHost(host)
    const labels = Object.assign({}, DEFAULT_LABELS, options.labels || {})
    const lang = options.lang === 'en' ? 'en' : 'zh-CN'
    host.textContent = ''
    const root = document.createElement('div')
    root.className = 'media-preview ' + (audio ? 'audio-media-preview' : 'video-media-preview vmops-fit-stage')
    if (!audio) {
      host.style.overflow = 'hidden'
      root.style.setProperty('--media-object-fit', 'contain')
    }
    const bars = FALLBACK_BARS.map(function (height) { return '<span style="height:' + height + 'px"></span>' }).join('')
    let art = null
    if (audio) {
      art = document.createElement('div')
      art.className = 'audio-artwork'
      const slot = document.createElement('div')
      slot.className = 'audio-art-slot'
      slot.innerHTML = '<div class="audio-cover audio-cover-fallback" aria-hidden="true">' + bars + '</div>'
      const name = document.createElement('div')
      name.className = 'audio-file-name'
      name.textContent = options.fileName || ''
      const caption = document.createElement('p')
      caption.textContent = labels.audioPreview
      art.append(slot, name, caption)
      root.appendChild(art)
    }
    const i18n = document.createElement('media-i18n')
    i18n.setAttribute('lang', lang)
    const player = document.createElement(playerTag)
    const skin = document.createElement(skinTag)
    const media = document.createElement(audio ? 'audio' : 'video')
    media.preload = 'metadata'
    if (!audio) media.setAttribute('playsinline', '')
    // No fallback sentence inside the element. Chrome can paint that text
    // while the same element is already showing a frame.
    if (!audio && options.tracksHtml) media.insertAdjacentHTML('beforeend', options.tracksHtml)
    skin.appendChild(media)
    player.appendChild(skin)
    i18n.appendChild(player)
    root.appendChild(i18n)
    const statusNode = document.createElement('div')
    statusNode.className = 'media-status'
    statusNode.setAttribute('data-role', 'status')
    statusNode.setAttribute('role', 'status')
    statusNode.hidden = true
    root.appendChild(statusNode)
    if (options.actionsHtml) root.insertAdjacentHTML('beforeend', options.actionsHtml)
    host.appendChild(root)
    if (audio) keepAudioSeekVisible(skin)
    else mountVideoSeek(skin)

    const boost = document.createElement('div')
    boost.className = 'vmops-boost'
    boost.hidden = true
    boost.setAttribute('role', 'status')
    if (!audio) root.appendChild(boost)
    let endHold = function () {}
    let disposeScrub = function () {}
    if (!audio) {
      withShadow(skin, function (shadow) {
        const container = shadow.querySelector('media-container') || shadow
        endHold = mountHoldBoost(container, media, boost)
        disposeScrub = mountScrubPreview(root, shadow, media)
      })
    }

    let coverUrl = ''
    let dead = false
    let frameObserver = null
    function onFrame() {
      if (!dead) layoutVideoFrame(host, root, media)
    }
    if (!audio) {
      media.addEventListener('loadedmetadata', onFrame)
      media.addEventListener('resize', onFrame)
      if (typeof ResizeObserver !== 'undefined') {
        frameObserver = new ResizeObserver(onFrame)
        frameObserver.observe(host)
      }
      onFrame()
      requestAnimationFrame(onFrame)
    }
    let playSerial = 0
    let statusReason = ''
    let framed = false
    const coverAbort = new AbortController()
    const failureKind = audio ? 'audio' : 'video'
    const artSlot = art && art.querySelector('.audio-art-slot')

    function durationOf() {
      return Number.isFinite(media.duration) ? media.duration : 0
    }
    function showStatus(text, reason) {
      statusReason = text ? (reason || 'status') : ''
      statusNode.textContent = text || ''
      statusNode.hidden = !text
    }
    function noteFrame() {
      if (media.readyState >= 2) framed = true
    }
    function playbackSnapshot() {
      const readyState = Number(media.readyState) || 0
      return { readyState: framed ? Math.max(readyState, 2) : readyState, played: framed }
    }
    function dismissStockError() {
      const store = player.store
      const dismiss = store && store.dismissError
      if (typeof dismiss !== 'function') return
      try { dismiss() } catch { /* stock dialog is optional */ }
    }
    function dismissStockErrorSoon() {
      queueMicrotask(function () {
        if (!dead) dismissStockError()
      })
    }
    function showFault(error) {
      const mediaError = media.error
      if (mediaError && mediaError.code === 4 && !unsupportedProven(mediaError, playbackSnapshot())) {
        const other = error && error !== mediaError ? error : null
        if (other && other.name && other.name !== 'NotSupportedError' && other.code !== 4) {
          showStatus(mediaFailureText(other, labels, failureKind), 'play')
          dismissStockErrorSoon()
          return
        }
        if (statusReason === 'media') showStatus('')
        dismissStockErrorSoon()
        return
      }
      const fromMedia = mediaError ? mediaFailureText(mediaError, labels, failureKind) : ''
      if (fromMedia) {
        showStatus(fromMedia, 'media')
        dismissStockErrorSoon()
        return
      }
      showStatus(mediaFailureText(error, labels, failureKind), 'play')
      dismissStockErrorSoon()
    }
    function playbackHasPicture() {
      return !media.paused && media.readyState >= 2
    }
    function clearRecoverableStatus() {
      noteFrame()
      const code = media.error && media.error.code
      if (playbackHasPicture() && code !== 1 && code !== 2 && code !== 3) {
        showStatus('')
        dismissStockErrorSoon()
        return
      }
      if (code === 4 && !unsupportedProven(media.error, playbackSnapshot())) {
        showStatus('')
        dismissStockErrorSoon()
        return
      }
      if (code) {
        showFault(media.error)
        return
      }
      showStatus('')
    }
    function noteMetadata() {
      noteFrame()
      const code = media.error && media.error.code
      if (code === 1 || code === 2 || code === 3 || (code === 4 && unsupportedProven(media.error, playbackSnapshot()))) {
        showFault(media.error)
        return
      }
      if (code === 4) {
        showStatus('')
        dismissStockErrorSoon()
        return
      }
      if (Number.isFinite(media.duration)) showStatus('')
      else showStatus(labels.videoDurationUnknown, 'duration')
    }
    function showFallbackArt() {
      if (!artSlot) return
      if (coverUrl) URL.revokeObjectURL(coverUrl)
      coverUrl = ''
      artSlot.innerHTML = '<div class="audio-cover audio-cover-fallback" aria-hidden="true">' + bars + '</div>'
    }
    function showCover(blob) {
      if (dead || !artSlot || !blob) return
      if (coverUrl) URL.revokeObjectURL(coverUrl)
      coverUrl = URL.createObjectURL(blob)
      const img = document.createElement('img')
      img.className = 'audio-cover'
      img.alt = labels.embeddedCover
      img.src = coverUrl
      img.addEventListener('error', showFallbackArt)
      artSlot.textContent = ''
      artSlot.appendChild(img)
    }
    function onShiftSeek(event) {
      const action = mediaKeyAction(event)
      if (!action || action.type !== 'skip') return
      const next = clampTime((media.currentTime || 0) + (action.seconds || 0), durationOf())
      if (next == null) return
      event.preventDefault()
      try { media.currentTime = next } catch { /* seek can throw before metadata */ }
    }
    const nativePlay = typeof media.play === 'function' ? media.play.bind(media) : null
    if (nativePlay) {
      media.play = function () {
        const serial = ++playSerial
        let pending
        try {
          pending = nativePlay()
        } catch (err) {
          showFault(err)
          throw err
        }
        if (pending && typeof pending.then === 'function') {
          pending.then(function () {
            if (dead || serial !== playSerial) return
            clearRecoverableStatus()
          }, function (err) {
            if (dead || serial !== playSerial) return
            if (err && err.name === 'AbortError') return
            if (err && err.name === 'NotAllowedError' && typeof options.onPlayBlocked === 'function') {
              options.onPlayBlocked()
              return
            }
            showFault(err || media.error)
          })
        }
        return pending
      }
    }

    player.addEventListener('keydown', onShiftSeek)
    media.addEventListener('loadedmetadata', noteMetadata)
    media.addEventListener('durationchange', function () {
      if (media.error && media.error.code === 4 && !unsupportedProven(media.error, playbackSnapshot())) {
        if (statusReason === 'media') showStatus('')
        dismissStockErrorSoon()
      } else if (media.error || statusReason === 'play' || statusReason === 'media') return
      if (Number.isFinite(media.duration) && statusReason !== 'play' && statusReason !== 'media') showStatus('')
    })
    media.addEventListener('error', function () {
      if (media.error && media.error.code === 4 && !unsupportedProven(media.error, playbackSnapshot())) {
        if (statusReason === 'media') showStatus('')
        dismissStockErrorSoon()
        return
      }
      showFault(media.error)
    })
    media.addEventListener('loadeddata', function () {
      noteFrame()
      if (media.error && media.error.code === 4 && !unsupportedProven(media.error, playbackSnapshot())) {
        if (statusReason === 'media' || statusReason === 'loading') showStatus('')
        dismissStockErrorSoon()
      }
    })
    media.addEventListener('playing', function () {
      noteFrame()
      clearRecoverableStatus()
    })
    // Assign src after the element is connected and listeners exist. Phone
    // Chrome can stick code 4 on a video whose src was set while detached.
    media.src = options.url
    if (media.error && (media.error.code !== 4 || unsupportedProven(media.error, playbackSnapshot()))) showFault(media.error)
    else if (media.readyState >= 1) noteMetadata()
    else showStatus(audio ? labels.audioLoading : labels.videoLoading, 'loading')
    if (audio && isMp3Name(options.fileName)) {
      loadMp3Cover(options.url, coverAbort.signal).then(function (cover) {
        if (!dead && cover) showCover(cover)
      }).catch(function () {})
    }

    return function dispose() {
      if (dead) return
      dead = true
      if (frameObserver) frameObserver.disconnect()
      endHold()
      disposeScrub()
      coverAbort.abort()
      if (skin.__vmopsAudioSeekObserver) skin.__vmopsAudioSeekObserver.disconnect()
      player.removeEventListener('keydown', onShiftSeek)
      if (coverUrl) URL.revokeObjectURL(coverUrl)
      coverUrl = ''
      try { media.pause() } catch { /* already gone */ }
      media.removeAttribute('src')
      try { media.load() } catch { /* already gone */ }
      host.textContent = ''
    }
  }

  globalThis.VmopsMediaPreview = {
    parseId3Cover: parseId3Cover,
    ID3_MAX_TAG_BYTES: MAX_TAG_BYTES,
    timeLabel: timeLabel,
    durationText: durationText,
    mediaFailureText: mediaFailureText,
    unsupportedProven: unsupportedProven,
    clampTime: clampTime,
    mediaKeyAction: mediaKeyAction,
    isMp3Name: isMp3Name,
    videoFitMode: videoFitMode,
    mountMediaPlayer: mountMediaPlayer,
    previewHostCss: previewHostCss,
  }
})()
