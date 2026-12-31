import '@videojs/html/i18n'
import '@videojs/html/i18n/locales/zh-CN/register'
import '@videojs/html/video/player'
import '@videojs/html/video/skin'
import '@videojs/html/audio/player'
import '@videojs/html/audio/skin'
import '@videojs/html/ui/seek-button'
import './mediaPreviewRuntime.js'

export interface MediaPreviewLabels {
  audioPreview: string
  embeddedCover: string
  videoUnsupported: string
  audioUnsupported: string
  videoLoading: string
  audioLoading: string
  videoNetwork: string
  audioNetwork: string
  videoDecode: string
  audioDecode: string
  videoAborted: string
  audioAborted: string
  videoPlayFailed: string
  videoGesture: string
  videoDurationUnknown: string
}

export interface MountMediaPlayerOptions {
  url: string
  kind: 'audio' | 'video'
  fileName: string
  lang?: string
  labels?: Partial<MediaPreviewLabels>
  tracksHtml?: string
  actionsHtml?: string
  onPlayBlocked?: () => void
}

export interface MediaKeyEvent {
  key?: string
  shiftKey?: boolean
  target?: { matches?: (selector: string) => boolean } | null
}

interface MediaPreviewApi {
  parseId3Cover: (tag: Uint8Array) => Blob | undefined
  ID3_MAX_TAG_BYTES: number
  timeLabel: (value: number) => string
  durationText: (value: number) => string
  mediaFailureText: (error: { code?: number; name?: string } | null | undefined, labels?: Partial<MediaPreviewLabels>, kind?: 'audio' | 'video') => string
  unsupportedProven: (error: { code?: number; name?: string } | null | undefined, media?: { readyState?: number; played?: boolean } | null) => boolean
  clampTime: (value: number, duration: number) => number | null
  mediaKeyAction: (event: MediaKeyEvent) => { type: 'skip'; seconds?: number } | null
  isMp3Name: (fileName: string) => boolean
  videoFitMode: (videoWidth: number, videoHeight: number, stageWidth: number, stageHeight: number) => 'stage' | 'frame'
  mountMediaPlayer: (host: HTMLElement, options: MountMediaPlayerOptions) => () => void
  previewHostCss: () => string
}

const api = (globalThis as typeof globalThis & { VmopsMediaPreview?: MediaPreviewApi }).VmopsMediaPreview
if (!api) throw new Error('media preview runtime missing')

export const parseId3Cover = api.parseId3Cover
export const ID3_MAX_TAG_BYTES = api.ID3_MAX_TAG_BYTES
export const timeLabel = api.timeLabel
export const durationText = api.durationText
export const mediaFailureText = api.mediaFailureText
export const unsupportedProven = api.unsupportedProven
export const clampTime = api.clampTime
export const mediaKeyAction = api.mediaKeyAction
export const isMp3Name = api.isMp3Name
export const videoFitMode = api.videoFitMode
export const mountMediaPlayer = api.mountMediaPlayer
export const previewHostCss = api.previewHostCss
