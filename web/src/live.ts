import { t } from './i18n'
import { bytes, liveWindowMs, percent } from './metrics'
import type { Sample, SystemMetrics } from './types'

export type LivePoint = [number, number | null]
export interface LiveSeries { name: string; color: string; points: LivePoint[] }
export type LiveMetric = 'cpu' | 'memory' | 'swap' | 'processes' | 'network' | 'disk'
export type LiveUnit = 'percent' | 'bytes_per_second' | 'count'
export const diskKey = (disk: Pick<SystemMetrics['disks'][number], 'name' | 'mount_point'>) => JSON.stringify([disk.name, disk.mount_point])

export function liveUnit(metric: LiveMetric): LiveUnit {
  switch (metric) {
    case 'cpu':
    case 'memory':
    case 'swap': return 'percent'
    case 'network':
    case 'disk': return 'bytes_per_second'
    case 'processes': return 'count'
    default: {
      const exhaustive: never = metric
      return exhaustive
    }
  }
}

export function liveSeries(samples: Sample[], metric: LiveMetric, selected: string, end: number): LiveSeries[] {
  const recent = samples.filter(sample => sample.time >= end - liveWindowMs && sample.time <= end)
  if (metric === 'cpu' || metric === 'memory' || metric === 'swap') {
    const labels = { cpu: t('liveExtra.cpuUsage'), memory: t('liveExtra.memUsage'), swap: t('liveExtra.swapUsage') }
    const colors = { cpu: '#0f9485', memory: '#8874cf', swap: '#c79441' }
    return [{ name: labels[metric], color: colors[metric], points: recent.map(sample => [sample.time, sample[metric]]) }]
  }
  if (metric === 'processes') {
    const points: LivePoint[] = []
    let latestProcessTime = end - liveWindowMs - 1
    for (const sample of recent) {
      if (sample.processTime < end - liveWindowMs || sample.processTime <= latestProcessTime || sample.processTime > end) continue
      points.push([sample.processTime, sample.processCount])
      latestProcessTime = sample.processTime
    }
    return [{ name: t('liveExtra.processCount'), color: '#5885b6', points }]
  }
  if (metric === 'network') {
    const points = (direction: 'received_bytes_per_second' | 'transmitted_bytes_per_second'): LivePoint[] => recent.map(sample =>
      [sample.time, sample.networks.find(network => network.name === selected)?.[direction] ?? null])
    return [{ name: t('liveExtra.receive'), color: '#0f9485', points: points('received_bytes_per_second') },
      { name: t('liveExtra.transmit'), color: '#8874cf', points: points('transmitted_bytes_per_second') }]
  }
  const disks: Sample[] = []
  let latestDiskTime = end - liveWindowMs - 1
  for (const sample of recent) {
    if (sample.disksTime <= latestDiskTime || sample.disksTime > end) continue
    disks.push(sample)
    latestDiskTime = sample.disksTime
  }
  const points = (direction: 'read_bytes_per_second' | 'written_bytes_per_second'): LivePoint[] => disks.map(sample =>
    [sample.disksTime, sample.disks.find(disk => diskKey(disk) === selected)?.[direction] ?? null])
  return [{ name: t('liveExtra.read'), color: '#5885b6', points: points('read_bytes_per_second') },
    { name: t('liveExtra.write'), color: '#c79441', points: points('written_bytes_per_second') }]
}

export const liveInspectSnapPx = 36
export interface LiveSampleAnchor { time: number; x: number }
export function nearestLiveSampleTime(anchors: readonly LiveSampleAnchor[], clickX: number, snapPx: number): number | null {
  if (!Number.isFinite(clickX) || !(snapPx >= 0)) return null
  let bestTime: number | null = null
  let bestDistance = Infinity
  const seen = new Set<number>()
  for (const anchor of anchors) {
    if (!Number.isFinite(anchor.time) || !Number.isFinite(anchor.x) || seen.has(anchor.time)) continue
    seen.add(anchor.time)
    const distance = Math.abs(anchor.x - clickX)
    if (distance < bestDistance) { bestDistance = distance; bestTime = anchor.time }
  }
  return bestTime != null && bestDistance <= snapPx ? bestTime : null
}
export function nextPinnedTime(current: number | null, clicked: number | null): number | null {
  if (clicked == null || clicked === current) return null
  return clicked
}
export function formatLiveValue(unit: LiveUnit, value: number | null): string {
  if (value == null || !Number.isFinite(value)) return t('live.noReading')
  if (unit === 'bytes_per_second') return `${bytes(value)}/s`
  if (unit === 'count') return String(value)
  return percent(value)
}
export interface PinnedReading { name: string; color: string; value: string }
export function pinnedReadings(series: readonly LiveSeries[], time: number, unit: LiveUnit): PinnedReading[] {
  const readings: PinnedReading[] = []
  for (const item of series) {
    const point = item.points.find(candidate => candidate[0] === time)
    if (!point) continue
    readings.push({ name: item.name, color: item.color, value: formatLiveValue(unit, point[1]) })
  }
  return readings
}
