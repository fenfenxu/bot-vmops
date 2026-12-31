<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref } from 'vue'
import { useI18n } from 'vue-i18n'
import { currentLocale, localeTag } from './i18n'
import { CircleAlert, RefreshCw } from '@lucide/vue'
import { api, ApiError } from './api'
import { createLatestRequestRunner, historyQueryUrl, historySeries, historySummary, localDateTime, processHistorySeries, processHistorySummary } from './history'
import type { HistoryMetric, HistoryObject, HistoryResolution, HistoryResult, MetricSummary, ProcessHistoryResult, ProcessList } from './types'
import HistoryChart from './HistoryChart.vue'
import { bytes, percent } from './metrics'

const props = defineProps<{ compact?: boolean }>()
const emit = defineEmits<{ expired: [] }>()
const { t } = useI18n()
const ranges = computed(() => [{ value: '1', label: t('historyExtra.range1h') }, { value: '6', label: t('historyExtra.range6h') }, { value: '24', label: t('historyExtra.range24h') }, { value: '168', label: t('historyExtra.range7d') }, { value: '720', label: t('historyExtra.range30d') }])
const standardResolutions = computed(() => [
  { value: 'auto' as const, label: t('historyExtra.auto') }, { value: '10s' as const, label: t('historyExtra.sec10') }, { value: '1m' as const, label: t('historyExtra.min1') },
  { value: '5m' as const, label: t('historyExtra.min5') }, { value: '1h' as const, label: t('historyExtra.hour1') }
])
const range = ref('1'), from = ref(localDateTime(Date.now() - 3_600_000)), to = ref(localDateTime(Date.now()))
const selectedObject = ref<HistoryObject>('system'), resolution = ref<HistoryResolution>('auto')
const result = ref<HistoryResult | ProcessHistoryResult>(), loading = ref(false), error = ref('')
const networkOptions = ref<DeviceChoice[]>([])
const diskOptions = ref<DeviceChoice[]>([])
const processOptions = ref<{ key: string; pid: number; startTimeUnixSeconds: number; name: string }[]>([])
const selectedNetworkId = ref(''), selectedDiskId = ref(''), selectedProcessKey = ref('')
let timer: ReturnType<typeof setInterval> | undefined
const requests = createLatestRequestRunner()

type ChartMetric = { key: HistoryMetric; label: string; color: string }
type DeviceChoice = { id: string; name: string; mountPoint?: string }
type ProcessChoice = { key: string; pid: number; startTimeUnixSeconds: number; name: string }
type RefreshPayload = {
  data: HistoryResult | ProcessHistoryResult
  networks?: DeviceChoice[]
  disks?: DeviceChoice[]
  processes?: ProcessChoice[]
  selectedNetworkId?: string
  selectedDiskId?: string
  selectedProcessKey?: string
}
type ChartEntry = ChartMetric & {
  averageSeries: [number, number | null][]
  peakSeries: [number, number | null][]
  summary: MetricSummary
}

const resolutionOptions = computed(() => selectedObject.value === 'process'
  ? [{ value: '30s' as const, label: t('historyExtra.sec30fixed') }]
  : standardResolutions.value)
const processLabel = (process: { name: string; pid: number; start_time_unix_seconds: number }) =>
  t('historyExtra.processLabel', { name: process.name, pid: process.pid, time: new Date(process.start_time_unix_seconds * 1000).toLocaleString(localeTag(currentLocale())) })
const selectedProcess = computed(() => processOptions.value.find(process => process.key === selectedProcessKey.value))

function mergeDevices<T extends DeviceChoice>(known: T[], incoming: T[], selectedId = ''): T[] {
  const byId = new Map(known.map(device => [device.id, device]))
  for (const device of incoming) byId.set(device.id, device as T)
  const sorted = [...byId.values()].sort((left, right) => `${left.name} ${left.mountPoint ?? ''}`.localeCompare(`${right.name} ${right.mountPoint ?? ''}`, localeTag(currentLocale())))
  const selected = byId.get(selectedId)
  if (selected) return [selected, ...sorted.filter(device => device.id !== selectedId).slice(0, 63)]
  return sorted.slice(0, 64)
}

function deviceChoices(data: HistoryResult): { networks: DeviceChoice[]; disks: DeviceChoice[] } {
  const networks = new Map<string, DeviceChoice>(), disks = new Map<string, DeviceChoice>()
  for (const point of data.points) {
    for (const network of point.networks) if (networks.size < 64) networks.set(network.id, { id: network.id, name: network.name })
    for (const disk of point.disks) if (disks.size < 64) disks.set(disk.id, { id: disk.id, name: disk.name, mountPoint: disk.mount_point })
  }
  return { networks: [...networks.values()], disks: [...disks.values()] }
}

function processChoices(list: ProcessList): ProcessChoice[] {
  return list.processes.map(process => ({
    key: `${process.pid}:${process.start_time_unix_seconds}`,
    pid: process.pid,
    startTimeUnixSeconds: process.start_time_unix_seconds,
    name: process.name
  }))
}

function isProcessHistory(data: HistoryResult | ProcessHistoryResult): data is ProcessHistoryResult {
  return 'records' in data
}

const metrics = computed<ChartMetric[]>(() => {
  if (selectedObject.value === 'process') {
    const label = selectedProcess.value?.name ?? t('historyExtra.process')
    return [
      { key: 'process_cpu_percent', label: `${label} CPU`, color: '#0f9485' },
      { key: 'process_rss_bytes', label: t('historyExtra.rssMem', { label }), color: '#8874cf' }
    ]
  }
  if (selectedObject.value === 'network') {
    const name = networkOptions.value.find(option => option.id === selectedNetworkId.value)?.name ?? t('historyExtra.network')
    return [
      { key: 'network_received', label: t('historyExtra.rxRate', { name }), color: '#0f9485' },
      { key: 'network_transmitted', label: t('historyExtra.txRate', { name }), color: '#8874cf' }
    ]
  }
  if (selectedObject.value === 'disk') {
    const disk = diskOptions.value.find(option => option.id === selectedDiskId.value)
    const label = disk ? `${disk.name} ${disk.mountPoint}`.trim() : t('historyExtra.disk')
    return [
      { key: 'disk_read', label: t('historyExtra.readRate', { label }), color: '#5885b6' },
      { key: 'disk_written', label: t('historyExtra.writeRate', { label }), color: '#c79441' }
    ]
  }
  const items: ChartMetric[] = [
    { key: 'cpu_percent', label: t('historyExtra.cpuTrend'), color: '#0f9485' },
    { key: 'memory_percent', label: t('historyExtra.memTrend'), color: '#8874cf' }
  ]
  if (props.compact) return items
  items.push(
    { key: 'swap_percent', label: t('historyExtra.swapTrend'), color: '#c79441' },
    { key: 'load', label: t('historyExtra.load1'), color: '#5885b6' },
    { key: 'process_count', label: t('historyExtra.procCount'), color: '#b36c92' }
  )
  return items
})

const charts = computed<ChartEntry[]>(() => {
  if (!result.value) return []
  return metrics.value.map(metric => {
    if (isProcessHistory(result.value!)) {
      const processResult = result.value
      return {
        ...metric,
        averageSeries: processHistorySeries(processResult, metric.key),
        peakSeries: processHistorySeries(processResult, metric.key),
        summary: processHistorySummary(processResult.records, metric.key)
      }
    }
    const systemResult = result.value as HistoryResult
    return {
      ...metric,
      averageSeries: historySeries(systemResult, metric.key, 'average', selectedObject.value === 'network' ? selectedNetworkId.value : selectedObject.value === 'disk' ? selectedDiskId.value : undefined),
      peakSeries: historySeries(systemResult, metric.key, 'peak', selectedObject.value === 'network' ? selectedNetworkId.value : selectedObject.value === 'disk' ? selectedDiskId.value : undefined),
      summary: historySummary(systemResult.points, metric.key, selectedObject.value === 'network' ? selectedNetworkId.value : selectedObject.value === 'disk' ? selectedDiskId.value : undefined)
    }
  })
})
const samples = computed(() => {
  if (!result.value) return 0
  return isProcessHistory(result.value) ? result.value.records.length : result.value.points.reduce((sum, point) => sum + point.samples, 0)
})
const pointCount = computed(() => {
  if (!result.value) return 0
  return isProcessHistory(result.value) ? result.value.records.length : result.value.points.length
})
const networksTruncated = computed(() => result.value && !isProcessHistory(result.value) ? result.value.points.some(point => point.networks_truncated) : false)
const disksTruncated = computed(() => result.value && !isProcessHistory(result.value) ? result.value.points.some(point => point.disks_truncated) : false)
const bucketLabel = computed(() => {
  const seconds = (result.value?.bucket_width_ms ?? 10_000) / 1000
  return seconds < 60 ? t('historyExtra.secN', { n: seconds }) : seconds < 3600 ? t('historyExtra.minN', { n: Math.round(seconds / 60) }) : t('historyExtra.hourN', { n: (seconds / 3600).toFixed(seconds % 3600 ? 1 : 0) })
})
const format = (value: number | null | undefined, metric: HistoryMetric) => {
  if (value == null || !Number.isFinite(value)) return '—'
  if (metric === 'load') return value.toFixed(1)
  if (metric === 'process_count') return t('liveExtra.countUnit', { n: value.toFixed(Number.isInteger(value) ? 0 : 1) })
  if (metric === 'process_rss_bytes') return bytes(value)
  if (['network_received', 'network_transmitted', 'disk_read', 'disk_written'].includes(metric)) return `${bytes(value)}/s`
  return percent(value)
}

function requestOptions(signal: AbortSignal): RequestInit {
  return { signal: AbortSignal.any([signal, AbortSignal.timeout(5000)]) }
}

async function fetchHistory(signal: AbortSignal, start: number, end: number): Promise<RefreshPayload> {
  const base = { from: start, to: end, limit: 2000, object: selectedObject.value, resolution: resolution.value }
  if (selectedObject.value === 'process') {
    const list = await api<ProcessList>('/api/processes?sort=memory&order=desc&limit=500&offset=0', requestOptions(signal))
    const choices = processChoices(list)
    const previousChoice = processOptions.value.find(process => process.key === selectedProcessKey.value)
    if (previousChoice && !choices.some(process => process.key === previousChoice.key)) choices.push(previousChoice)
    const selectedKey = choices.some(process => process.key === selectedProcessKey.value)
      ? selectedProcessKey.value : choices[0]?.key ?? ''
    const selected = choices.find(process => process.key === selectedKey)
    const url = historyQueryUrl({ ...base, object: 'process', resolution: '30s', process: selected ? {
      pid: selected.pid, startTimeUnixSeconds: selected.startTimeUnixSeconds
    } : undefined })
    const data = await api<ProcessHistoryResult>(url, requestOptions(signal))
    return { data, processes: choices, selectedProcessKey: selectedKey }
  }

  const object = selectedObject.value
  const isDeviceObject = object === 'network' || object === 'disk'
  const currentDeviceId = object === 'network' ? selectedNetworkId.value : object === 'disk' ? selectedDiskId.value : ''
  const knownDevices = object === 'network' ? networkOptions.value : object === 'disk' ? diskOptions.value : []
  let deviceId = isDeviceObject ? currentDeviceId || knownDevices[0]?.id || '' : ''
  let discovered: { networks: DeviceChoice[]; disks: DeviceChoice[] } = { networks: [], disks: [] }
  let data: HistoryResult
  if ((object === 'network' || object === 'disk') && !deviceId) {
    const initialUrl = historyQueryUrl({ ...base, object, resolution: resolution.value })
    data = await api<HistoryResult>(initialUrl, requestOptions(signal))
    discovered = deviceChoices(data)
    const choices = object === 'network'
      ? mergeDevices(networkOptions.value, discovered.networks)
      : mergeDevices(diskOptions.value, discovered.disks)
    deviceId = choices[0]?.id ?? ''
    if (deviceId) {
      const filteredUrl = historyQueryUrl({ ...base, object, resolution: resolution.value, deviceId })
      data = await api<HistoryResult>(filteredUrl, requestOptions(signal))
    }
    return { data, networks: discovered.networks, disks: discovered.disks,
      selectedNetworkId: object === 'network' ? deviceId : undefined,
      selectedDiskId: object === 'disk' ? deviceId : undefined }
  }

  const url = historyQueryUrl({ ...base, object, resolution: resolution.value, deviceId: deviceId || undefined })
  data = await api<HistoryResult>(url, requestOptions(signal))
  discovered = deviceChoices(data)
  return { data, networks: discovered.networks, disks: discovered.disks,
    selectedNetworkId: object === 'network' ? deviceId : undefined,
    selectedDiskId: object === 'disk' ? deviceId : undefined }
}

async function refresh(background = false) {
  const end = range.value === 'custom' ? new Date(to.value).getTime() : Date.now()
  const start = range.value === 'custom' ? new Date(from.value).getTime() : end - Number(range.value) * 3_600_000
  if (!Number.isFinite(start) || !Number.isFinite(end) || start >= end || end > Date.now() + 60_000 || end - start > 365 * 86_400_000) {
    requests.cancel()
    error.value = t('historyExtra.invalidRange')
    loading.value = false
    return
  }
  if (!background) loading.value = true
  await requests.run(signal => fetchHistory(signal, start, end), {
    success(payload) {
      result.value = payload.data
      if (payload.networks) networkOptions.value = mergeDevices(networkOptions.value, payload.networks, payload.selectedNetworkId ?? selectedNetworkId.value)
      if (payload.disks) diskOptions.value = mergeDevices(diskOptions.value, payload.disks, payload.selectedDiskId ?? selectedDiskId.value)
      if (payload.processes) processOptions.value = payload.processes
      if (payload.selectedNetworkId != null) selectedNetworkId.value = payload.selectedNetworkId
      if (payload.selectedDiskId != null) selectedDiskId.value = payload.selectedDiskId
      if (payload.selectedProcessKey != null) selectedProcessKey.value = payload.selectedProcessKey
      error.value = ''
    },
    failure(caught) {
      if (caught instanceof ApiError && caught.status === 401) emit('expired')
      else error.value = caught instanceof Error ? caught.message : t('historyExtra.unavailable')
    },
    finally() { loading.value = false }
  })
}

function selectRange(value: string) {
  range.value = value
  if (value !== 'custom') void refresh()
  else { requests.cancel(); loading.value = false }
}
function selectObject() {
  if (selectedObject.value === 'process') resolution.value = '30s'
  else if (resolution.value === '30s') resolution.value = 'auto'
  void refresh()
}
function selectResolution() { void refresh() }
function selectEntity() { void refresh() }

onMounted(() => { void refresh(); timer = setInterval(() => { if (range.value !== 'custom' && !loading.value) void refresh(true) }, 10_000) })
onBeforeUnmount(() => { requests.cancel(); clearInterval(timer) })
</script>

<template>
  <section class="history-section" :aria-label="t('historyExtra.h1')" :aria-busy="loading">
    <div class="history-toolbar"><div><h2>{{ t('historyExtra.h1') }}</h2><p>{{ result ? t('historyExtra.retention', { days: result.retention_days, seconds: result.sample_interval_ms / 1000 }) : t('historyExtra.background') }}</p><p>{{ t('historyExtra.noteCadence') }}</p><p>{{ t('historyExtra.noteMerge') }}</p></div>
      <div class="history-controls"><div class="history-ranges" :aria-label="t('historyExtra.range')"><button v-for="item in ranges" :key="item.value" :aria-pressed="range === item.value" @click="selectRange(item.value)">{{ item.label }}</button><button :aria-pressed="range === 'custom'" @click="selectRange('custom')">{{ t('historyExtra.custom') }}</button></div><button class="history-refresh" :aria-label="t('historyExtra.refresh')" :disabled="loading" @click="refresh()"><RefreshCw :size="15" /></button></div>
    </div>
    <form v-if="range === 'custom'" class="history-custom" @submit.prevent="refresh()"><label>{{ t('historyExtra.from') }}<input v-model="from" type="datetime-local" :aria-label="t('historyExtra.from')" required></label><label>{{ t('historyExtra.to') }}<input v-model="to" type="datetime-local" :aria-label="t('historyExtra.to')" required></label><button class="primary-button" :disabled="loading">{{ t('historyExtra.query') }}</button></form>
    <div v-if="!props.compact" class="history-entity-controls">
      <label>{{ t('historyExtra.object') }}<select v-model="selectedObject" :aria-label="t('historyExtra.object')" @change="selectObject"><option value="system">{{ t('historyExtra.system') }}</option><option value="network">{{ t('historyExtra.networkIo') }}</option><option value="disk">{{ t('historyExtra.diskIo') }}</option><option value="process">{{ t('historyExtra.process') }}</option></select></label>
      <label>{{ t('historyExtra.resolution') }}<select v-model="resolution" :aria-label="t('historyExtra.resolution')" @change="selectResolution"><option v-for="option in resolutionOptions" :key="option.value" :value="option.value">{{ option.label }}</option></select></label>
      <label v-if="selectedObject === 'network'">{{ t('historyExtra.network') }}<select v-model="selectedNetworkId" :aria-label="t('historyExtra.histNetwork')" :disabled="!networkOptions.length" @change="selectEntity"><option v-for="network in networkOptions" :key="network.id" :value="network.id">{{ network.name }}</option><option v-if="!networkOptions.length" value="">{{ t('historyExtra.noNetwork') }}</option></select></label>
      <label v-if="selectedObject === 'disk'">{{ t('historyExtra.disk') }}<select v-model="selectedDiskId" :aria-label="t('historyExtra.histDisk')" :disabled="!diskOptions.length" @change="selectEntity"><option v-for="disk in diskOptions" :key="disk.id" :value="disk.id">{{ disk.name }} · {{ disk.mountPoint }}</option><option v-if="!diskOptions.length" value="">{{ t('historyExtra.noDisk') }}</option></select></label>
      <label v-if="selectedObject === 'process'">{{ t('historyExtra.process') }}<select v-model="selectedProcessKey" :aria-label="t('historyExtra.histProcess')" :disabled="!processOptions.length" @change="selectEntity"><option v-for="process in processOptions" :key="process.key" :value="process.key">{{ processLabel({ name: process.name, pid: process.pid, start_time_unix_seconds: process.startTimeUnixSeconds }) }}</option><option v-if="!processOptions.length" value="">{{ t('historyExtra.noProcess') }}</option></select></label>
    </div>
    <div v-if="error" class="notice" role="alert"><CircleAlert :size="16" />{{ error }}</div>
    <div v-if="result?.dropped_samples" class="notice" role="status">{{ t('historyExtra.dropped', { n: result.dropped_samples }) }}</div>
    <div v-if="networksTruncated || disksTruncated" class="notice" role="status">{{ t('historyExtra.deviceCap') }}</div>
    <p v-if="loading && !result" class="empty-state" role="status">{{ t('historyExtra.loading') }}</p>
    <div v-else-if="result && !pointCount" class="panel empty-state history-empty">{{ t('historyExtra.empty') }}</div>
    <div v-if="pointCount" class="charts-grid">
      <section v-for="chart in charts" :key="`${chart.key}:${selectedNetworkId}:${selectedDiskId}:${selectedProcessKey}`" class="panel chart-panel"><div class="panel-heading"><h2><span class="legend-dot" :style="{ background: chart.color }"></span>{{ chart.label }}</h2><span class="panel-meta">{{ t('historyExtra.points', { bucket: bucketLabel }) }}</span></div><HistoryChart :average-series="chart.averageSeries" :peak-series="chart.peakSeries" :from="result!.from_unix_ms" :to="result!.to_unix_ms" :metric="chart.key" :color="chart.color" :label="chart.label" /><div class="chart-footer"><span>{{ t('historyExtra.avg') }} {{ format(chart.summary.average, chart.key) }}</span><span>{{ t('historyExtra.peak') }} {{ format(chart.summary.peak, chart.key) }}</span></div></section>
    </div>
    <div v-if="pointCount" class="history-caption"><span>{{ t('historyExtra.caption', { samples, points: pointCount }) }}</span><span>{{ t('historyExtra.legend') }}</span></div>
  </section>
</template>
