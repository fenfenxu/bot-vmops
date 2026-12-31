import type { Sample } from './types'
import { currentLocale, localeTag, t } from './i18n'

export function percentage(used: number | null | undefined, total: number | null | undefined): number | null {
  return used != null && total != null && total > 0 ? Math.min(100, Math.max(0, used / total * 100)) : null
}
export function bytes(value: number | null | undefined): string {
  if (value == null || !Number.isFinite(value)) return '—'
  const units = ['B', 'KiB', 'MiB', 'GiB', 'TiB']
  const index = Math.min(4, Math.max(0, Math.floor(Math.log2(Math.max(1, value)) / 10)))
  return `${(value / 1024 ** index).toFixed(index === 0 ? 0 : 1)} ${units[index]}`
}
export function percent(value: number | null | undefined): string {
  if (value == null || !Number.isFinite(value)) return '—'
  const formatter = new Intl.NumberFormat(localeTag(currentLocale()), { useGrouping: false, maximumFractionDigits: 2 })
  return `${formatter.format(value)}%`
}
export function clock(value: number): string {
  return new Date(value).toLocaleTimeString(localeTag(currentLocale()), { hour12: false })
}
export function exactClock(value: number): string {
  if (!Number.isFinite(value)) return '—'
  const date = new Date(value)
  const pad = (part: number, width = 2) => String(part).padStart(width, '0')
  return `${pad(date.getHours())}:${pad(date.getMinutes())}:${pad(date.getSeconds())}.${pad(date.getMilliseconds(), 3)}`
}
export function uptime(seconds: number): string {
  const days = Math.floor(seconds / 86400)
  const hours = Math.floor(seconds % 86400 / 3600)
  const minutes = Math.floor(seconds % 3600 / 60)
  if (days > 0) return t('metrics.daysHours', { days, hours })
  if (hours > 0) return t('metrics.hoursMinutes', { hours, minutes })
  return t('metrics.minutes', { minutes })
}
export const liveWindowMs = 60_000
export function appendSample(samples: Sample[], sample: Sample): Sample[] {
  if ((samples.at(-1)?.time ?? -Infinity) >= sample.time) return samples
  return [...samples.filter(previous => previous.time >= sample.time - liveWindowMs), sample].slice(-512)
}

/** Same-tab key for the ~60s live sample buffer. A refresh restores it; closing the tab drops it. */
export const liveSamplesStorageKey = 'bot-vm-ops.live-samples'
const maxStoredPayloadChars = 2_000_000
const maxStoredDevices = 64
const liveSampleClockSkewMs = 2_000

export type LiveSampleStorage = Pick<Storage, 'getItem' | 'setItem' | 'removeItem'>

function finiteNumber(value: unknown): number | undefined {
  return typeof value === 'number' && Number.isFinite(value) ? value : undefined
}
function finiteOrNull(value: unknown): number | null | undefined {
  if (value == null) return null
  return finiteNumber(value)
}
function parseStoredNetwork(value: unknown): Sample['networks'][number] | undefined {
  if (!value || typeof value !== 'object') return
  const network = value as Record<string, unknown>
  if (typeof network.name !== 'string') return
  const received = finiteOrNull(network.received_bytes_per_second)
  const transmitted = finiteOrNull(network.transmitted_bytes_per_second)
  if (received === undefined || transmitted === undefined) return
  return { name: network.name, received_bytes_per_second: received, transmitted_bytes_per_second: transmitted }
}
function parseStoredDisk(value: unknown): Sample['disks'][number] | undefined {
  if (!value || typeof value !== 'object') return
  const disk = value as Record<string, unknown>
  if (typeof disk.name !== 'string' || typeof disk.mount_point !== 'string') return
  const total = finiteOrNull(disk.total_bytes)
  const available = finiteOrNull(disk.available_bytes)
  const read = finiteOrNull(disk.read_bytes_per_second)
  const written = finiteOrNull(disk.written_bytes_per_second)
  if (total === undefined || available === undefined || read === undefined || written === undefined) return
  return { name: disk.name, mount_point: disk.mount_point, total_bytes: total, available_bytes: available,
    read_bytes_per_second: read, written_bytes_per_second: written }
}
function parseStoredSample(value: unknown): Sample | undefined {
  if (!value || typeof value !== 'object') return
  const sample = value as Record<string, unknown>
  const time = finiteNumber(sample.time)
  const processTime = finiteNumber(sample.processTime)
  const disksTime = finiteNumber(sample.disksTime)
  const cpu = finiteOrNull(sample.cpu)
  const memory = finiteOrNull(sample.memory)
  const swap = finiteOrNull(sample.swap)
  const processCount = finiteOrNull(sample.processCount)
  if (time === undefined || processTime === undefined || disksTime === undefined
    || cpu === undefined || memory === undefined || swap === undefined || processCount === undefined) return
  if (!Array.isArray(sample.networks) || !Array.isArray(sample.disks)) return
  if (sample.networks.length > maxStoredDevices || sample.disks.length > maxStoredDevices) return
  const networks: Sample['networks'] = []
  for (const item of sample.networks) {
    const network = parseStoredNetwork(item)
    if (!network) return
    networks.push(network)
  }
  const disks: Sample['disks'] = []
  for (const item of sample.disks) {
    const disk = parseStoredDisk(item)
    if (!disk) return
    disks.push(disk)
  }
  return { time, cpu, memory, swap, processCount, processTime, networks, disks, disksTime }
}
export function serializeLiveSamples(samples: readonly Sample[]): string {
  const end = samples.at(-1)?.time ?? 0
  return JSON.stringify(samples.filter(sample => sample.time >= end - liveWindowMs && sample.time <= end).slice(-512))
}
export function parseLiveSamples(raw: string | null, now: number): Sample[] {
  if (!raw || raw.length > maxStoredPayloadChars || !Number.isFinite(now)) return []
  let parsed: unknown
  try { parsed = JSON.parse(raw) } catch { return [] }
  if (!Array.isArray(parsed)) return []
  const ordered: Sample[] = []
  for (const sample of parsed.flatMap(item => {
    const stored = parseStoredSample(item)
    return stored ? [stored] : []
  }).sort((left, right) => left.time - right.time)) {
    if (sample.time < now - liveWindowMs || sample.time > now + liveSampleClockSkewMs) continue
    if ((ordered.at(-1)?.time ?? -Infinity) >= sample.time) continue
    ordered.push(sample)
  }
  return ordered.slice(-512)
}
export function readLiveSamples(storage: LiveSampleStorage | null | undefined, now: number): Sample[] {
  if (!storage) return []
  try { return parseLiveSamples(storage.getItem(liveSamplesStorageKey), now) } catch { return [] }
}
export function writeLiveSamples(storage: LiveSampleStorage | null | undefined, samples: readonly Sample[]): void {
  if (!storage) return
  try {
    if (samples.length === 0) storage.removeItem(liveSamplesStorageKey)
    else storage.setItem(liveSamplesStorageKey, serializeLiveSamples(samples))
  } catch { /* Private mode and quota failures leave the in-memory window intact. */ }
}
export function liveBufferEnd(samples: readonly Sample[], now: number): number {
  const latest = samples.at(-1)?.time
  return Math.max(now, latest != null && Number.isFinite(latest) ? latest : now)
}
export function browserLiveSampleStorage(): LiveSampleStorage | undefined {
  try { return globalThis.sessionStorage } catch { return undefined }
}
export const refreshIntervals = [2000, 5000, 10000] as const
export type RefreshInterval = (typeof refreshIntervals)[number]
export const defaultRefreshInterval: RefreshInterval = 5000
export function refreshInterval(value: unknown): RefreshInterval {
  return refreshIntervals.includes(value as RefreshInterval) ? (value as RefreshInterval) : defaultRefreshInterval
}
export type AutoRefreshPlan = { lastRefresh: number | null; pendingAt: number | null; inFlight: boolean }
export function createAutoRefreshPlan(): AutoRefreshPlan { return { lastRefresh: null, pendingAt: null, inFlight: false } }
export function normalizeAutoRefreshPlan(plan: AutoRefreshPlan): AutoRefreshPlan {
  const lastRefresh = Number.isFinite(plan.lastRefresh) ? plan.lastRefresh : null
  const pendingAt = Number.isFinite(plan.pendingAt) ? plan.pendingAt : null
  return { lastRefresh, pendingAt, inFlight: plan.inFlight === true }
}
export function autoRefreshOnSample(plan: AutoRefreshPlan, sampledAt: number, intervalMs: number): 'now' | number {
  if (!Number.isFinite(sampledAt)) return 0
  if (plan.inFlight) {
    plan.pendingAt = plan.pendingAt == null ? sampledAt : Math.max(plan.pendingAt, sampledAt)
    return plan.lastRefresh == null ? 0 : Math.max(0, plan.lastRefresh + intervalMs - sampledAt)
  }
  if (plan.lastRefresh == null || sampledAt >= plan.lastRefresh + intervalMs) {
    plan.lastRefresh = sampledAt
    plan.inFlight = true
    return 'now'
  }
  const delay = plan.lastRefresh + intervalMs - sampledAt
  plan.pendingAt = plan.pendingAt == null ? sampledAt : Math.max(plan.pendingAt, sampledAt)
  return delay
}
export function autoRefreshAfterFailure(plan: AutoRefreshPlan): { retryAt: number | null; stop: boolean } {
  plan.inFlight = false
  const retryAt = plan.pendingAt
  plan.pendingAt = null
  if (retryAt != null) return { retryAt, stop: true }
  return { retryAt: null, stop: false }
}
export function autoRefreshAfterSuccess(plan: AutoRefreshPlan): number | null {
  plan.inFlight = false
  const retryAt = plan.pendingAt
  plan.pendingAt = null
  if (retryAt == null) return null
  plan.lastRefresh = retryAt
  return retryAt
}
