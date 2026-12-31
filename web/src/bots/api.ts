import { api, ApiError } from '../api'
import { t } from '../i18n'

/** Matches `AdapterCapabilities` in src/bot/config.rs. */
export type CapabilityStatus =
  | { status: 'supported' }
  | { status: 'unsupported'; reason: string }

export interface AdapterCapabilities {
  process_discovery: CapabilityStatus
  resource_usage: CapabilityStatus
  logs: CapabilityStatus
  diagnostics: CapabilityStatus
}

export interface BotMatchConditions {
  process_name?: string | null
  systemd_unit?: string | null
  cgroup?: string | null
  /** Exact env key/value equality, matched against /proc/<pid>/environ. */
  env?: Record<string, string>
}

/** Matches `BotDefinition` in src/bot/config.rs. */
export interface BotDefinition {
  id: string
  name: string
  adapter_kind: string
  working_dir: string
  log_root?: string | null
  match_conditions: BotMatchConditions
  capabilities: AdapterCapabilities
}

/** Matches `AssociationStatus` in src/bot/process.rs. */
export type AssociationStatus =
  | { status: 'associated' }
  | { status: 'unmatched' }
  | { status: 'conflict'; reason: ConflictReason }
  | { status: 'unavailable'; reason: UnavailableReason }

export type ConflictReason =
  | 'multiple_matching_processes'
  | 'multiple_bots_for_process'
  | 'overlapping_process_trees'
  | 'ambiguous_parent_pid'
  | 'duplicate_process_identity'

export type UnavailableReason =
  | 'no_supported_match_condition'
  | 'unsupported_match_condition'
  | 'process_limit_exceeded'
  | 'process_cache_truncated'
  | 'process_identity_unavailable'
  | 'registry_changed_before_rescan'

export interface ProcessIdentity {
  pid: number
  start_time_unix_seconds: number
}

/** Matches `CgroupResourceUsage` in src/model.rs. */
export type CgroupResourceUsage =
  | { status: 'available'; metrics: CgroupResourceMetrics }
  | { status: 'unavailable'; reason: CgroupUnavailableReason }

export type CgroupUnavailableReason =
  | 'unsupported_version'
  | 'missing_data'
  | 'permission_denied'
  | 'malformed_data'
  | 'unsafe_path'
  | 'limit_exceeded'
  | 'io_error'

export interface CgroupResourceMetrics {
  scope?: { namespace: 'current'; path: string }
  sampled_at_unix_ms: number
  cpu_percent: number | null
  memory_current_bytes: number
  memory_limit_bytes: number | null
}

/** Matches `BotResourceSample` in src/bot/process.rs. This is the runtime
 * state attached to each list item; `null` before the first sample. */
export interface BotResourceSample {
  bot_id: string
  sampled_at_unix_ms: number
  generation: ProcessIdentity | null
  association: AssociationStatus
  cgroup: CgroupResourceUsage
  tree_rss_bytes: number | null
  // Optional for responses/records written before the RSS contract extension.
  rss_accounting?: {
    process_tree_sum?: { shared_memory_may_be_counted_multiple_times: boolean }
    process_set_sum?: { shared_memory_may_be_counted_multiple_times: boolean }
  } | null
  tree_rss_sampled_at_unix_ms?: number | null
  /** Number of processes in the matched set/tree; absent in older records. */
  process_count?: number | null
  /** Live desktop stack. Absent when the sampler saw no stack. */
  desktop?: DesktopStack | null
}

export interface DesktopStack {
  xvfb: boolean
  x11vnc: boolean
  exec_daemon: boolean
  display_processes: boolean
  online: boolean
}

export interface IdentityCard {
  name: string | null
  description: string | null
  description_truncated: boolean
  has_avatar: boolean
  group: string | null
  group_unavailable: boolean
  pinned: boolean | null
  hidden_from_sidebar: boolean | null
}

export interface ActivityCard {
  unavailable_reason: string | null
  last_message_unix_ms: number | null
  user_messages: number | null
  assistant_messages: number | null
  total_messages: number | null
}

export interface DiskCard {
  unavailable_reason: string | null
  total_bytes: number | null
  attachments_bytes: number | null
  assets_bytes: number | null
  blobs_bytes: number | null
  cursor_store_bytes: number | null
  truncated: boolean
  sampled_at_unix_ms: number | null
}

export interface RoutineRecord {
  name: string
  cron: string | null
  enabled: boolean | null
  last_run_at: string | null
  recent_run_status: string | null
}

export interface RoutineCard {
  completeness: string
  notice: string
  unavailable_reason: string | null
  routines: RoutineRecord[]
  routines_truncated: boolean
  completion_inbox_count: number | null
}

export interface BotCard {
  identity: IdentityCard
  activity: ActivityCard
  disk: DiskCard
  routines: RoutineCard
}

export interface MainDesktopCard {
  label: string
  display: string
  unavailable_reason: string | null
  online: boolean | null
  xvfb: boolean | null
  x11vnc: boolean | null
  exec_daemon: boolean | null
  process_count: number | null
  rss_bytes: number | null
  cpu_percent: number | null
  note: string
}

/** Matches `BotListItem` in src/bot/service.rs: `#[serde(flatten)]` definition
 * plus the optional runtime sample. */
export interface BotListItem extends BotDefinition {
  runtime: BotResourceSample | null
  card?: BotCard | null
}

/** Matches `BotListItemPage` in src/bot/service.rs. */
export interface BotListPage {
  page: number
  per_page: number
  total: number
  total_pages: number
  bots: BotListItem[]
  main_desktop?: MainDesktopCard | null
}

export const BOT_PAGE_SIZE = 50

export function listBots(page: number, signal: AbortSignal): Promise<BotListPage> {
  const query = new URLSearchParams({ page: String(page), per_page: String(BOT_PAGE_SIZE) })
  return api<BotListPage>(`/api/bots?${query}`, { signal, timeoutMs: 20000 })
}

export interface BotHistoryResult {
  bot_id: string
  from_unix_ms?: number
  to_unix_ms?: number
  sample_interval_ms?: number
  dropped_samples?: number
  truncated: boolean
  records: { bucket_unix_ms?: number; sampled_at_unix_ms: number; sample: BotResourceSample }[]
  events: { at_unix_ms: number; event: {
    bot_id: string
    kind: string
    generation: ProcessIdentity | null
  } }[]
}

export interface BotWindow { from_unix_ms: number; to_unix_ms: number }
export interface BotLogs {
  lines: { timestamp_unix_ms: number | null; text: string }[]
  returned_bytes: number
  scanned_bytes: number
  source_file_bytes: number
  truncated: boolean
  rotated: boolean
  appended_during_read: boolean
  omitted_long_lines: number
  skipped_without_timestamp: number
}
export interface BotDiagnosis {
  bot_id: string
  analyzed_at_unix_ms: number
  analysis_window: BotWindow
  observed_window: BotWindow | null
  sample_interval_ms: number
  input_truncated: boolean
  output_truncated: boolean
  rules: { finding: string; metric: string; semantics: string; threshold: Record<string, unknown> }[]
  findings: { kind: string; severity: string; window: BotWindow | null; threshold: Record<string, unknown> | null;
    evidence: Record<string, unknown>[]; omitted_evidence: number }[]
  unavailable_metrics: { metric: string; reason: string }[]
}

export const BOT_DETAIL_HISTORY_LIMIT = 1000
export const BOT_DETAIL_LOG_LINES = 200
export const BOT_DETAIL_LOG_BYTES = 65_536

function botPath(id: string) { return `/api/bots/${encodeURIComponent(id)}` }
function windowQuery(window: BotWindow) {
  return new URLSearchParams({ from: String(window.from_unix_ms), to: String(window.to_unix_ms), limit: String(BOT_DETAIL_HISTORY_LIMIT) })
}
export function getBot(id: string, signal: AbortSignal) {
  return api<BotListItem>(botPath(id), { signal, timeoutMs: 20000 })
}
export async function getBotHistory(id: string, window: BotWindow, signal: AbortSignal) {
  const data = await api<BotHistoryResult>(`${botPath(id)}/history?${windowQuery(window)}`, { signal })
  if (data.bot_id !== id || data.records.length > BOT_DETAIL_HISTORY_LIMIT || data.events.length > 512
    || data.records.some(row => row.sample.bot_id !== id || row.sampled_at_unix_ms !== row.sample.sampled_at_unix_ms)
    || data.events.some(row => row.event.bot_id !== id)) throw new Error(t('botsApi.historyIdentity'))
  return data
}
export async function getBotDiagnosis(id: string, window: BotWindow, signal: AbortSignal) {
  const data = await api<BotDiagnosis>(`${botPath(id)}/diagnose?${windowQuery(window)}`, { signal })
  if (data.bot_id !== id || data.findings.length > 5 || data.unavailable_metrics.length > 16) throw new Error(t('botsApi.diagnosisIdentity'))
  return data
}
export async function getBotLogs(id: string, path: string, window: BotWindow, filterTime: boolean, signal: AbortSignal) {
  const query = new URLSearchParams({ path, tail_lines: String(BOT_DETAIL_LOG_LINES), max_bytes: String(BOT_DETAIL_LOG_BYTES) })
  if (filterTime) {
    query.set('since_unix_ms', String(window.from_unix_ms))
    query.set('until_unix_ms', String(window.to_unix_ms))
  }
  const data = await api<BotLogs>(`${botPath(id)}/logs?${query}`, { signal })
  const size = new TextEncoder().encode(data.lines.map(line => line.text).join('')).byteLength
  if (data.lines.length > BOT_DETAIL_LOG_LINES || size > BOT_DETAIL_LOG_BYTES || data.returned_bytes !== size) throw new Error(t('botsApi.logLimit'))
  return data
}

export type BotResourceMetric = 'cpu' | 'memory' | 'rss'
export function botResourceSeries(history: BotHistoryResult, metric: BotResourceMetric): [number, number | null][] {
  const points: [number, number | null][] = []
  let previous: BotHistoryResult['records'][number] | undefined
  for (const record of [...history.records].sort((a, b) => a.sampled_at_unix_ms - b.sampled_at_unix_ms)) {
    const { sample } = record
    const time = sample.sampled_at_unix_ms
    const gap = previous && history.sample_interval_ms != null && (record.bucket_unix_ms != null && previous.bucket_unix_ms != null
      ? record.bucket_unix_ms - previous.bucket_unix_ms > history.sample_interval_ms
      : time - previous.sampled_at_unix_ms > history.sample_interval_ms * 1.5)
    if (previous && (!sameGeneration(previous.sample.generation, sample.generation) || gap)) {
      points.push([time - 1, null])
    }
    let value: number | null = null
    // Env-matched process sets have no single generation; membership changes
    // are already reflected in process_count, so generation is not required.
    const isProcessSet = !!sample.rss_accounting?.process_set_sum
    if (sample.association.status === 'associated' && (sample.generation || isProcessSet)) {
      if (metric === 'rss') {
        const accounting = sample.rss_accounting?.process_tree_sum ?? sample.rss_accounting?.process_set_sum
        if (accounting && sample.tree_rss_sampled_at_unix_ms != null
          && time >= sample.tree_rss_sampled_at_unix_ms && time - sample.tree_rss_sampled_at_unix_ms <= BOT_SAMPLE_MAX_AGE_MS) value = sample.tree_rss_bytes
      } else if (sample.cgroup.status === 'available' && sample.cgroup.metrics.sampled_at_unix_ms <= time
        && time - sample.cgroup.metrics.sampled_at_unix_ms <= BOT_SAMPLE_MAX_AGE_MS) {
        value = metric === 'cpu' ? sample.cgroup.metrics.cpu_percent : sample.cgroup.metrics.memory_current_bytes
      }
    }
    points.push([time, value != null && Number.isFinite(value) ? value : null])
    previous = record
  }
  return points
}

export type BotState = 'running' | 'restarted' | 'unavailable'
export interface BotOverview {
  bot: BotListItem
  state: BotState
  statusLabel: string
  statusReason: string
  sampledAt: number | null
  generation: ProcessIdentity | null
  restartedAt: number | null
  cpu: number | null
  memory: number | null
  memoryLimit: number | null
  cgroupSampledAt: number | null
  cgroupPath: string | null
  treeRss: number | null
  treeRssSampledAt: number | null
  rssShared: boolean | null
  rssReason: string
  resourceReason: string
  requestError: string
}

export const BOT_LIMIT = 128
export const BOT_VIEW_PAGE_SIZE = 10
export const BOT_CACHE_TTL_MS = 10_000
export const BOT_SAMPLE_MAX_AGE_MS = 75_000
const HISTORY_WINDOW_MS = 120_000
const HISTORY_LIMIT = 8
const REQUEST_CONCURRENCY = 4

const REASON_KEYS = [
  'unsupported_version', 'permission_denied', 'missing_data', 'malformed_data', 'unsafe_path',
  'limit_exceeded', 'io_error', 'no_supported_match_condition', 'unsupported_match_condition',
  'process_limit_exceeded', 'process_cache_truncated', 'process_identity_unavailable',
  'registry_changed_before_rescan', 'multiple_matching_processes', 'multiple_bots_for_process',
  'overlapping_process_trees', 'ambiguous_parent_pid', 'duplicate_process_identity',
] as const

const reasonLabel = (reason?: string) =>
  reason && (REASON_KEYS as readonly string[]).includes(reason)
    ? t(`botsApi.${reason}`)
    : t('botsApi.dataUnavailable')
const sameGeneration = (a: ProcessIdentity | null, b: ProcessIdentity | null) =>
  a != null && b != null && a.pid === b.pid && a.start_time_unix_seconds === b.start_time_unix_seconds

export function botOverview(bot: BotListItem, history?: BotHistoryResult, now = Date.now(), requestError = ''): BotOverview {
  const result: BotOverview = {
    bot, state: 'unavailable', statusLabel: t('botsApi.statusUnavailable'), statusReason: requestError || t('botsApi.noSampleTwoMin'),
    sampledAt: null, generation: null, restartedAt: null, cpu: null, memory: null, memoryLimit: null,
    cgroupPath: null, cgroupSampledAt: null, treeRss: null, treeRssSampledAt: null, rssShared: null,
    rssReason: t('botsApi.noTreeRss'), resourceReason: requestError || t('botsApi.noSample'), requestError,
  }
  if (history && history.bot_id !== bot.id) throw new Error(t('botsApi.resourceIdentity'))
  const historical = history?.records.reduce<BotResourceSample | undefined>((previous, record) => {
    if (record.sample.bot_id !== bot.id || record.sampled_at_unix_ms !== record.sample.sampled_at_unix_ms) throw new Error(t('botsApi.sampleIdentity'))
    return !previous || record.sample.sampled_at_unix_ms > previous.sampled_at_unix_ms ? record.sample : previous
  }, undefined)
  // A current null/unavailable runtime must never be replaced by an old running sample.
  const latest = 'runtime' in bot ? bot.runtime : history?.truncated ? undefined : historical
  if (!latest) return { ...result, statusReason: 'runtime' in bot ? t('botsApi.waitFirst') : result.statusReason }
  if (latest.bot_id !== bot.id) throw new Error(t('botsApi.runtimeIdentity'))
  result.sampledAt = latest.sampled_at_unix_ms
  if (now - latest.sampled_at_unix_ms > BOT_SAMPLE_MAX_AGE_MS || latest.sampled_at_unix_ms > now) {
    return { ...result, statusReason: t('botsApi.sampleExpiredRefresh'), resourceReason: t('botsApi.sampleExpired') }
  }
  if (latest.association.status !== 'associated') {
    result.statusReason = latest.association.status === 'unmatched' ? t('botsApi.unmatched')
      : latest.association.status === 'conflict' ? t('botsApi.conflictPrefix', { reason: reasonLabel(latest.association.reason) })
        : latest.association.status === 'unavailable' ? reasonLabel(latest.association.reason) : t('botsApi.process_identity_unavailable')
    result.resourceReason = t('botsApi.noAssociation')
    return result
  }
  const isProcessSet = !!latest.rss_accounting?.process_set_sum
  if (!latest.generation && !isProcessSet) {
    result.statusReason = t('botsApi.process_identity_unavailable')
    result.resourceReason = t('botsApi.noAssociation')
    return result
  }
  result.generation = latest.generation
  for (const { at_unix_ms, event } of history?.truncated ? [] : history?.events ?? []) {
    if (event.bot_id === bot.id && event.kind === 'process_restarted' && at_unix_ms <= now && at_unix_ms >= now - 60_000
      && sameGeneration(event.generation, latest.generation)) result.restartedAt = Math.max(result.restartedAt ?? 0, at_unix_ms)
  }
  result.state = result.restartedAt != null ? 'restarted' : 'running'
  result.statusLabel = result.restartedAt != null ? t('botsApi.recentRestart') : t('botsApi.running')
  result.statusReason = result.restartedAt != null
    ? t('botsApi.generationChanged')
    : isProcessSet
      ? t('botsApi.processSetConfirmed')
      : t('botsApi.associationConfirmed')
  const accounting = latest.rss_accounting?.process_tree_sum ?? latest.rss_accounting?.process_set_sum
  if (latest.tree_rss_bytes == null) result.rssReason = isProcessSet ? t('botsApi.setRssUnavailable') : t('botsApi.treeRssUnavailable')
  else if (!accounting || latest.tree_rss_sampled_at_unix_ms == null) result.rssReason = isProcessSet ? t('botsApi.setRssMissingMeta') : t('botsApi.treeRssMissingMeta')
  else {
    result.treeRssSampledAt = latest.tree_rss_sampled_at_unix_ms
    if (now - result.treeRssSampledAt > BOT_SAMPLE_MAX_AGE_MS || result.treeRssSampledAt > latest.sampled_at_unix_ms) result.rssReason = isProcessSet ? t('botsApi.setRssStale') : t('botsApi.treeRssStale')
    else {
      result.treeRss = latest.tree_rss_bytes
      result.rssShared = accounting.shared_memory_may_be_counted_multiple_times
      result.rssReason = result.rssShared
        ? (isProcessSet ? t('botsApi.sharedPagesSet') : t('botsApi.sharedPagesTree'))
        : (isProcessSet ? t('botsApi.sumSet') : t('botsApi.sumTree'))
    }
  }
  if (latest.cgroup.status === 'available') {
    const metrics = latest.cgroup.metrics
    if (now - metrics.sampled_at_unix_ms > BOT_SAMPLE_MAX_AGE_MS || metrics.sampled_at_unix_ms > now) {
      result.resourceReason = t('botsApi.cgroupExpired')
      return result
    }
    result.cgroupSampledAt = metrics.sampled_at_unix_ms
    result.cgroupPath = metrics.scope?.path === 'process-set' ? null : (metrics.scope?.path ?? null)
    result.cpu = metrics.cpu_percent
    result.memory = metrics.memory_current_bytes
    result.memoryLimit = metrics.memory_limit_bytes
    result.resourceReason = metrics.cpu_percent == null ? t('botsApi.cpuWarmup') : ''
  } else result.resourceReason = reasonLabel(latest.cgroup.reason)
  return result
}

export function freshBotOverview(row: BotOverview, now: number): BotOverview {
  if (row.sampledAt != null && now - row.sampledAt > BOT_SAMPLE_MAX_AGE_MS) return {
    ...row, state: 'unavailable', statusLabel: t('botsApi.statusUnavailable'), statusReason: t('botsApi.sampleExpiredRefresh'), generation: null,
    cpu: null, memory: null, memoryLimit: null, cgroupPath: null, treeRss: null,
    resourceReason: t('botsApi.sampleExpired'), rssReason: t('botsApi.sampleExpired'),
  }
  let value = row
  if (row.restartedAt != null && row.state === 'restarted' && now - row.restartedAt > 60_000) value = { ...value, state: 'running', statusLabel: t('botsApi.running'), statusReason: t('botsApi.associationConfirmed') }
  if (row.treeRssSampledAt != null && now - row.treeRssSampledAt > BOT_SAMPLE_MAX_AGE_MS) value = { ...value, treeRss: null, rssReason: t('botsApi.treeRssSourceExpired') }
  if (row.cgroupSampledAt != null && now - row.cgroupSampledAt > BOT_SAMPLE_MAX_AGE_MS) value = { ...value, cpu: null, memory: null, memoryLimit: null, cgroupPath: null, resourceReason: t('botsApi.cgroupExpired') }
  return value
}


// One client belongs to one mounted, authenticated view. Only summaries are cached.
export function createBotClient() {
  let registry: { at: number; bots: BotListItem[]; mainDesktop: MainDesktopCard | null } | undefined
  const cache = new Map<string, { at: number; value: BotOverview }>()

  async function list(signal: AbortSignal, force: boolean): Promise<{ bots: BotListItem[]; mainDesktop: MainDesktopCard | null }> {
    if (!force && registry && Date.now() - registry.at < BOT_CACHE_TTL_MS) return { bots: registry.bots, mainDesktop: registry.mainDesktop }
    const bots: BotListItem[] = []
    let mainDesktop: MainDesktopCard | null = null
    let total = 0
    for (let page = 1; page <= Math.max(1, Math.ceil(total / 50)); page++) {
      signal.throwIfAborted()
      const data = await api<BotListPage>(`/api/bots?page=${page}&per_page=50`, { signal, timeoutMs: 20000 })
      signal.throwIfAborted()
      if (!Number.isInteger(data.total) || data.total < 0 || data.total > BOT_LIMIT || data.page !== page
        || data.per_page !== 50 || data.total_pages !== Math.ceil(data.total / 50)
        || data.bots.length !== Math.max(0, Math.min(50, data.total - (page - 1) * 50))
        || (page > 1 && data.total !== total)) throw new Error(t('botsApi.pageInvalid'))
      total = data.total
      if (page === 1) mainDesktop = data.main_desktop ?? null
      bots.push(...data.bots)
    }
    if (new Set(bots.map(bot => bot.id)).size !== bots.length) throw new Error(t('botsApi.duplicateIds'))
    registry = { at: Date.now(), bots, mainDesktop }
    const ids = new Set(bots.map(bot => bot.id))
    for (const id of cache.keys()) if (!ids.has(id)) cache.delete(id)
    return { bots, mainDesktop }
  }

  async function load(signal: AbortSignal, force = false): Promise<{ rows: BotOverview[]; mainDesktop: MainDesktopCard | null }> {
    const { bots, mainDesktop } = await list(signal, force)
    const rows: BotOverview[] = new Array(bots.length)
    let next = 0
    await Promise.all(Array.from({ length: Math.min(REQUEST_CONCURRENCY, bots.length) }, async () => {
      while (next < bots.length) {
        signal.throwIfAborted()
        const index = next++, bot = bots[index]!
        const previous = cache.get(bot.id)
        if (!force && previous && Date.now() - previous.at < BOT_CACHE_TTL_MS
          && previous.value.sampledAt === (bot.runtime?.sampled_at_unix_ms ?? null)
          && (previous.value.sampledAt == null || Date.now() - previous.value.sampledAt <= BOT_SAMPLE_MAX_AGE_MS)) {
          rows[index] = { ...previous.value, bot }
          continue
        }
        const to = Date.now()
        const query = new URLSearchParams({ from: String(to - HISTORY_WINDOW_MS), to: String(to), limit: String(HISTORY_LIMIT) })
        try {
          const history = await api<BotHistoryResult>(`/api/bots/${encodeURIComponent(bot.id)}/history?${query}`, { signal })
          signal.throwIfAborted()
          if (history.records.length > HISTORY_LIMIT || history.events.length > 512) throw new Error(t('botsApi.resourceLimit'))
          const value = botOverview(bot, history)
          if (history.truncated) value.requestError = t('botsApi.restartTruncated')
          cache.delete(bot.id)
          cache.set(bot.id, { at: Date.now(), value })
          if (cache.size > BOT_LIMIT) cache.delete(cache.keys().next().value!)
          rows[index] = value
        } catch (error) {
          if (signal.aborted) throw error
          if (error instanceof ApiError && error.status === 401) throw error
          cache.delete(bot.id)
          rows[index] = botOverview(bot, undefined, Date.now(), error instanceof Error ? error.message : t('botsApi.resourceRequestFailed'))
        }
      }
    }))
    return { rows, mainDesktop }
  }
  return { load, clear: () => { registry = undefined; cache.clear() } }
}

export function botGroupOptions(rows: BotOverview[]): string[] {
  const names = new Set<string>()
  for (const row of rows) {
    const name = row.bot.card?.identity.group
    if (name) names.add(name)
  }
  return [...names].sort((left, right) => left.localeCompare(right))
}

export function filterBots(rows: BotOverview[], search: string, state: string, source: string, group = ''): BotOverview[] {
  const term = search.trim().toLocaleLowerCase()
  return rows.filter(row => (!term || [row.bot.id, row.bot.name, row.bot.card?.identity.name ?? '', row.bot.card?.identity.description ?? '', row.bot.adapter_kind, row.bot.working_dir].some(value => value.toLocaleLowerCase().includes(term)))
    && (!state || row.state === state)
    && (!source || (source === 'cgroup' ? row.memory != null : source === 'process_tree' ? row.treeRss != null : row.memory == null && row.treeRss == null))
    && matchesGroup(row, group))
}

function matchesGroup(row: BotOverview, group: string): boolean {
  if (!group) return true
  const identity = row.bot.card?.identity
  if (!identity || identity.group_unavailable) return false
  if (group === 'ungrouped') return !identity.group
  return identity.group === group
}

function rankValue(row: BotOverview, sort: string): number | null {
  if (sort === 'activity') {
    const activity = row.bot.card?.activity
    if (!activity || activity.unavailable_reason) return null
    return activity.last_message_unix_ms
  }
  if (sort === 'disk') {
    const disk = row.bot.card?.disk
    if (!disk || disk.unavailable_reason) return null
    return disk.total_bytes
  }
  if (sort === 'rss') return row.treeRss
  if (sort === 'cpu') return row.cpu
  return null
}

/** Higher resource and newer activity come first. Missing values stay at the end. */
export function sortBots(rows: BotOverview[], sort: string): BotOverview[] {
  if (!sort || sort === 'default') return rows
  return rows
    .map((row, index) => ({ row, index }))
    .sort((a, b) => {
      if (sort === 'name') {
        const left = a.row.bot.card?.identity.name || a.row.bot.name
        const right = b.row.bot.card?.identity.name || b.row.bot.name
        const cmp = left.localeCompare(right)
        return cmp || a.index - b.index
      }
      const left = rankValue(a.row, sort)
      const right = rankValue(b.row, sort)
      if (left == null && right == null) return a.index - b.index
      if (left == null) return 1
      if (right == null) return -1
      return right - left || a.index - b.index
    })
    .map(item => item.row)
}
