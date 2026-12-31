import type { HistoryMetric, HistoryObject, HistoryPoint, HistoryResolution, HistoryResult, MetricSummary, ProcessHistoryRecord, ProcessHistoryResult } from './types'

export const HISTORY_POINT_LIMIT = 2000

export interface HistoryQueryOptions {
  from: number
  to: number
  object: HistoryObject
  resolution: HistoryResolution
  limit?: number
  deviceId?: string
  process?: { pid: number; startTimeUnixSeconds: number }
}

export function historyQueryUrl(options: HistoryQueryOptions): string {
  const limit = Math.min(HISTORY_POINT_LIMIT, Math.max(1, Math.floor(options.limit ?? HISTORY_POINT_LIMIT)))
  const query = new URLSearchParams({ from: String(options.from), to: String(options.to), limit: String(limit),
    object: options.object, resolution: options.resolution })
  if (options.deviceId) query.set('device_id', options.deviceId)
  if (options.process) {
    query.set('pid', String(options.process.pid))
    query.set('start_time_unix_seconds', String(options.process.startTimeUnixSeconds))
  }
  return `/api/history?${query}`
}

export function createLatestRequestRunner() {
  let sequence = 0
  let controller: AbortController | undefined
  return {
    async run<T>(request: (signal: AbortSignal) => Promise<T>, handlers: {
      success: (value: T) => void
      failure: (error: unknown) => void
      finally?: () => void
    }): Promise<void> {
      const current = ++sequence
      controller?.abort()
      const active = new AbortController()
      controller = active
      try {
        const value = await request(active.signal)
        if (current === sequence) handlers.success(value)
      } catch (error) {
        // A superseded or timed-out request aborts; that is not a user-visible failure.
        if (current === sequence && !(error instanceof DOMException && error.name === 'AbortError')) handlers.failure(error)
      } finally {
        if (current === sequence) {
          controller = undefined
          handlers.finally?.()
        }
      }
    },
    cancel(): void {
      sequence++
      controller?.abort()
      controller = undefined
    }
  }
}

export function localDateTime(time: number): string {
  const date = new Date(time)
  return new Date(time - date.getTimezoneOffset() * 60_000).toISOString().slice(0, 16)
}

function metricValue(point: HistoryPoint, metric: HistoryMetric, entityId?: string): MetricSummary {
  if (metric === 'load') return point.load_average[0]!
  if (metric === 'process_count') return point.process_count
  if (metric === 'process_cpu_percent' || metric === 'process_rss_bytes') return emptyMetric
  if (metric === 'network_received') return point.networks.find(item => item.id === entityId)?.received_bytes_per_second ?? emptyMetric
  if (metric === 'network_transmitted') return point.networks.find(item => item.id === entityId)?.transmitted_bytes_per_second ?? emptyMetric
  if (metric === 'disk_read') return point.disks.find(item => item.id === entityId)?.read_bytes_per_second ?? emptyMetric
  if (metric === 'disk_written') return point.disks.find(item => item.id === entityId)?.written_bytes_per_second ?? emptyMetric
  return point[metric]
}

const emptyMetric: MetricSummary = { average: null, peak: null, samples: 0 }

export function historySummary(points: HistoryPoint[], metric: HistoryMetric, entityId?: string): MetricSummary {
  let sum = 0, samples = 0, peak: number | null = null
  for (const point of points) {
    const value = metricValue(point, metric, entityId)
    if (value.average != null) { sum += value.average * value.samples; samples += value.samples }
    if (value.peak != null) peak = Math.max(peak ?? value.peak, value.peak)
  }
  return { average: samples ? sum / samples : null, peak, samples }
}

// Insert explicit nulls at missing buckets so an outage is visible as a gap.
export function historySeries(result: HistoryResult, metric: HistoryMetric, statistic: 'average' | 'peak', entityId?: string): [number, number | null][] {
  const data: [number, number | null][] = []
  let previousEnd = 0
  for (const point of result.points) {
    if (previousEnd && point.from_unix_ms > previousEnd) data.push([previousEnd, null])
    const value = metricValue(point, metric, entityId)
    data.push([point.from_unix_ms, value[statistic]])
    previousEnd = point.to_unix_ms
  }
  return data
}

function processValue(record: ProcessHistoryRecord, metric: HistoryMetric): number | null {
  if (metric === 'process_cpu_percent') return record.process.cpu_percent
  if (metric === 'process_rss_bytes') return record.process.rss_bytes
  return null
}

export function processHistorySummary(records: ProcessHistoryRecord[], metric: HistoryMetric): MetricSummary {
  let sum = 0, samples = 0, peak: number | null = null
  for (const record of records) {
    const value = processValue(record, metric)
    if (value == null || !Number.isFinite(value)) continue
    sum += value
    samples++
    peak = Math.max(peak ?? value, value)
  }
  return { average: samples ? sum / samples : null, peak, samples }
}

export function processHistorySeries(result: ProcessHistoryResult, metric: HistoryMetric): [number, number | null][] {
  const records = [...result.records].sort((left, right) => left.bucket_unix_ms - right.bucket_unix_ms)
  const data: [number, number | null][] = []
  let previousBucket: number | undefined
  for (const record of records) {
    if (previousBucket != null && record.bucket_unix_ms > previousBucket + result.bucket_width_ms) {
      data.push([previousBucket + result.bucket_width_ms, null])
    }
    data.push([record.bucket_unix_ms, processValue(record, metric)])
    previousBucket = record.bucket_unix_ms
  }
  return data
}
