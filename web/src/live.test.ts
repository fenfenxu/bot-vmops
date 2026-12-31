import { describe, expect, it, beforeEach } from 'vitest'
import { setLocale } from './i18n'
import { diskKey, formatLiveValue, liveInspectSnapPx, liveSeries, liveUnit, nearestLiveSampleTime, nextPinnedTime, pinnedReadings } from './live'
import type { Sample } from './types'

function sample(time: number): Sample {
  return { time, cpu: 25, memory: 60, swap: null, processCount: null, processTime: time, disksTime: time,
    networks: [{ name: 'eth0', received_bytes_per_second: 1024, transmitted_bytes_per_second: 0 },
      { name: 'lo', received_bytes_per_second: 9999, transmitted_bytes_per_second: null }],
    disks: [{ name: '/dev/sda', mount_point: '/', total_bytes: 1000, available_bytes: 500,
      read_bytes_per_second: 4096, written_bytes_per_second: 0 },
    { name: '/dev/sdb', mount_point: '/data', total_bytes: 1000, available_bytes: 500,
      read_bytes_per_second: null, written_bytes_per_second: null }] }
}

describe('last-minute live trends', () => {
  beforeEach(() => setLocale('zh-CN'))
  it('uses a fixed time window and ages out samples even without new messages', () => {
    const samples = [sample(39_999), sample(40_000), { ...sample(80_000), cpu: null }, sample(100_000), sample(100_001)]
    expect(liveSeries(samples, 'cpu', '', 100_000)[0]?.points).toEqual([[40_000, 25], [80_000, null], [100_000, 25]])
    expect(liveSeries(samples, 'memory', '', 161_000)[0]?.points).toEqual([])
  })
  it('keeps interface histories separate, preserving zero rates and gaps', () => {
    const samples = [sample(40_000), { ...sample(42_000), networks: [] }, sample(44_000)]
    expect(liveSeries(samples, 'network', 'eth0', 100_000).map(series => series.points)).toEqual([
      [[40_000, 1024], [42_000, null], [44_000, 1024]], [[40_000, 0], [42_000, null], [44_000, 0]],
    ])
    expect(liveSeries(samples, 'network', 'lo', 100_000)[0]?.points[0]).toEqual([40_000, 9999])
  })
  it('plots Swap as percentage with unavailable values and real zero distinct', () => {
    const samples = [{ ...sample(40_000), swap: 0 }, { ...sample(42_000), swap: null }, { ...sample(44_000), swap: 35 }]
    expect(liveUnit('swap')).toBe('percent')
    expect(liveSeries(samples, 'swap', '', 100_000)[0]?.points).toEqual([[40_000, 0], [42_000, null], [44_000, 35]])
  })
  it('plots process counts at their own cadence and suppresses repeated cached counts', () => {
    const samples = [
      { ...sample(60_000), processTime: 59_000, processCount: 2 },
      { ...sample(62_000), processTime: 65_000, processCount: 7 },
      { ...sample(64_000), processTime: 65_000, processCount: 7 },
      { ...sample(70_000), processTime: 75_000, processCount: 9 },
      { ...sample(80_000), processTime: 80_000, processCount: null },
    ]
    expect(liveUnit('processes')).toBe('count')
    expect(liveSeries(samples, 'processes', '', 120_000)[0]?.points).toEqual([[65_000, 7], [75_000, 9], [80_000, null]])
  })
  it('uses distinct disk sampling times instead of repeating cached I/O at every system sample', () => {
    const samples = [sample(40_000), { ...sample(42_000), disksTime: 40_000 }, sample(50_000)]
    expect(liveSeries(samples, 'disk', diskKey({ name: '/dev/sda', mount_point: '/' }), 100_000).map(series => series.points)).toEqual([
      [[40_000, 4096], [50_000, 4096]], [[40_000, 0], [50_000, 0]],
    ])
    expect(liveSeries(samples, 'disk', diskKey({ name: '/dev/sdb', mount_point: '/data' }), 100_000)[0]?.points).toEqual([[40_000, null], [50_000, null]])
    expect(liveSeries([{ ...sample(100_000), disksTime: 30_000 }], 'disk', '', 100_000)[0]?.points).toEqual([])
  })
  it('keeps a disconnect gap when reconnecting with an older cached disk sample', () => {
    const samples = [sample(100_000), { ...sample(105_000), cpu: null, memory: null, disks: [], networks: [] },
      { ...sample(106_000), disksTime: 100_000 }, sample(110_000)]
    expect(liveSeries(samples, 'disk', diskKey({ name: '/dev/sda', mount_point: '/' }), 110_000)[0]?.points).toEqual([
      [100_000, 4096], [105_000, null], [110_000, 4096],
    ])
  })
  it('pins the nearest sample and keeps that time when newer points arrive', () => {
    expect(nearestLiveSampleTime([{ time: 1_000, x: 10 }, { time: 2_000, x: 40 }, { time: 2_000, x: 40 }], 12, liveInspectSnapPx)).toBe(1_000)
    expect(nearestLiveSampleTime([{ time: 1_000, x: 10 }, { time: 2_000, x: 80 }], 80, liveInspectSnapPx)).toBe(2_000)
    expect(nearestLiveSampleTime([{ time: 1_000, x: 10 }, { time: 2_000, x: 100 }], 55, liveInspectSnapPx)).toBeNull()
    expect(nearestLiveSampleTime([{ time: 1_000, x: 10 }], 10 + liveInspectSnapPx, liveInspectSnapPx)).toBe(1_000)
    expect(nearestLiveSampleTime([{ time: 1_000, x: 10 }, { time: 2_000, x: 50 }], 30, liveInspectSnapPx)).toBe(1_000)
    expect(nearestLiveSampleTime([{ time: 1_000, x: Number.NaN }], 10, liveInspectSnapPx)).toBeNull()
    expect(nextPinnedTime(null, 1_000)).toBe(1_000)
    expect(nextPinnedTime(1_000, 2_000)).toBe(2_000)
    expect(nextPinnedTime(1_000, 1_000)).toBeNull()
    expect(nextPinnedTime(1_000, null)).toBeNull()
    const earlier = liveSeries([sample(40_000), sample(50_000)], 'cpu', '', 100_000)
    const later = liveSeries([sample(40_000), sample(50_000), { ...sample(90_000), cpu: 80 }], 'cpu', '', 100_000)
    expect(pinnedReadings(earlier, 50_000, 'percent')).toEqual([{ name: 'CPU 用量', color: '#0f9485', value: '25%' }])
    expect(pinnedReadings(later, 50_000, 'percent')).toEqual([{ name: 'CPU 用量', color: '#0f9485', value: '25%' }])
    expect(pinnedReadings(later, 90_000, 'percent')[0]?.value).toBe('80%')
    expect(pinnedReadings(later, 70_000, 'percent')).toEqual([])
    const network = liveSeries([sample(40_000), { ...sample(42_000), networks: [] }], 'network', 'eth0', 100_000)
    expect(pinnedReadings(network, 40_000, 'bytes_per_second')).toEqual([
      { name: '接收', color: '#0f9485', value: '1.0 KiB/s' },
      { name: '发送', color: '#8874cf', value: '0 B/s' },
    ])
    expect(pinnedReadings(network, 42_000, 'bytes_per_second').map(item => item.value)).toEqual(['暂无数据', '暂无数据'])
    expect(formatLiveValue('count', 7)).toBe('7')
    expect(formatLiveValue('count', null)).toBe('暂无数据')
    expect(formatLiveValue('percent', Number.NaN)).toBe('暂无数据')
  })
})
