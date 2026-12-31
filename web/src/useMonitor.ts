import { onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { api, ApiError } from './api'
import { t } from './i18n'
import { createLatestRequestRunner } from './history'
import { appendSample, autoRefreshAfterFailure, autoRefreshAfterSuccess, autoRefreshOnSample, browserLiveSampleStorage, createAutoRefreshPlan, defaultRefreshInterval, liveBufferEnd, normalizeAutoRefreshPlan, percentage, readLiveSamples, refreshInterval, writeLiveSamples } from './metrics'
import type { AutoRefreshPlan, RefreshInterval } from './metrics'
import type { ProcessList, Sample, SessionData, StreamData, SystemMetrics } from './types'

type MonitorTab = 'overview' | 'processes' | 'files' | 'history' | 'bots' | 'review-packs'
const currentTab = (): MonitorTab => location.pathname === '/history' ? 'history' : location.pathname === '/files' ? 'files' : location.pathname === '/processes' ? 'processes' : location.pathname === '/bots' ? 'bots' : location.pathname === '/review-packs' ? 'review-packs' : 'overview'

export function useMonitor() {
  const csrf = ref<string | null>(null)
  const checking = ref(true), submitting = ref(false), token = ref(''), loginError = ref(''), error = ref('')
  const tab = ref<MonitorTab>(currentTab())
  const system = ref<SystemMetrics>(), top = ref<ProcessList>(), list = ref<ProcessList>()
  const liveStorage = browserLiveSampleStorage()
  const restoredAt = Date.now()
  const restoredSamples = readLiveSamples(liveStorage, restoredAt)
  const samples = ref<Sample[]>(restoredSamples)
  const liveEnd = ref(liveBufferEnd(restoredSamples, restoredAt))
  watch(samples, value => writeLiveSamples(liveStorage, value))
  const connection = ref<'connecting' | 'live' | 'offline'>('connecting')
  const sort = ref<'memory' | 'cpu'>('memory'), order = ref<'asc' | 'desc'>('desc')
  const processSearch = ref(''), offset = ref(0), limit = 50
  const autoRefreshEnabled = ref(true), refreshIntervalMs = ref<RefreshInterval>(defaultRefreshInterval)
  let socket: WebSocket | undefined, retry: ReturnType<typeof setTimeout> | undefined
  let generation = 0, lastSampleReceivedAt = 0
  let processTime = 0, autoRefreshTimer: ReturnType<typeof setTimeout> | undefined
  let clockTimer: ReturnType<typeof setInterval> | undefined
  let autoRefreshPlan: AutoRefreshPlan = createAutoRefreshPlan()
  const processRunner = createLatestRequestRunner()

  function stopAutoRefresh() { clearTimeout(autoRefreshTimer); autoRefreshTimer = undefined; autoRefreshPlan = createAutoRefreshPlan() }
  function stop() { generation++; clearTimeout(retry); socket?.close(); socket = undefined; stopAutoRefresh(); processRunner.cancel() }
  function clearSession() {
    stop(); csrf.value = null; system.value = undefined; top.value = undefined; list.value = undefined; samples.value = []
    connection.value = 'offline'; processTime = 0; error.value = ''
  }
  function clearAutoRefreshTimer() { clearTimeout(autoRefreshTimer); autoRefreshTimer = undefined }
  function normalizePlan() { autoRefreshPlan = normalizeAutoRefreshPlan(autoRefreshPlan); if (!autoRefreshPlan.inFlight && autoRefreshPlan.pendingAt != null) { const delay = Math.max(0, autoRefreshPlan.lastRefresh != null ? autoRefreshPlan.lastRefresh + refreshIntervalMs.value - autoRefreshPlan.pendingAt : 0); scheduleAutoRefresh(delay) } }
  function refreshProcesses(options: { auto?: boolean } = {}) {
    const auto = options.auto === true
    if (auto) autoRefreshPlan.inFlight = true
    const query = new URLSearchParams({ sort: sort.value, order: order.value, limit: String(limit), offset: String(offset.value), search: processSearch.value.trim() })
    void processRunner.run(signal => api<ProcessList>(`/api/processes?${query}`, { signal }), {
      success: result => {
        if (!csrf.value) return
        list.value = result; error.value = ''
        if (auto) {
          const pending = autoRefreshAfterSuccess(autoRefreshPlan)
          if (pending != null && autoRefreshEnabled.value && tab.value === 'processes') scheduleAutoRefresh(Math.max(0, pending + refreshIntervalMs.value - result.sampled_at_unix_ms))
        }
      },
      failure: caught => {
        if (caught instanceof ApiError && caught.status === 401) clearSession()
        else {
          error.value = caught instanceof Error ? caught.message : t('processes.unavailable')
          if (auto) autoRefreshAfterFailure(autoRefreshPlan)
        }
      },
    })
  }
  function scheduleAutoRefresh(delay: number) {
    clearAutoRefreshTimer()
    autoRefreshTimer = setTimeout(() => {
      autoRefreshTimer = undefined
      if (autoRefreshEnabled.value && tab.value === 'processes') void refreshProcesses({ auto: true })
    }, delay)
  }
  function requestAutoRefresh(sampledAt: number) {
    if (!autoRefreshEnabled.value || tab.value !== 'processes') return
    const delay = autoRefreshOnSample(autoRefreshPlan, sampledAt, refreshIntervalMs.value)
    if (delay === 'now') void refreshProcesses({ auto: true })
    else if (!autoRefreshPlan.inFlight) scheduleAutoRefresh(delay)
  }
  function connect() {
    stop()
    const current = generation
    connection.value = 'connecting'
    socket = new WebSocket(`${location.protocol === 'https:' ? 'wss:' : 'ws:'}//${location.host}/api/stream`)
    socket.onopen = () => { if (current === generation) connection.value = 'live' }
    socket.onmessage = event => {
      if (current !== generation) return
      try {
        const message = JSON.parse(event.data) as { schema_version: number; data?: StreamData; error?: { message: string } }
        if (message.schema_version !== 1) throw new Error(t('common.schemaMismatch'))
        if (!message.data) { error.value = t('monitor.waitingSample'); return }
        const data = message.data
        lastSampleReceivedAt = performance.now()
        liveEnd.value = data.system.sampled_at_unix_ms
        system.value = data.system; top.value = data.processes; error.value = ''
        samples.value = appendSample(samples.value, { time: data.system.sampled_at_unix_ms,
          cpu: data.system.cpu_percent, memory: percentage(data.system.memory_used_bytes, data.system.memory_total_bytes),
          swap: percentage(data.system.swap_used_bytes, data.system.swap_total_bytes),
          processCount: data.processes.total_visible, processTime: data.processes.sampled_at_unix_ms,
          networks: data.system.networks, disks: data.system.disks, disksTime: data.system.disks_sampled_at_unix_ms })
        if (tab.value === 'processes' && processTime !== data.processes.sampled_at_unix_ms) requestAutoRefresh(data.processes.sampled_at_unix_ms)
        processTime = data.processes.sampled_at_unix_ms
      } catch (caught) { error.value = caught instanceof Error ? caught.message : t('monitor.streamFailed') }
    }
    socket.onclose = () => {
      if (current !== generation || !csrf.value) return
      connection.value = 'offline'
      if (system.value) {
        const time = system.value.sampled_at_unix_ms + Math.max(1, Math.floor(performance.now() - lastSampleReceivedAt))
        samples.value = appendSample(samples.value, { time, cpu: null, memory: null, swap: null,
          processCount: null, processTime: time, networks: [], disks: [], disksTime: time })
      }
      retry = setTimeout(async () => {
        if (current !== generation || !csrf.value) return
        try { await api<SessionData>('/api/session'); connect() }
        catch (caught) { if (caught instanceof ApiError && caught.status === 401) clearSession(); else connect() }
      }, 2000)
    }
  }
  async function login() {
    loginError.value = ''
    if (!/^[0-9a-fA-F]{64}$/.test(token.value.trim())) { loginError.value = t('monitor.tokenFormat'); return }
    submitting.value = true
    try {
      const result = await api<SessionData>('/api/session', { method: 'POST', body: JSON.stringify({ token: token.value.trim() }) })
      csrf.value = result.csrf_token; token.value = ''; connect()
      if (tab.value === 'processes') void refreshProcesses()
    } catch (caught) { loginError.value = caught instanceof ApiError && caught.status === 401 ? t('monitor.badToken') : caught instanceof Error ? caught.message : t('monitor.loginFailed') }
    finally { submitting.value = false }
  }
  async function logout() {
    try { await api('/api/session', { method: 'DELETE', headers: { 'X-CSRF-Token': csrf.value || '' } }); clearSession() }
    catch (caught) { if (caught instanceof ApiError && caught.status === 401) clearSession(); else error.value = t('monitor.logoutFailed') }
  }
  function selectTab(value: MonitorTab) {
    tab.value = value; history.pushState({}, '', value === 'overview' ? '/' : `/${value}`)
    if (value === 'processes') void refreshProcesses()
  }
  function navigate() { tab.value = currentTab(); if (tab.value === 'processes' && csrf.value) void refreshProcesses() }
  function search() { offset.value = 0; void refreshProcesses() }
  function sortProcesses(field: typeof sort.value) {
    order.value = sort.value === field && order.value === 'desc' ? 'asc' : 'desc'
    sort.value = field
    search()
  }
  function setAutoRefresh(value: boolean) {
    autoRefreshEnabled.value = value
    if (!value) { stopAutoRefresh(); return }
    normalizePlan()
  }
  function setRefreshInterval(value: unknown) {
    const next = refreshInterval(value)
    if (next === refreshIntervalMs.value) return
    refreshIntervalMs.value = next
    if (!autoRefreshEnabled.value) return
    normalizePlan()
  }
  function page(direction: number) { offset.value = Math.max(0, offset.value + direction * limit); void refreshProcesses() }
  onMounted(async () => {
    clockTimer = setInterval(() => {
      if (system.value) liveEnd.value = system.value.sampled_at_unix_ms + Math.floor(performance.now() - lastSampleReceivedAt)
    }, 1000)
    window.addEventListener('popstate', navigate)
    try { const result = await api<SessionData>('/api/session'); csrf.value = result.csrf_token; connect(); if (tab.value === 'processes') void refreshProcesses() }
    catch { /* An absent session displays the login screen. */ }
    finally { checking.value = false }
  })
  onBeforeUnmount(() => { stop(); clearInterval(clockTimer); window.removeEventListener('popstate', navigate) })
  return { csrf, checking, submitting, token, loginError, error, tab, system, top, list, samples, liveEnd, connection, sort, order, processSearch, offset, limit,
    autoRefreshEnabled, refreshIntervalMs, login, logout, clearSession, selectTab, refreshProcesses, search, sortProcesses, page, setAutoRefresh, setRefreshInterval }
}
