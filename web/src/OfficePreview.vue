<script setup lang="ts">
import { onBeforeUnmount, ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import type { PptxViewer } from '@aiden0z/pptx-renderer'

const props = defineProps<{ path: string; kind: 'word' | 'presentation' }>()
const { t } = useI18n()
const root = ref<HTMLElement>(), loading = ref(false), error = ref('')
let generation = 0
let controller: AbortController | undefined
let viewer: PptxViewer | undefined

const MAX_FILE_BYTES = 16 * 1024 * 1024
const MAX_ZIP_ENTRIES = 1200
const MAX_ZIP_ENTRY_BYTES = 16 * 1024 * 1024
const MAX_ZIP_TOTAL_BYTES = 96 * 1024 * 1024

function dispose() {
  viewer?.destroy()
  viewer = undefined
  root.value?.replaceChildren()
}

async function checkWordArchive(buffer: ArrayBuffer) {
  const JSZip = (await import('jszip')).default
  const zip = await JSZip.loadAsync(buffer, { checkCRC32: false, createFolders: false })
  const files = Object.entries(zip.files).filter(([, entry]) => !entry.dir)
  if (files.length > MAX_ZIP_ENTRIES) throw new Error(t('preview.officeTooMany'))
  let total = 0
  for (const [name, entry] of files) {
    const size = (entry as unknown as { _data?: { uncompressedSize?: number } })._data?.uncompressedSize
    if (!Number.isSafeInteger(size) || size! < 0 || size! > MAX_ZIP_ENTRY_BYTES) throw new Error(t('preview.officeEntryTooLarge'))
    total += size!
    if (total > MAX_ZIP_TOTAL_BYTES) throw new Error(t('preview.officeInflated'))
    if (name.startsWith('/') || name.split('/').includes('..')) throw new Error(t('preview.officeInvalidPath'))
  }
  if (!zip.files['word/document.xml']) throw new Error(t('preview.officeInvalidDocx'))
}

async function loadPreview() {
  const current = ++generation
  controller?.abort()
  controller = new AbortController()
  dispose()
  loading.value = true
  error.value = ''
  try {
    const response = await fetch(`/api/files/download?path=${encodeURIComponent(props.path)}`, {
      credentials: 'same-origin',
      signal: controller.signal,
    })
    if (!response.ok) {
      const result = await response.json().catch(() => undefined)
      throw new Error(result?.error?.message || t('preview.officeReadFailed'))
    }
    if (Number(response.headers.get('content-length')) > MAX_FILE_BYTES) throw new Error(t('preview.officeLimit'))
    const buffer = await response.arrayBuffer()
    if (buffer.byteLength > MAX_FILE_BYTES) throw new Error(t('preview.officeLimit'))
    if (current !== generation || !root.value) return

    if (props.kind === 'presentation') {
      const { PptxViewer, RECOMMENDED_ZIP_LIMITS } = await import('@aiden0z/pptx-renderer')
      if (current !== generation || !root.value) return
      viewer = await PptxViewer.open(buffer, root.value, {
        lazySlides: true,
        lazyMedia: true,
        pdfjs: false,
        zipLimits: {
          ...RECOMMENDED_ZIP_LIMITS,
          maxEntries: MAX_ZIP_ENTRIES,
          maxEntryUncompressedBytes: MAX_ZIP_ENTRY_BYTES,
          maxTotalUncompressedBytes: MAX_ZIP_TOTAL_BYTES,
          maxMediaBytes: MAX_ZIP_TOTAL_BYTES,
          maxConcurrency: 4,
        },
        listOptions: { windowed: true, initialSlides: 4, batchSize: 4 },
      })
    } else {
      await checkWordArchive(buffer)
      if (current !== generation || !root.value) return
      const { renderAsync } = await import('docx-preview')
      await renderAsync(buffer, root.value, root.value, {
        className: 'docx',
        renderAltChunks: false,
        renderChanges: false,
        renderComments: false,
        useBase64URL: true,
      })
    }
    if (current !== generation) dispose()
  } catch (caught) {
    if (current === generation && !controller?.signal.aborted) error.value = caught instanceof Error ? caught.message : t('preview.officeUnavailable')
  } finally {
    if (current === generation) loading.value = false
  }
}

function blockExternalLinks(event: MouseEvent) {
  const target = event.target
  if (target instanceof Element && target.closest('a')) {
    event.preventDefault()
    event.stopPropagation()
  }
}

watch(() => [props.path, props.kind] as const, () => { void loadPreview() }, { immediate: true })
onBeforeUnmount(() => {
  generation++
  controller?.abort()
  dispose()
})
</script>

<template>
  <div class="office-preview">
    <p v-if="loading" class="office-preview-status" role="status">{{ t('preview.officeParsing') }}</p>
    <p v-else-if="error" class="office-preview-status" role="alert">{{ error }}</p>
    <div ref="root" class="office-preview-content" :class="{ 'word-preview-content': kind === 'word' }" @click.capture="blockExternalLinks" />
  </div>
</template>

<style>
.office-preview{display:flex;position:relative;flex:1;min-width:0;min-height:0;overflow:hidden;background:#eef1f0}.office-preview-status{position:absolute;z-index:1;top:12px;left:50%;transform:translateX(-50%);margin:0;padding:8px 12px;border:1px solid #dbe5e0;border-radius:6px;background:#fff;color:#657970;font-size:12px}.office-preview-content{flex:1;min-width:0;min-height:0;overflow:auto;padding:24px}.word-preview-content{background:#e9eeec}.word-preview-content .docx-wrapper{padding:0;background:transparent}.word-preview-content .docx{margin:0 auto 18px;box-shadow:0 2px 14px #213c301c}
</style>
