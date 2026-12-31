<script setup lang="ts">
import { onBeforeUnmount, ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import workerUrl from 'pdfjs-dist/build/pdf.worker.min.mjs?url'
import type { PDFDocumentLoadingTask, PDFDocumentProxy, RenderTask } from 'pdfjs-dist'

const props = defineProps<{ path: string }>()
const { t } = useI18n()
const canvas = ref<HTMLCanvasElement>(), viewport = ref<HTMLElement>()
const loading = ref(false), rendering = ref(false), error = ref(''), pageNumber = ref(1), pageCount = ref(0)
let generation = 0
let loadingTask: PDFDocumentLoadingTask | undefined
let pdf: PDFDocumentProxy | undefined
let renderTask: RenderTask | undefined

function stop() {
  renderTask?.cancel()
  renderTask = undefined
  void loadingTask?.destroy()
  loadingTask = undefined
  void pdf?.destroy()
  pdf = undefined
}

async function renderPage(current: number) {
  if (!pdf || !canvas.value || !viewport.value) return
  renderTask?.cancel()
  rendering.value = true
  error.value = ''
  try {
    const page = await pdf.getPage(pageNumber.value)
    if (current !== generation || !canvas.value || !viewport.value) return
    const base = page.getViewport({ scale: 1 })
    const scale = Math.min(2, Math.max(0.1, (viewport.value.clientWidth - 40) / base.width))
    const pageViewport = page.getViewport({ scale })
    const outputScale = Math.min(window.devicePixelRatio || 1, 2)
    const target = canvas.value
    target.width = Math.ceil(pageViewport.width * outputScale)
    target.height = Math.ceil(pageViewport.height * outputScale)
    target.style.width = `${Math.ceil(pageViewport.width)}px`
    target.style.height = `${Math.ceil(pageViewport.height)}px`
    const context = target.getContext('2d')
    if (!context) throw new Error(t('preview.pdfCanvasFailed'))
    context.setTransform(outputScale, 0, 0, outputScale, 0, 0)
    const task = page.render({ canvas: target, canvasContext: context, viewport: pageViewport })
    renderTask = task
    await task.promise
  } catch (caught) {
    if (current === generation && !(caught instanceof Error && caught.name === 'RenderingCancelledException')) {
      error.value = caught instanceof Error ? caught.message : t('preview.pdfRenderFailed')
    }
  } finally {
    if (current === generation) rendering.value = false
  }
}

async function load() {
  const current = ++generation
  stop()
  loading.value = true
  error.value = ''
  pageNumber.value = 1
  pageCount.value = 0
  try {
    const pdfjs = await import('pdfjs-dist')
    pdfjs.GlobalWorkerOptions.workerSrc = workerUrl
    const task = pdfjs.getDocument({
      url: `/api/files/preview?path=${encodeURIComponent(props.path)}`,
      withCredentials: true,
      rangeChunkSize: 256 * 1024,
      maxImageSize: 16_777_216,
    })
    loadingTask = task
    const document = await task.promise
    loadingTask = undefined
    if (current !== generation) { await document.destroy(); return }
    if (document.numPages > 500) { await document.destroy(); throw new Error(t('preview.pdfPageLimit')) }
    pdf = document
    pageCount.value = document.numPages
    await renderPage(current)
  } catch (caught) {
    if (current === generation) error.value = caught instanceof Error ? caught.message : t('preview.pdfUnavailable')
  } finally {
    if (current === generation) loading.value = false
  }
}

function movePage(delta: number) {
  const next = pageNumber.value + delta
  if (next < 1 || next > pageCount.value || rendering.value) return
  pageNumber.value = next
  void renderPage(generation)
}

watch(() => props.path, () => { void load() }, { immediate: true })
onBeforeUnmount(() => { generation++; stop() })
</script>

<template>
  <div class="pdf-viewer">
    <div class="pdf-toolbar">
      <button :aria-label="t('preview.pdfPrev')" :disabled="loading || rendering || pageNumber <= 1" @click="movePage(-1)">{{ t('preview.pdfPrev') }}</button>
      <span aria-live="polite">{{ pageCount ? t('preview.pdfPageInfo', { page: pageNumber, count: pageCount }) : t('preview.pdfPreview') }}</span>
      <button :aria-label="t('preview.pdfNext')" :disabled="loading || rendering || pageNumber >= pageCount" @click="movePage(1)">{{ t('preview.pdfNext') }}</button>
    </div>
    <p v-if="loading" class="pdf-status" role="status">{{ t('preview.readingPdf') }}</p>
    <p v-else-if="error" class="pdf-status" role="alert">{{ error }}</p>
    <div ref="viewport" class="pdf-page-viewport"><canvas v-show="!loading && !error" ref="canvas" :aria-label="t('preview.pdfPage')" /></div>
  </div>
</template>

<style scoped>
.pdf-viewer{display:flex;flex:1;min-width:0;min-height:0;flex-direction:column;background:#e9eeec}.pdf-toolbar{display:flex;flex:none;align-items:center;justify-content:center;gap:14px;padding:7px 12px;border-bottom:1px solid #dbe4e0;background:#fff;color:#60766d;font-size:12px}.pdf-toolbar button{padding:5px 10px;border:1px solid #dbe5e0;border-radius:5px;color:#277761}.pdf-toolbar button:disabled{opacity:.4}.pdf-page-viewport{display:flex;flex:1;min-width:0;min-height:0;justify-content:center;overflow:auto;padding:20px}.pdf-page-viewport canvas{display:block;max-width:100%;height:auto;margin:auto;box-shadow:0 2px 16px #18372c24;background:#fff}.pdf-status{margin:18px 22px;color:#687e75;font-size:12px;text-align:center}
</style>
