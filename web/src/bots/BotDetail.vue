<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, shallowRef, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import * as echarts from 'echarts/core'
import { LineChart } from 'echarts/charts'
import { GridComponent, LegendComponent, MarkLineComponent, TooltipComponent } from 'echarts/components'
import { CanvasRenderer } from 'echarts/renderers'
import { ApiError } from '../api'
import { currentLocale, localeTag } from '../i18n'
import { bytes, percent } from '../metrics'
import { BOT_DETAIL_LOG_BYTES, BOT_DETAIL_LOG_LINES, botResourceSeries, getBot, getBotDiagnosis, getBotHistory, getBotLogs } from './api'
import type { BotDiagnosis, BotHistoryResult, BotListItem, BotLogs, BotWindow, ProcessIdentity } from './api'

echarts.use([LineChart, GridComponent, LegendComponent, MarkLineComponent, TooltipComponent, CanvasRenderer])
const props = defineProps<{ botId: string }>()
const emit = defineEmits<{ expired: [] }>()
const { t } = useI18n()
const bot = shallowRef<BotListItem>()
const history = shallowRef<BotHistoryResult>(), diagnosis = shallowRef<BotDiagnosis>(), logs = shallowRef<BotLogs>()
const errors = ref({ bot: '', history: '', diagnosis: '', logs: '' })
const busy = ref(false), logBusy = ref(false)
const preset = ref('15'), from = ref(''), to = ref(''), path = ref(''), filterTime = ref(true)
const window = ref<BotWindow>()
const chartElement = ref<HTMLDivElement>()
let chart: ReturnType<typeof echarts.init> | undefined
let observer: ResizeObserver | undefined
let controller: AbortController | undefined, logController: AbortController | undefined
let sequence = 0, logSequence = 0
const timestamp = (value: number) => new Date(value).toLocaleString(localeTag(currentLocale()), { hour12: false })
const windowLabel = (value: BotWindow) => t('botsDetail.toRange', { from: timestamp(value.from_unix_ms), to: timestamp(value.to_unix_ms) })
const LABEL_KEYS = [
  'sustained_memory_growth', 'memory_limit_pressure', 'cpu_peak', 'process_restarted', 'insufficient_evidence', 'registered',
  'association_changed', 'association_lost', 'registration_removed', 'resource_history', 'process_generation', 'cgroup_memory_current',
  'finite_memory_limit', 'cgroup_cpu_percent', 'memory_growth_window', 'memory_peak_window', 'cpu_peak_window', 'association_events',
  'no_samples', 'missing_or_unavailable', 'no_process_identity', 'unbounded_limit', 'too_few_samples', 'window_too_short',
  'history_truncated', 'input_limit_reached', 'invalid_history_record',
] as const
const label = (value: string) => (LABEL_KEYS as readonly string[]).includes(value) ? t(`botsDetail.${value}`) : value
const events = computed(() => [...(history.value?.events ?? [])].sort((a, b) => a.at_unix_ms - b.at_unix_ms))
const routines = computed(() => bot.value?.card?.routines)
const metrics = ['cpu', 'memory', 'rss'] as const
const metricName = (key: typeof metrics[number]) => key === 'cpu' ? t('botsDetail.cgroupCpu') : key === 'memory' ? t('botsDetail.cgroupMem') : t('botsDetail.treeRssSum')
const missing = computed(() => history.value ? metrics.filter(metric => !botResourceSeries(history.value!, metric).some(([, value]) => value != null)) : [])
const errorText = (error: unknown) => error instanceof Error ? error.message : t('botsDetail.requestFailed')
function evidenceLabel(item: Record<string, unknown>) {
  const generation = item.generation as ProcessIdentity | null | undefined
  const identity = generation
    ? t('botsDetail.identityWithPid', { pid: generation.pid, time: timestamp(generation.start_time_unix_seconds * 1000) })
    : t('botsDetail.identityUnavailable')
  switch (item.kind) {
    case 'process_restart': return t('botsDetail.evidenceRestart', {
      time: timestamp(Number(item.at_unix_ms)), identity,
      source: item.source === 'association_event' ? t('botsDetail.sourceAssociation') : t('botsDetail.sourceGeneration'),
    })
    case 'memory_growth': return t('botsDetail.evidenceGrowth', {
      identity, count: item.sample_count,
      baseline: bytes(Number(item.baseline_bytes)), latest: bytes(Number(item.latest_bytes)), increase: bytes(Number(item.increase_bytes)),
    })
    case 'memory_limit_peak': return t('botsDetail.evidenceMemPeak', {
      identity, count: item.sample_count,
      peak: bytes(Number(item.memory_current_bytes)), limit: bytes(Number(item.memory_limit_bytes)),
      util: percent(Number(item.utilization_basis_points) / 100),
    })
    case 'cpu_peak': return t('botsDetail.evidenceCpuPeak', {
      identity, count: item.sample_count, util: percent(Number(item.utilization_basis_points) / 100),
    })
    case 'insufficient': return t('botsDetail.evidenceInsufficient')
    default: return t('botsDetail.evidenceOther')
  }
}

function clearData() {
  history.value = undefined; diagnosis.value = undefined; logs.value = undefined
  errors.value = { bot: '', history: '', diagnosis: '', logs: '' }
  chart?.clear()
}
function expire(error: unknown, request: AbortController) {
  if (error instanceof ApiError && error.status === 401) {
    request.abort(); controller?.abort(); logController?.abort(); clearData(); emit('expired')
  }
}
function updateChart() {
  if (!chart || !window.value) return
  const range = window.value
  const data = history.value
  const restarts = events.value.filter(row => row.event.kind === 'process_restarted').map(row => ({ xAxis: row.at_unix_ms }))
  const axis = { type: 'time', min: range.from_unix_ms, max: range.to_unix_ms, axisLabel: { hideOverlap: true, fontSize: 10 } }
  const names = metrics.map(metricName)
  chart.setOption({ animation: false, legend: { top: 0, data: names, textStyle: { fontSize: 10 } },
    grid: [{ top: 46, bottom: '55%', left: 64, right: 18 }, { top: '60%', bottom: 30, left: 64, right: 18 }],
    tooltip: { trigger: 'axis', valueFormatter: (value: unknown) => value == null ? t('botsDetail.unavailable') : String(value) },
    xAxis: [{ ...axis, gridIndex: 0 }, { ...axis, gridIndex: 1 }],
    yAxis: [{ type: 'value', min: 0, axisLabel: { formatter: (value: number) => percent(value), fontSize: 10 } },
      { type: 'value', gridIndex: 1, min: 0, axisLabel: { formatter: (value: number) => bytes(value), fontSize: 10 } }],
    series: metrics.map((metric, index) => ({ name: names[index], type: 'line',
      xAxisIndex: index ? 1 : 0, yAxisIndex: index ? 1 : 0,
      data: data ? botResourceSeries(data, metric) : [], connectNulls: false, showSymbol: (data?.records.length ?? 0) < 3,
      lineStyle: { width: 2 }, itemStyle: { color: ['#158677', '#438fc2', '#b47b35'][index] },
      tooltip: { valueFormatter: (value: unknown) => value == null ? t('botsDetail.unavailable') : metric === 'cpu' ? percent(Number(value)) : bytes(Number(value)) },
      markLine: index ? undefined : { symbol: 'none', label: { formatter: t('botsDetail.restartMark'), fontSize: 10 }, lineStyle: { color: '#b46a42', type: 'dashed' }, data: restarts },
    })) }, true)
}

async function refresh() {
  controller?.abort(); logController?.abort(); logSequence++; logBusy.value = false
  const request = new AbortController(), current = ++sequence
  controller = request
  clearData()
  const end = preset.value === 'custom' ? new Date(to.value).getTime() : Date.now()
  const start = preset.value === 'custom' ? new Date(from.value).getTime() : end - Number(preset.value) * 60_000
  if (!Number.isFinite(start) || !Number.isFinite(end) || start >= end) {
    window.value = undefined; busy.value = false; errors.value.history = t('botsDetail.invalidRange'); return
  }
  window.value = { from_unix_ms: start, to_unix_ms: end }
  const range = window.value
  busy.value = true
  try {
    const definition = await getBot(props.botId, request.signal)
    if (request.signal.aborted || current !== sequence) return
    if (definition.id !== props.botId) throw new Error(t('botsDetail.detailIdentity'))
    bot.value = definition
    const load = async (key: 'history' | 'diagnosis', operation: () => Promise<BotHistoryResult | BotDiagnosis>) => {
      try {
        const data = await operation()
        if (request.signal.aborted || current !== sequence) return
        if (key === 'history') history.value = data as BotHistoryResult
        else diagnosis.value = data as BotDiagnosis
      } catch (error) {
        if (request.signal.aborted || current !== sequence) return
        errors.value[key] = errorText(error); expire(error, request)
      }
    }
    await Promise.all([
      load('history', () => getBotHistory(props.botId, range, request.signal)),
      definition.capabilities.diagnostics.status === 'supported'
        ? load('diagnosis', () => getBotDiagnosis(props.botId, range, request.signal)) : Promise.resolve(),
      path.value && definition.capabilities.logs.status === 'supported' ? loadLogs() : Promise.resolve(),
    ])
  } catch (error) {
    if (request.signal.aborted || current !== sequence) return
    errors.value.bot = errorText(error); expire(error, request)
  } finally { if (current === sequence) busy.value = false }
}
async function loadLogs() {
  logController?.abort()
  const current = ++logSequence
  logs.value = undefined; errors.value.logs = ''
  if (!window.value || !path.value.trim()) { logBusy.value = false; return }
  const request = new AbortController()
  logController = request
  logBusy.value = true
  try {
    const data = await getBotLogs(props.botId, path.value.trim(), window.value, filterTime.value, request.signal)
    if (request.signal.aborted || current !== logSequence) return
    logs.value = data
  } catch (error) {
    if (request.signal.aborted || current !== logSequence) return
    errors.value.logs = errorText(error); expire(error, request)
  } finally { if (current === logSequence) logBusy.value = false }
}
function invalidateLogs() {
  logSequence++; logController?.abort(); logs.value = undefined; errors.value.logs = ''; logBusy.value = false
}
watch([path, filterTime], invalidateLogs)
watch(() => props.botId, () => { bot.value = undefined; path.value = ''; void refresh() }, { immediate: true })
watch([history, window], updateChart)
onMounted(() => {
  chart = echarts.init(chartElement.value!)
  observer = new ResizeObserver(() => chart?.resize()); observer.observe(chartElement.value!)
  updateChart()
})
onBeforeUnmount(() => {
  sequence++; logSequence++; controller?.abort(); logController?.abort()
  observer?.disconnect(); chart?.dispose(); chart = undefined
  clearData(); bot.value = undefined
})
</script>

<template>
  <section class="bot-evidence" :aria-label="t('botsDetail.evidenceAria')" :aria-busy="busy">
    <form class="evidence-controls" @submit.prevent="refresh">
      <label>{{ t('botsDetail.timeRange') }}<select v-model="preset" :aria-label="t('botsDetail.rangeAria')"><option value="15">{{ t('botsDetail.last15') }}</option><option value="60">{{ t('botsDetail.last1h') }}</option><option value="1440">{{ t('botsDetail.last24h') }}</option><option value="custom">{{ t('botsDetail.custom') }}</option></select></label>
      <template v-if="preset === 'custom'"><label>{{ t('botsDetail.from') }}<input v-model="from" type="datetime-local" :aria-label="t('botsDetail.fromAria')" required></label><label>{{ t('botsDetail.to') }}<input v-model="to" type="datetime-local" :aria-label="t('botsDetail.toAria')" required></label></template>
      <button type="submit">{{ t('botsDetail.query') }}</button>
    </form>
    <p v-if="window" class="evidence-note" data-evidence-window>{{ t('botsDetail.windowNote', { from: timestamp(window.from_unix_ms), to: timestamp(window.to_unix_ms) }) }}</p>
    <p v-if="busy" role="status">{{ t('botsDetail.querying') }}</p>
    <p v-if="errors.bot" class="evidence-error" role="alert">{{ errors.bot }}</p>
    <article class="panel evidence-panel" data-routines>
      <h3>{{ t('botsDetail.routinesHeading') }}</h3>
      <p class="evidence-note">{{ t('botsDetail.routinesNotice') }}</p>
      <p v-if="routines?.unavailable_reason">{{ t('botsDetail.routinesUnavailable') }}</p>
      <p v-else-if="routines && !routines.routines.length">{{ t('botsDetail.routinesEmpty') }}</p>
      <ul v-if="routines?.routines.length" class="evidence-events">
        <li v-for="routine in routines.routines" :key="routine.name">
          {{ routine.name }}
          · {{ routine.cron || t('botsDetail.cronUnset') }}
          · {{ routine.enabled == null ? t('botsDetail.enabledUnknown') : routine.enabled ? t('botsDetail.enabled') : t('botsDetail.disabled') }}
          · {{ t('botsDetail.lastRun', { time: routine.last_run_at || t('botsUi.unavailable') }) }}
          · {{ routine.recent_run_status || t('botsDetail.runStatusUnknown') }}
        </li>
      </ul>
      <p v-if="routines" class="evidence-note">{{ t('botsDetail.inboxCount', { n: routines.completion_inbox_count == null ? t('botsUi.unavailable') : routines.completion_inbox_count }) }}</p>
    </article>
    <article class="panel evidence-panel">
      <h3>{{ t('botsDetail.resourceCurve') }}</h3>
      <p class="evidence-note">{{ t('botsDetail.resourceNote') }}</p>
      <p v-if="errors.history" class="evidence-error" role="alert">{{ t('botsDetail.historyPrefix', { error: errors.history }) }}</p>
      <p v-if="history?.truncated" class="evidence-warning">{{ t('botsDetail.historyTruncated') }}</p>
      <p v-if="history?.dropped_samples" class="evidence-warning">{{ t('botsDetail.dropped', { n: history.dropped_samples }) }}</p>
      <p v-if="history && !history.records.length">{{ t('botsDetail.noSamples') }}</p>
      <p v-if="missing.length">{{ t('botsDetail.missingCurves', { list: missing.map(metricName).join(', ') }) }}</p>
      <div ref="chartElement" class="evidence-chart" role="img" :aria-label="t('botsDetail.chartAria')"></div>
      <h4>{{ t('botsDetail.eventsHeading') }}</h4>
      <p v-if="history && !events.length">{{ t('botsDetail.noEvents') }}{{ history.truncated ? t('botsDetail.noEventsTruncated') : '' }}.</p>
      <ol class="evidence-events"><li v-for="(row, index) in events" :key="index"><time :datetime="new Date(row.at_unix_ms).toISOString()">{{ timestamp(row.at_unix_ms) }}</time> · {{ label(row.event.kind) }} · {{ row.event.generation ? t('botsDetail.pidStarted', { pid: row.event.generation.pid, time: timestamp(row.event.generation.start_time_unix_seconds * 1000) }) : t('botsDetail.identityUnavailable') }}</li></ol>
    </article>
    <article class="panel evidence-panel">
      <h3>{{ t('botsDetail.logsHeading') }}</h3>
      <p class="evidence-note">{{ t('botsDetail.logsNote', { lines: BOT_DETAIL_LOG_LINES, bytes: bytes(BOT_DETAIL_LOG_BYTES) }) }}</p>
      <p v-if="bot?.capabilities.logs.status === 'unsupported'">{{ t('botsDetail.logsUnsupported', { reason: bot.capabilities.logs.reason }) }}</p>
      <form v-else class="evidence-controls" @submit.prevent="loadLogs">
        <label class="evidence-path">{{ t('botsDetail.logPath') }}<input v-model="path" :aria-label="t('botsDetail.logPathAria')" :placeholder="t('botsDetail.logPathPlaceholder')" maxlength="2048" required></label>
        <label class="evidence-checkbox"><input v-model="filterTime" type="checkbox">{{ t('botsDetail.filterByWindow') }}</label>
        <button type="submit" :disabled="!bot || !window || !path.trim()">{{ t('botsDetail.readLogs') }}</button>
      </form>
      <p v-if="!filterTime" class="evidence-warning">{{ t('botsDetail.tailOutside') }}</p>
      <p v-if="logBusy" role="status">{{ t('botsDetail.readingLogs') }}</p>
      <p v-if="errors.logs" class="evidence-error" role="alert">{{ t('botsDetail.logsPrefix', { error: errors.logs }) }}</p>
      <template v-if="logs">
        <p class="evidence-note">{{ t('botsDetail.logsReturned', { lines: logs.lines.length, returned: bytes(logs.returned_bytes), scanned: bytes(logs.scanned_bytes), source: bytes(logs.source_file_bytes) }) }}</p>
        <p v-if="logs.truncated" class="evidence-warning">{{ t('botsDetail.logsTruncated') }}</p>
        <p v-if="logs.rotated" class="evidence-warning">{{ t('botsDetail.logsRotated') }}</p>
        <p v-if="logs.appended_during_read" class="evidence-warning">{{ t('botsDetail.logsAppended') }}</p>
        <p v-if="logs.omitted_long_lines" class="evidence-warning">{{ t('botsDetail.logsOmitted', { n: logs.omitted_long_lines }) }}</p>
        <p v-if="logs.skipped_without_timestamp" class="evidence-warning">{{ t('botsDetail.logsSkipped', { n: logs.skipped_without_timestamp }) }}</p>
        <p v-if="!logs.lines.length">{{ t('botsDetail.noMatchingLogs') }}</p>
        <ol v-else class="evidence-logs" :aria-label="t('botsDetail.logsAria')"><li v-for="(line, index) in logs.lines" :key="index"><time>{{ line.timestamp_unix_ms == null ? t('botsDetail.timeUnavailable') : timestamp(line.timestamp_unix_ms) }}</time><pre>{{ line.text }}</pre></li></ol>
      </template>
    </article>
    <article class="panel evidence-panel">
      <h3>{{ t('botsDetail.diagnosisHeading') }}</h3>
      <p class="evidence-note">{{ t('botsDetail.diagnosisNote') }}</p>
      <p v-if="bot?.capabilities.diagnostics.status === 'unsupported'">{{ t('botsDetail.diagnosisUnsupported', { reason: bot.capabilities.diagnostics.reason }) }}</p>
      <p v-if="errors.diagnosis" class="evidence-error" role="alert">{{ t('botsDetail.diagnosisPrefix', { error: errors.diagnosis }) }}</p>
      <template v-if="diagnosis">
        <p class="evidence-note">{{ t('botsDetail.analyzed', { time: timestamp(diagnosis.analyzed_at_unix_ms), window: windowLabel(diagnosis.analysis_window), coverage: diagnosis.observed_window ? t('botsDetail.coverageOk', { window: windowLabel(diagnosis.observed_window) }) : t('botsDetail.coverageNone'), seconds: diagnosis.sample_interval_ms / 1000 }) }}</p>
        <p v-if="diagnosis.input_truncated || diagnosis.output_truncated" class="evidence-warning">{{ t('botsDetail.diagnosisTruncated', { parts: [diagnosis.input_truncated ? t('botsDetail.inputTruncated') : '', diagnosis.output_truncated ? t('botsDetail.outputTruncated') : ''].filter(Boolean).join(', ') }) }}</p>
        <ul class="evidence-unavailable"><li v-for="(item, index) in diagnosis.unavailable_metrics" :key="index">{{ t('botsDetail.metricUnavailable', { metric: label(item.metric), reason: label(item.reason) }) }}</li></ul>
        <p v-if="!diagnosis.findings.length">{{ t('botsDetail.noFindings') }}</p>
        <section v-for="(finding, index) in diagnosis.findings" :key="index" class="evidence-finding">
          <h4>{{ label(finding.kind) }} · {{ finding.severity === 'warning' ? t('botsDetail.warning') : t('botsDetail.info') }}</h4>
          <p>{{ finding.window ? windowLabel(finding.window) : t('botsDetail.noFindingWindow') }}</p>
          <p v-if="finding.omitted_evidence" class="evidence-warning">{{ t('botsDetail.omittedEvidence', { n: finding.omitted_evidence }) }}</p>
          <ul :aria-label="t('botsDetail.evidenceAriaList')"><li v-for="(item, evidenceIndex) in finding.evidence" :key="evidenceIndex">{{ evidenceLabel(item) }}</li></ul>
          <details><summary>{{ t('botsDetail.rawEvidence') }}</summary><pre>{{ JSON.stringify(finding.evidence, null, 2) }}</pre></details>
          <details v-if="finding.threshold"><summary>{{ t('botsDetail.serviceThreshold') }}</summary><pre>{{ JSON.stringify(finding.threshold, null, 2) }}</pre></details>
        </section>
        <details><summary>{{ t('botsDetail.serviceRules') }}</summary><pre>{{ JSON.stringify(diagnosis.rules, null, 2) }}</pre></details>
      </template>
    </article>
  </section>
</template>

<style scoped>
.bot-evidence{min-width:0;margin-top:18px;font-size:12px;color:#48636f;line-height:1.7}.evidence-controls{display:flex;align-items:flex-end;flex-wrap:wrap;gap:12px;margin-bottom:14px}.evidence-controls label{display:grid;gap:5px;min-width:0}.evidence-controls input,.evidence-controls select,.evidence-controls button{min-height:38px;border:1px solid #dce7e7;background:white;border-radius:6px;padding:8px 10px;color:#344f59;font-size:12px;max-width:100%;box-sizing:border-box}.evidence-controls button{color:#087f70}.evidence-controls button:disabled{opacity:.5}.evidence-controls .evidence-checkbox{display:flex;align-items:center;gap:6px;min-height:38px}.evidence-checkbox input{min-height:0}.evidence-path{flex:1;min-width:180px!important}.evidence-panel{padding:20px;margin:16px 0;min-width:0}.evidence-panel h3{font-size:14px;margin:0 0 8px}.evidence-panel h4{font-size:12px;margin:16px 0 8px}.evidence-note{font-size:11px;color:#70848e;margin:8px 0;overflow-wrap:anywhere}.evidence-warning{color:#8c5a18;background:#fff7e7;padding:8px 10px;border-radius:5px;overflow-wrap:anywhere}.evidence-error{color:#a04d38;overflow-wrap:anywhere}.evidence-chart{height:380px;width:100%;min-width:0}.evidence-events,.evidence-unavailable{padding-left:18px;overflow-wrap:anywhere}.evidence-events time,.evidence-logs time{font-variant-numeric:tabular-nums;color:#70848e}.evidence-logs{list-style:none;padding:10px 12px;max-height:360px;overflow:auto;background:#f6f9fa;border:1px solid #e7eef0;border-radius:6px}.evidence-logs li+li{margin-top:10px}.evidence-panel pre{white-space:pre-wrap;overflow-wrap:anywhere;word-break:break-word;font-size:11px;margin:4px 0;max-height:320px;overflow:auto}.evidence-finding{border-top:1px solid #e7eef0;margin-top:12px}.evidence-panel details{margin-top:12px}.evidence-panel summary{cursor:pointer;color:#087f70}@media(max-width:540px){.evidence-panel{padding:14px}.evidence-controls label{flex:1 1 100%}.evidence-controls input,.evidence-controls select{width:100%}.evidence-checkbox input{width:auto}.evidence-chart{height:340px}}
</style>
