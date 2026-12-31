import { describe, expect, it } from 'vitest'
import { setLocale } from './i18n'
import { appendSample, autoRefreshAfterFailure, autoRefreshAfterSuccess, autoRefreshOnSample, bytes, createAutoRefreshPlan, defaultRefreshInterval, exactClock, liveBufferEnd, liveSamplesStorageKey, liveWindowMs, normalizeAutoRefreshPlan, parseLiveSamples, percentage, percent, readLiveSamples, refreshInterval, uptime, writeLiveSamples } from './metrics'
import type { LiveSampleStorage } from './metrics'
import type { Sample } from './types'
describe('metric semantics', () => {
  it('distinguishes unavailable memory from genuinely unused memory', () => {
    expect(percentage(null, 1024)).toBeNull(); expect(percentage(100, 0)).toBeNull()
    expect(percentage(0, 1024)).toBe(0); expect(percentage(2048, 1024)).toBe(100)
    expect(bytes(null)).toBe('—'); expect(bytes(0)).toBe('0 B'); expect(percent(null)).toBe('—')
  })
  it('uses binary byte units and keeps multi-core process CPU intact', () => {
    expect(bytes(1024 ** 3)).toBe('1.0 GiB'); expect(percent(250)).toBe('250%')
    setLocale('zh-CN')
    expect(uptime(90061)).toBe('1 天 1 小时')
    setLocale('en')
    expect(uptime(90061)).toBe('1d 1h')
  })
  it('rounds displayed percentages to at most two decimal places', () => {
    expect(percent(17.345)).toBe('17.35%')
    expect(percent(1.005)).toBe('1.01%')
    expect(percent(17.3)).toBe('17.3%')
    expect(percent(0)).toBe('0%')
    expect(percent(Number.NaN)).toBe('—')
  })
  it('retains only the last minute at the actual sampling cadence', () => {
    let samples: Sample[] = []
    const sample = (time: number): Sample => ({ time, cpu: 1, memory: null, swap: null, processCount: null, processTime: time, networks: [], disks: [], disksTime: time })
    for (let time = 0; time <= 120_000; time += 200) samples = appendSample(samples, sample(time))
    expect(samples).toHaveLength(301); expect(samples[0]?.time).toBe(60_000)
    expect(appendSample(samples, sample(120_000))).toBe(samples)
    expect(appendSample(samples, sample(119_000))).toBe(samples)
    expect(appendSample(samples, sample(200_000))).toEqual([sample(200_000)])
  })
  it('caps memory even if unexpected samples arrive faster than the collector allows', () => {
    let samples: Sample[] = []
    for (let time = 0; time < 1000; time++) samples = appendSample(samples, { time, cpu: null, memory: null, swap: null, processCount: null, processTime: time, networks: [], disks: [], disksTime: time })
    expect(samples).toHaveLength(512)
  })
  it('keeps only supported refresh intervals', () => {
    expect(refreshInterval(2000)).toBe(2000)
    expect(refreshInterval(5000)).toBe(5000)
    expect(refreshInterval(10000)).toBe(10000)
    expect(refreshInterval(1234)).toBe(defaultRefreshInterval)
    expect(refreshInterval('5000')).toBe(defaultRefreshInterval)
  })
  it('normalizes persisted auto refresh plans', () => {
    expect(normalizeAutoRefreshPlan({ lastRefresh: 1, pendingAt: 2, inFlight: true })).toEqual({ lastRefresh: 1, pendingAt: 2, inFlight: true })
    expect(normalizeAutoRefreshPlan({ lastRefresh: Number.NaN, pendingAt: Number.NaN, inFlight: 1 as unknown as boolean })).toEqual({ lastRefresh: null, pendingAt: null, inFlight: false })
  })
  it('throttles auto refresh by interval', () => {
    const plan = createAutoRefreshPlan()
    expect(autoRefreshOnSample(plan, 1000, 5000)).toBe('now')
    expect(plan.lastRefresh).toBe(1000)
    expect(autoRefreshOnSample(plan, 2000, 5000)).toBe(4000)
    expect(plan.pendingAt).toBe(2000)
    expect(autoRefreshOnSample(plan, 3000, 5000)).toBe(3000)
    expect(plan.pendingAt).toBe(3000)
    expect(autoRefreshAfterSuccess(plan)).toBe(3000)
    expect(plan.lastRefresh).toBe(3000)
    expect(plan.inFlight).toBe(false)
    expect(autoRefreshOnSample(plan, 8000, 5000)).toBe('now')
    expect(plan.lastRefresh).toBe(8000)
  })
  it('formats a pinned sample time with milliseconds', () => {
    expect(exactClock(new Date(2026, 0, 2, 3, 4, 5, 6).getTime())).toBe('03:04:05.006')
    expect(exactClock(Number.NaN)).toBe('—')
  })
  it('restores only the last minute of live samples across a refresh', () => {
    expect(liveWindowMs).toBe(60_000)
    const storage = memoryStorage()
    const sample = (time: number): Sample => ({ time, cpu: 12.5, memory: 0, swap: null, processCount: 4, processTime: time,
      networks: [{ name: 'eth0', received_bytes_per_second: 1024, transmitted_bytes_per_second: 0 }],
      disks: [{ name: '/dev/sda', mount_point: '/', total_bytes: 1000, available_bytes: 500, read_bytes_per_second: null, written_bytes_per_second: 0 }],
      disksTime: time })
    const kept = [sample(60_000), sample(120_000)]
    writeLiveSamples(storage, [sample(0), ...kept])
    expect(readLiveSamples(storage, 120_000)).toEqual(kept)
    expect(storage.getItem(liveSamplesStorageKey)).toBe(JSON.stringify(kept))
    const restored = readLiveSamples(storage, 120_000)
    expect(liveBufferEnd(restored, 119_000)).toBe(120_000)
    expect(appendSample(restored, sample(130_000)).map(item => item.time)).toEqual([120_000, 130_000])
    expect(readLiveSamples(storage, 120_000 + liveWindowMs + 1)).toEqual([])
    writeLiveSamples(storage, [])
    expect(storage.getItem(liveSamplesStorageKey)).toBeNull()
  })
  it('drops corrupt, stale, future, and duplicate stored samples', () => {
    const now = 200_000
    const valid = { time: now - 1_000, cpu: 1, memory: null, swap: 0, processCount: null, processTime: now - 1_000, networks: [], disks: [], disksTime: now - 1_000 }
    const raw = JSON.stringify([
      { ...valid, time: now - liveWindowMs - 1, processTime: now, disksTime: now },
      { ...valid, time: now + 3_000 },
      null,
      { time: 'bad' },
      { ...valid, networks: [{ name: 1 }] },
      valid,
      { ...valid, time: now - 2_000 },
      valid,
    ])
    expect(parseLiveSamples(raw, now).map(sample => sample.time)).toEqual([now - 2_000, now - 1_000])
    expect(parseLiveSamples('not-json', now)).toEqual([])
    expect(parseLiveSamples(null, now)).toEqual([])
    expect(parseLiveSamples('{}', now)).toEqual([])
    expect(parseLiveSamples('x'.repeat(2_000_001), now)).toEqual([])
    const throwing: LiveSampleStorage = { getItem: () => { throw new Error('denied') }, setItem: () => { throw new Error('quota') }, removeItem: () => { throw new Error('denied') } }
    expect(readLiveSamples(throwing, now)).toEqual([])
    expect(() => writeLiveSamples(throwing, [valid])).not.toThrow()
    expect(() => writeLiveSamples(undefined, [valid])).not.toThrow()
    expect(liveBufferEnd([], now)).toBe(now)
  })
  it('stops auto refresh after a failure', () => {
    const plan = createAutoRefreshPlan()
    expect(autoRefreshOnSample(plan, 1000, 5000)).toBe('now')
    expect(autoRefreshOnSample(plan, 2000, 5000)).toBe(4000)
    expect(autoRefreshAfterFailure(plan)).toEqual({ retryAt: 2000, stop: true })
    expect(plan.inFlight).toBe(false)
    expect(plan.pendingAt).toBeNull()
    expect(autoRefreshAfterFailure(plan)).toEqual({ retryAt: null, stop: false })
  })
})

function memoryStorage(): LiveSampleStorage {
  const values = new Map<string, string>()
  return {
    getItem: key => values.get(key) ?? null,
    setItem: (key, value) => { values.set(key, value) },
    removeItem: key => { values.delete(key) },
  }
}
