<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import { previewKind, type FilePreviewKind } from './filePreview'
import { toApiFilePath } from './fileTypes'
import { mountMediaPlayer } from './mediaPreview'
import OfficePreview from './OfficePreview.vue'
import PdfPreview from './PdfPreview.vue'

const props = defineProps<{ path: string; kind?: FilePreviewKind; rootId?: string }>()
const { t, locale } = useI18n()
interface Sheet { name: string; rows: string[][] }
const loading = ref(false), error = ref(''), sheets = ref<Sheet[]>([]), activeSheet = ref(0)
const mediaHost = ref<HTMLElement>()
let worker: Worker | undefined, generation = 0
let disposeMedia: (() => void) | undefined
const kind = computed(() => props.kind ?? previewKind(props.path))
function sheetError(code: string): string {
  if (code === 'SHEET_TOO_MANY') return t('preview.sheetTooMany')
  if (code.startsWith('SHEET_CELLS:')) return t('preview.sheetCells', { name: code.slice('SHEET_CELLS:'.length) })
  if (code === 'SHEET_UNAVAILABLE') return t('preview.sheetUnavailable')
  return code
}
const requestPath = computed(() => toApiFilePath(props.rootId ?? '', props.path))
const mediaUrl = computed(() => `/api/files/preview?path=${encodeURIComponent(requestPath.value)}`)
const isMedia = computed(() => kind.value === 'audio' || kind.value === 'video')

function releaseMedia() {
  disposeMedia?.()
  disposeMedia = undefined
}
function renderMedia() {
  releaseMedia()
  const host = mediaHost.value
  if (!host || !isMedia.value) return
  disposeMedia = mountMediaPlayer(host, {
    url: mediaUrl.value,
    kind: kind.value === 'video' ? 'video' : 'audio',
    fileName: props.path.split('/').at(-1) || props.path,
    lang: locale.value === 'en' ? 'en' : 'zh-CN',
    labels: {
      audioPreview: t('preview.mediaAudioPreview'),
      embeddedCover: t('preview.mediaEmbeddedCover'),
      videoUnsupported: t('preview.videoUnsupported'),
      audioUnsupported: t('preview.audioUnsupported'),
      videoLoading: t('preview.videoLoading'),
      audioLoading: t('preview.audioLoading'),
      videoNetwork: t('preview.videoNetwork'),
      audioNetwork: t('preview.audioNetwork'),
      videoDecode: t('preview.videoDecode'),
      audioDecode: t('preview.audioDecode'),
      videoAborted: t('preview.videoAborted'),
      audioAborted: t('preview.audioAborted'),
      videoPlayFailed: t('preview.videoPlayFailed'),
      videoGesture: t('preview.videoGesture'),
      videoDurationUnknown: t('preview.videoDurationUnknown'),
    },
  })
}

function stopWorker() { worker?.terminate(); worker = undefined }
async function loadSheet() {
  const current = ++generation
  stopWorker(); loading.value = true; error.value = ''; sheets.value = []; activeSheet.value = 0
  try {
    const response = await fetch(`/api/files/download?path=${encodeURIComponent(requestPath.value)}`, { credentials: 'same-origin', signal: AbortSignal.timeout(30_000) })
    if (!response.ok) throw new Error((await response.json()).error?.message || t('preview.sheetReadFailed'))
    const maxBytes = 16 * 1024 * 1024
    if (Number(response.headers.get('content-length')) > maxBytes) throw new Error(t('preview.sheetLimit'))
    const buffer = await response.arrayBuffer()
    if (buffer.byteLength > maxBytes) throw new Error(t('preview.sheetLimit'))
    if (current !== generation) return
    worker = new Worker(new URL('./xlsx.worker.ts', import.meta.url), { type: 'module' })
    const currentWorker = worker
    const result = await new Promise<{ sheets?: Sheet[]; error?: string }>((resolve, reject) => {
      const timer = window.setTimeout(() => reject(new Error(t('preview.sheetParseTimeout'))), 10_000)
      currentWorker.onmessage = event => { window.clearTimeout(timer); resolve(event.data) }
      currentWorker.onerror = () => { window.clearTimeout(timer); reject(new Error(t('preview.sheetParseFailed'))) }
      currentWorker.postMessage(buffer, [buffer])
    })
    if (current !== generation) return
    if (result.error) throw new Error(sheetError(result.error))
    sheets.value = result.sheets || []
  } catch (caught) {
    if (current === generation) error.value = caught instanceof Error ? caught.message : t('preview.sheetUnavailable')
  } finally {
    if (current === generation) loading.value = false
    stopWorker()
  }
}
watch(() => [requestPath.value, kind.value] as const, ([, nextKind]) => {
  if (nextKind === 'spreadsheet') void loadSheet()
}, { immediate: true })
watch(() => [requestPath.value, kind.value, locale.value] as const, async () => {
  await nextTick()
  if (isMedia.value) renderMedia()
  else releaseMedia()
}, { immediate: true })
onBeforeUnmount(() => { generation++; stopWorker(); releaseMedia() })
</script>

<template>
  <div class="preview-surface">
    <div v-if="kind === 'image'" class="image-preview"><img :src="mediaUrl" :alt="path.split('/').at(-1) || t('preview.imagePreview')" /></div>
    <div v-else-if="isMedia" ref="mediaHost" class="media-host"></div>
    <PdfPreview v-else-if="kind === 'pdf'" :path="requestPath" />
    <div v-else-if="kind === 'spreadsheet'" class="sheet-preview">
      <div v-if="sheets.length" class="sheet-tabs" role="tablist" :aria-label="t('preview.sheet')"><button v-for="(sheet, index) in sheets" :key="sheet.name" role="tab" :aria-selected="activeSheet === index" :class="{ active: activeSheet === index }" @click="activeSheet = index">{{ sheet.name }}</button></div>
      <p v-if="loading" class="preview-message">{{ t('preview.readingSheet') }}</p><p v-else-if="error" class="preview-message" role="alert">{{ error }}</p>
      <p v-else-if="sheets[activeSheet] && sheets[activeSheet].rows.length > 500" class="preview-limit">{{ t('preview.sheetTruncated') }}</p>
      <div v-if="sheets[activeSheet]" class="sheet-table-wrap"><table><tbody><tr v-for="(row, rowIndex) in sheets[activeSheet].rows" :key="rowIndex"><td v-for="(cell, columnIndex) in row" :key="columnIndex">{{ cell }}</td></tr></tbody></table></div>
    </div>
    <OfficePreview v-else-if="kind === 'word' || kind === 'presentation'" :path="requestPath" :kind="kind" />
    <div v-else-if="kind === 'legacy-office'" class="preview-message" role="status"><p>{{ t('preview.legacyOffice') }}</p><a :href="`/api/files/download?path=${encodeURIComponent(requestPath)}`" :download="path.split('/').at(-1)">{{ t('preview.downloadFile') }}</a></div>
    <p v-else class="preview-message">{{ t('preview.noPreview') }}</p>
  </div>
</template>

<style scoped>
.preview-surface{display:flex;flex-direction:column;flex:1;min-height:0;min-width:0;overflow:hidden;background:#f5f7f6}
.image-preview{display:flex;align-items:center;justify-content:center;overflow:auto;flex:1;padding:20px;background:#202725}
.image-preview img{display:block;max-width:100%;max-height:100%;object-fit:contain}
.media-host{display:flex;flex:1 1 0%;flex-direction:column;min-width:0;min-height:0;overflow:hidden}
.sheet-preview{display:flex;flex-direction:column;min-width:0;min-height:0;flex:1;background:white}
.sheet-tabs{display:flex;gap:5px;padding:8px 12px;border-bottom:1px solid #e4ebe8;overflow:auto}
.sheet-tabs button{padding:7px 12px;border-radius:5px;color:#70857d;white-space:nowrap;font-size:11px}
.sheet-tabs button.active{background:#eaf4ef;color:#24745f}
.sheet-table-wrap{overflow:auto;flex:1}
.sheet-table-wrap table{border-collapse:collapse;min-width:100%;font-size:11px;color:#42564f}
.sheet-table-wrap td{border:1px solid #e2e8e5;padding:6px 10px;max-width:360px;white-space:pre-wrap;overflow-wrap:anywhere;vertical-align:top}
.preview-message,.preview-limit{margin:18px 22px;color:#7c8d86;font-size:12px}
.preview-limit{margin:8px 14px;font-size:10px}
.preview-message a{color:#277761}
</style>
