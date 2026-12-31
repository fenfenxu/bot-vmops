import { describe, expect, it } from 'vitest'
import { createLatestRequestRunner, historyQueryUrl, historySeries, historySummary, processHistorySeries, processHistorySummary } from './history'
import type { HistoryPoint, HistoryResult, MetricSummary, ProcessHistoryResult } from './types'
const metric = (average: number | null, samples: number, peak = average): MetricSummary => ({ average, samples, peak })
function point(start: number, value: MetricSummary): HistoryPoint {
  return { from_unix_ms: start, to_unix_ms: start + 10_000, samples: value.samples,
    cpu_percent: value, memory_percent: value, swap_percent: value,
    memory_used_bytes: value, memory_total_bytes: value, swap_used_bytes: value, swap_total_bytes: value,
    load_average: [value, value, value], process_count: value,
    networks: [{ id: 'eth0-id', name: 'eth0', received_bytes_per_second: value, transmitted_bytes_per_second: value }],
    disks: [{ id: 'root-id', name: 'nvme0n1', mount_point: '/', read_bytes_per_second: value, written_bytes_per_second: value }],
    networks_truncated: false, disks_truncated: false }
}
describe('persisted history presentation', () => {
  it('weights unequal buckets by valid sample counts and keeps spikes', () => {
    const summary = historySummary([point(0, metric(10, 1)), point(10_000, metric(null, 0)), point(20_000, metric(40, 3, 100))], 'cpu_percent')
    expect(summary).toEqual({ average: 32.5, peak: 100, samples: 4 })
    expect(historySummary([point(0, metric(null, 0))], 'swap_percent')).toEqual(metric(null, 0))
  })
  it('shows an explicit gap between missing windows', () => {
    const result: HistoryResult = { from_unix_ms: 1000, to_unix_ms: 60_000, resolution_ms: 10_000, bucket_width_ms: 10_000,
      retention_days: 30, sample_interval_ms: 10_000, dropped_samples: 0,
      points: [point(1000, metric(10, 1, 80)), point(31_000, metric(20, 1, 90))] }
    expect(historySeries(result, 'cpu_percent', 'average')).toEqual([[1000, 10], [11_000, null], [31_000, 20]])
    expect(historySeries(result, 'load', 'peak')).toEqual([[1000, 80], [11_000, null], [31_000, 90]])
  })
  it('summarizes process, network, and disk metrics by their stable entity id', () => {
    const first = point(0, metric(2, 1, 5))
    first.process_count = metric(8, 1, 8)
    first.networks[0]!.received_bytes_per_second = metric(100, 1, 100)
    first.disks[0]!.read_bytes_per_second = metric(400, 1, 400)
    const second = point(10_000, metric(2, 1, 5))
    second.process_count = metric(12, 3, 14)
    second.networks[0]!.received_bytes_per_second = metric(300, 3, 500)
    second.disks[0]!.read_bytes_per_second = metric(800, 3, 1000)

    expect(historySummary([first, second], 'process_count')).toEqual({ average: 11, peak: 14, samples: 4 })
    expect(historySummary([first, second], 'network_received', 'eth0-id')).toEqual({ average: 250, peak: 500, samples: 4 })
    expect(historySummary([first, second], 'disk_read', 'root-id')).toEqual({ average: 700, peak: 1000, samples: 4 })

    const result: HistoryResult = { from_unix_ms: 0, to_unix_ms: 20_000, resolution_ms: 10_000, bucket_width_ms: 10_000,
      retention_days: 30, sample_interval_ms: 10_000, dropped_samples: 0, points: [first, { ...second, networks: [] }] }
    expect(historySeries(result, 'network_received', 'average', 'eth0-id')).toEqual([[0, 100], [10_000, null]])
  })
  it('keeps object, resolution, and stable identity filters in the bounded query URL', () => {
    const process = new URL(historyQueryUrl({ from: 1, to: 2, object: 'process', resolution: '30s', limit: 5000,
      process: { pid: 42, startTimeUnixSeconds: 1_700_000_000 } }), 'http://localhost')
    expect(process.pathname).toBe('/api/history')
    expect(Object.fromEntries(process.searchParams)).toEqual({ from: '1', to: '2', limit: '2000', object: 'process', resolution: '30s', pid: '42', start_time_unix_seconds: '1700000000' })
    const device = new URL(historyQueryUrl({ from: 1, to: 2, object: 'network', resolution: '1m', deviceId: '0123456789abcdef' }), 'http://localhost')
    expect(device.searchParams.get('device_id')).toBe('0123456789abcdef')
    expect(device.searchParams.get('resolution')).toBe('1m')
  })
  it('presents process identity samples with explicit gaps and unavailable CPU values', () => {
    const processResult: ProcessHistoryResult = { resolution_ms: 30_000, bucket_width_ms: 30_000, from_unix_ms: 0, to_unix_ms: 90_000,
      sample_interval_ms: 30_000, top_n: 50, retention_days: 30, dropped_samples: 0, records: [
        { bucket_unix_ms: 0, sampled_at_unix_ms: 1, process: { pid: 42, parent_pid: null, start_time_unix_seconds: 1_700_000_000,
          name: 'worker', status: 'S', cpu_percent: 12, rss_bytes: 1024, virtual_memory_bytes: 4096, user_id: '1000' } },
        { bucket_unix_ms: 60_000, sampled_at_unix_ms: 60_001, process: { pid: 42, parent_pid: null, start_time_unix_seconds: 1_700_000_000,
          name: 'worker', status: 'S', cpu_percent: null, rss_bytes: 3072, virtual_memory_bytes: 8192, user_id: '1000' } }
      ] }
    expect(processHistorySeries(processResult, 'process_cpu_percent')).toEqual([[0, 12], [30_000, null], [60_000, null]])
    expect(processHistorySeries(processResult, 'process_rss_bytes')).toEqual([[0, 1024], [30_000, null], [60_000, 3072]])
    expect(processHistorySummary(processResult.records, 'process_cpu_percent')).toEqual({ average: 12, peak: 12, samples: 1 })
    expect(processHistorySummary(processResult.records, 'process_rss_bytes')).toEqual({ average: 2048, peak: 3072, samples: 2 })
    expect(processHistorySummary([], 'process_cpu_percent')).toEqual({ average: null, peak: null, samples: 0 })
  })
  it('ignores an older response after a newer request or cancellation', async () => {
    const runner = createLatestRequestRunner()
    const applied: string[] = []
    let resolveOlder!: (value: string) => void
    let olderSignal: AbortSignal | undefined
    const older = runner.run(signal => {
      olderSignal = signal
      return new Promise<string>(resolve => { resolveOlder = resolve })
    }, { success: value => applied.push(value), failure: error => { throw error } })
    await Promise.resolve()
    await runner.run(async () => 'newer', { success: value => applied.push(value), failure: error => { throw error } })
    expect(olderSignal?.aborted).toBe(true)
    resolveOlder('older')
    await older
    expect(applied).toEqual(['newer'])

    let resolveCanceled!: (value: string) => void
    let canceledSignal: AbortSignal | undefined
    const canceled = runner.run(signal => {
      canceledSignal = signal
      return new Promise<string>(resolve => { resolveCanceled = resolve })
    }, { success: value => applied.push(value), failure: error => { throw error } })
    await Promise.resolve()
    runner.cancel()
    expect(canceledSignal?.aborted).toBe(true)
    resolveCanceled('canceled')
    await canceled
    expect(applied).toEqual(['newer'])
  })
  it('does not surface an abort as a user-facing failure', async () => {
    const runner = createLatestRequestRunner()
    const failures: unknown[] = []
    let rejectRequest!: (error: unknown) => void
    const request = runner.run(() => new Promise<string>((_, reject) => { rejectRequest = reject }),
      { success: () => {}, failure: error => failures.push(error) })
    await Promise.resolve()
    rejectRequest(new DOMException('The operation timed out.', 'AbortError'))
    await request
    expect(failures).toEqual([])
  })
  it('keeps empty data null and caps the rendered and requested point count at 2000', () => {
    expect(historySummary([], 'cpu_percent')).toEqual({ average: null, peak: null, samples: 0 })
    expect(historySeries({ from_unix_ms: 0, to_unix_ms: 10_000, resolution_ms: 10_000, bucket_width_ms: 10_000,
      retention_days: 30, sample_interval_ms: 10_000, dropped_samples: 0, points: [] }, 'cpu_percent', 'average')).toEqual([])
    const points = Array.from({ length: 2000 }, (_, index) => point(index * 10_000, metric(index % 100, 1)))
    const result: HistoryResult = { from_unix_ms: 0, to_unix_ms: 20_000_000, resolution_ms: 10_000, bucket_width_ms: 10_000,
      retention_days: 30, sample_interval_ms: 10_000, dropped_samples: 0, points }
    expect(historySeries(result, 'cpu_percent', 'average')).toHaveLength(2000)
    expect(historySummary(points, 'cpu_percent').samples).toBe(2000)
    const query = new URL(historyQueryUrl({ from: 0, to: 1, object: 'system', resolution: 'auto', limit: 2001 }), 'http://localhost')
    expect(query.searchParams.get('limit')).toBe('2000')
  })
})
