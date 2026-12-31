<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref } from 'vue'
import { useI18n } from 'vue-i18n'
import { ChevronLeft, ChevronRight, CircleAlert, RefreshCw, Search } from '@lucide/vue'
import { ApiError, getAudit } from '../api'
import { createLatestRequestRunner } from '../history'
import type { AuditQuery, AuditResult } from '../types'
import { AUDIT_OPERATIONS, AUDIT_OUTCOMES, AUDIT_PAGE_SIZE, auditOperationLabel, auditOutcomeLabel, auditOutcomeTone, auditPathSummary, auditQueryUrl, auditTimeLabel } from './audit'

const emit = defineEmits<{ expired: [] }>()
const { t } = useI18n()
const pageSize = AUDIT_PAGE_SIZE
const initialTo = new Date(Math.floor(Date.now() / 60_000) * 60_000 + 60_000)
const initialFrom = new Date(initialTo.getTime() - 24 * 60 * 60 * 1000)
const localInput = (date: Date) => new Date(date.getTime() - date.getTimezoneOffset() * 60_000).toISOString().slice(0, 16)
const from = ref(localInput(initialFrom))
const to = ref(localInput(initialTo))
const operation = ref('')
const outcome = ref('')
const result = ref<AuditResult | null>(null)
const loading = ref(false)
const error = ref('')
const pageCursors = ref<Array<number | undefined>>([undefined])
const pageNumber = () => pageCursors.value.length
const runner = createLatestRequestRunner()

function queryFor(cursor: number | undefined): AuditQuery | null {
  const fromMs = new Date(from.value).getTime()
  const toMs = new Date(to.value).getTime()
  if (!Number.isFinite(fromMs) || !Number.isFinite(toMs) || fromMs > toMs) return null
  return {
    from: fromMs,
    to: toMs,
    limit: pageSize,
    ...(cursor ? { cursor } : {}),
    ...(operation.value ? { operation: operation.value } : {}),
    ...(outcome.value ? { outcome: outcome.value } : {}),
  }
}

function loadPage(cursor: number | undefined) {
  const query = queryFor(cursor)
  if (!query) {
    runner.cancel()
    loading.value = false
    result.value = null
    error.value = t('auditUi.invalidRange')
    return
  }

  loading.value = true
  result.value = null
  error.value = ''
  void runner.run(signal => getAudit(auditQueryUrl(query), signal), {
    success: value => { result.value = value },
    failure: caught => {
      if (caught instanceof ApiError && caught.status === 401) {
        emit('expired')
        return
      }
      error.value = caught instanceof Error ? caught.message : t('auditUi.unavailable')
    },
    finally: () => { loading.value = false },
  })
}

function search() {
  pageCursors.value = [undefined]
  loadPage(undefined)
}

function retry() {
  loadPage(pageCursors.value.at(-1))
}

function previousPage() {
  if (pageCursors.value.length <= 1) return
  pageCursors.value.pop()
  loadPage(pageCursors.value.at(-1))
}

function nextPage() {
  const cursor = result.value?.next_cursor
  if (cursor == null) return
  pageCursors.value.push(cursor)
  loadPage(cursor)
}

onMounted(search)
onBeforeUnmount(() => runner.cancel())
</script>

<template>
  <section class="audit-panel" :aria-label="t('auditUi.title')">
    <form class="audit-filters" :aria-label="t('auditUi.filter')" @submit.prevent="search">
      <label class="audit-filter"><span>{{ t('auditUi.from') }}</span><input v-model="from" :aria-label="t('auditUi.fromAria')" type="datetime-local" step="60"></label>
      <label class="audit-filter"><span>{{ t('auditUi.to') }}</span><input v-model="to" :aria-label="t('auditUi.toAria')" type="datetime-local" step="60"></label>
      <label class="audit-filter"><span>{{ t('auditUi.operation') }}</span><select v-model="operation" :aria-label="t('auditUi.filterOp')"><option value="">{{ t('auditUi.allOps') }}</option><option v-for="op in AUDIT_OPERATIONS" :key="op" :value="op">{{ auditOperationLabel(op) }}</option></select></label>
      <label class="audit-filter"><span>{{ t('auditUi.outcome') }}</span><select v-model="outcome" :aria-label="t('auditUi.filterOutcome')"><option value="">{{ t('auditUi.allOutcomes') }}</option><option v-for="item in AUDIT_OUTCOMES" :key="item" :value="item">{{ auditOutcomeLabel(item) }}</option></select></label>
      <button class="btn btn-primary audit-search" type="submit"><Search :size="16" aria-hidden="true" />{{ t('auditUi.query') }}</button>
    </form>

    <div class="audit-content" aria-live="polite" :aria-busy="loading">
      <p v-if="loading" class="audit-state" role="status">{{ t('auditUi.loading') }}</p>
      <div v-else-if="error" class="audit-error" role="alert"><CircleAlert :size="17" /><span>{{ error }}</span><button class="btn btn-sm" type="button" @click="retry"><RefreshCw :size="14" />{{ t('auditUi.retry') }}</button></div>
      <p v-else-if="!result?.items.length" class="audit-state audit-empty">{{ t('auditUi.empty') }}</p>
      <template v-else>
        <div class="audit-table-wrap">
          <table class="audit-table">
            <thead><tr><th scope="col">{{ t('auditUi.time') }}</th><th scope="col">{{ t('auditUi.operation') }}</th><th scope="col">{{ t('auditUi.path') }}</th><th scope="col">{{ t('auditUi.actor') }}</th><th scope="col">{{ t('auditUi.outcome') }}</th></tr></thead>
            <tbody>
              <tr v-for="item in result.items" :key="item.sequence">
                <td><time :datetime="new Date(item.at_unix_ms).toISOString()">{{ auditTimeLabel(item.at_unix_ms) }}</time></td>
                <td><span class="audit-value">{{ auditOperationLabel(item.operation) }}</span></td>
                <td><span class="audit-path" :title="auditPathSummary(item)">{{ auditPathSummary(item) }}</span></td>
                <td><span class="audit-actor">{{ item.actor }}</span></td>
                <td><span class="audit-outcome" :class="`tone-${auditOutcomeTone(item.outcome)}`">{{ auditOutcomeLabel(item.outcome) }}</span></td>
              </tr>
            </tbody>
          </table>
        </div>
        <ul class="audit-cards" :aria-label="t('auditUi.list')">
          <li v-for="item in result.items" :key="item.sequence" class="audit-card">
            <time :datetime="new Date(item.at_unix_ms).toISOString()">{{ auditTimeLabel(item.at_unix_ms) }}</time>
            <dl>
              <div><dt>{{ t('auditUi.operation') }}</dt><dd>{{ auditOperationLabel(item.operation) }}</dd></div>
              <div><dt>{{ t('auditUi.path') }}</dt><dd><span class="audit-path" :title="auditPathSummary(item)">{{ auditPathSummary(item) }}</span></dd></div>
              <div><dt>{{ t('auditUi.actor') }}</dt><dd>{{ item.actor }}</dd></div>
              <div><dt>{{ t('auditUi.outcome') }}</dt><dd><span class="audit-outcome" :class="`tone-${auditOutcomeTone(item.outcome)}`">{{ auditOutcomeLabel(item.outcome) }}</span></dd></div>
            </dl>
          </li>
        </ul>
      </template>
    </div>

    <footer class="audit-pagination" :aria-label="t('auditUi.pagination')">
      <span>{{ result ? t('auditUi.pageInfo', { n: result.items.length, page: pageNumber() }) : t('auditUi.pageMax', { n: pageSize }) }}</span>
      <div><button class="btn btn-sm" type="button" :aria-label="t('auditUi.prevAria')" :disabled="loading || pageCursors.length <= 1" @click="previousPage"><ChevronLeft :size="16" />{{ t('auditUi.prev') }}</button><button class="btn btn-sm" type="button" :aria-label="t('auditUi.nextAria')" :disabled="loading || !result?.next_cursor" @click="nextPage">{{ t('auditUi.next') }}<ChevronRight :size="16" /></button></div>
    </footer>
    <p class="audit-privacy">{{ t('auditUi.privacy') }}</p>
  </section>
</template>

<style scoped>
.audit-panel { min-width: 0; overflow: hidden; border: 1px solid var(--color-line); border-radius: 14px; background: var(--color-surface); }
.audit-filters { display: grid; grid-template-columns: minmax(190px, 1.2fr) minmax(190px, 1.2fr) minmax(140px, .8fr) minmax(130px, .7fr) auto; align-items: end; gap: 12px; padding: 18px; border-bottom: 1px solid var(--color-line); }
.audit-filter { display: grid; min-width: 0; gap: 7px; color: var(--color-muted); font-size: 12px; font-weight: 600; }
.audit-filter input, .audit-filter select { width: 100%; min-width: 0; height: 40px; padding: 0 10px; border: 1px solid var(--color-line-strong); border-radius: 8px; color: var(--color-text-strong); background: var(--color-surface); font: inherit; font-size: 13px; }
.audit-filter input:focus-visible, .audit-filter select:focus-visible { outline: 3px solid var(--color-focus); outline-offset: 2px; }
.audit-content { min-height: 140px; }
.audit-state { display: grid; min-height: 140px; place-items: center; margin: 0; padding: 24px; color: var(--color-muted); font-size: 14px; text-align: center; }
.audit-error { display: flex; min-height: 140px; align-items: center; justify-content: center; gap: 10px; padding: 24px; color: var(--color-danger); font-size: 14px; text-align: left; }
.audit-table-wrap { overflow-x: auto; }
.audit-table { width: 100%; border-collapse: collapse; text-align: left; }
.audit-table th, .audit-table td { padding: 15px 20px; border-bottom: 1px solid var(--color-line-soft); }
.audit-table th { color: var(--color-muted); background: var(--color-surface-muted); font-size: 12px; font-weight: 600; }
.audit-table td { color: var(--color-text-strong); font-size: 13px; }
.audit-table tbody tr:last-child td { border-bottom: 0; }
.audit-table time, .audit-card time { color: var(--color-muted-strong); font-variant-numeric: tabular-nums; }
.audit-value { font-weight: 600; }
.audit-path { display: inline-block; max-width: 260px; color: var(--color-muted); font-size: 12px; white-space: nowrap; overflow: hidden; text-overflow: ellipsis; direction: rtl; text-align: left; vertical-align: bottom; }
.audit-actor { font-size: 12px; color: var(--color-muted); }
.audit-outcome { display: inline-flex; padding: 4px 9px; border-radius: 999px; color: var(--color-muted-strong); background: var(--color-surface-muted); font-size: 12px; font-weight: 600; white-space: nowrap; }
.tone-success { color: var(--color-success); background: var(--color-success-soft); }
.tone-failure { color: var(--color-danger); background: var(--color-danger-soft); }
.audit-cards { display: none; margin: 0; padding: 0; list-style: none; }
.audit-card { display: grid; gap: 12px; padding: 16px; border-bottom: 1px solid var(--color-line-soft); font-size: 13px; }
.audit-card:last-child { border-bottom: 0; }
.audit-card dl { display: grid; grid-template-columns: 1fr 1fr; gap: 12px; margin: 0; }
.audit-card dl div { display: grid; gap: 5px; min-width: 0; }
.audit-card dt { color: var(--color-muted); font-size: 11px; }
.audit-card dd { margin: 0; color: var(--color-text-strong); font-weight: 600; overflow-wrap: anywhere; }
.audit-card .audit-path { max-width: none; white-space: normal; direction: ltr; overflow: visible; text-overflow: clip; }
.audit-pagination { display: flex; align-items: center; justify-content: space-between; gap: 14px; padding: 14px 18px; border-top: 1px solid var(--color-line); color: var(--color-muted); font-size: 12px; }
.audit-pagination > div { display: flex; gap: 8px; }
.audit-privacy { margin: 0; padding: 0 18px 15px; color: var(--color-muted); font-size: 11px; line-height: 1.5; }
@media (max-width: 900px) { .audit-filters { grid-template-columns: repeat(2, minmax(0, 1fr)); } .audit-search { min-height: 40px; } }
@media (max-width: 560px) {
  .audit-filters { grid-template-columns: minmax(0, 1fr); gap: 10px; padding: 14px; }
  .audit-filter input, .audit-filter select { min-height: 42px; }
  .audit-search { width: 100%; min-height: 42px; }
  .audit-table-wrap { display: none; }
  .audit-cards { display: grid; }
  .audit-card { padding: 15px 14px; }
  .audit-pagination { align-items: flex-start; flex-direction: column; padding: 13px 14px; }
  .audit-pagination > div { width: 100%; }
  .audit-pagination .btn { flex: 1; }
  .audit-privacy { padding: 0 14px 14px; }
}
</style>
