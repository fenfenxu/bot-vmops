<script setup lang="ts">
import { computed, ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import { ArrowRight } from '@lucide/vue'
import type { Sample, ProcessList, SystemMetrics } from './types'
import { bytes, clock, liveWindowMs, percent, percentage } from './metrics'
import { diskKey, liveSeries, liveUnit } from './live'
import type { LiveMetric } from './live'
import LiveChart from './LiveChart.vue'

const props = defineProps<{ samples: Sample[]; system: SystemMetrics | undefined; top: ProcessList | undefined; end: number }>()
defineEmits<{ history: [] }>()
const { t } = useI18n()
const network = ref(''), disk = ref('')
const selectedNetwork = computed(() => props.system?.networks.find(item => item.name === network.value))
const selectedDisk = computed(() => props.system?.disks.find(item => diskKey(item) === disk.value))
const recentSamples = computed(() => props.samples.filter(sample => sample.time >= props.end - liveWindowMs && sample.time <= props.end))
function networkUnavailableMessage(selected: string): string {
  if (!selectedNetwork.value) return t('liveExtra.noNetwork')
  const readings = recentSamples.value.flatMap(sample => sample.networks.filter(item => item.name === selected))
  if (readings.length < 2) return t('liveExtra.waitNetwork')
  return readings.every(item => item.received_bytes_per_second == null && item.transmitted_bytes_per_second == null)
    ? t('liveExtra.noRateCounters') : t('liveExtra.noRateData')
}
watch(() => props.system, system => {
  if (!system) return
  if (!system.networks.some(item => item.name === network.value)) {
    const active = [...system.networks].filter(item => !/^lo\d*$/.test(item.name))
      .sort((a, b) => ((b.received_bytes_per_second ?? -1) + (b.transmitted_bytes_per_second ?? -1)) - ((a.received_bytes_per_second ?? -1) + (a.transmitted_bytes_per_second ?? -1)))[0]
    network.value = active?.name ?? system.networks[0]?.name ?? ''
  }
  if (!system.disks.some(item => diskKey(item) === disk.value)) {
    const first = system.disks.find(item => item.read_bytes_per_second != null || item.written_bytes_per_second != null) ?? system.disks[0]
    disk.value = first ? diskKey(first) : ''
  }
}, { immediate: true })

function emptyMessage(metric: LiveMetric, selected: string): string {
  if (metric === 'cpu' || metric === 'memory') return t('liveExtra.waitSystem')
  if (metric === 'swap') {
    return props.system?.swap_total_bytes === 0 ? t('liveExtra.noSwap') : props.system?.swap_total_bytes == null ? t('liveExtra.waitSwapData') : t('liveExtra.waitSwapSample')
  }
  if (metric === 'processes') return t('liveExtra.waitProcesses')
  if (metric === 'network') return networkUnavailableMessage(selected)
  if (!props.system) return t('liveExtra.waitSystem')
  if (props.system.platform !== 'linux') return t('liveExtra.diskLinuxOnly')
  if (!selectedDisk.value) return t('liveExtra.noDisk')
  const diskSamples = new Set(recentSamples.value.filter(sample => sample.disks.some(item => diskKey(item) === selected))
    .map(sample => sample.disksTime)).size
  return diskSamples < 2 ? t('liveExtra.waitDiskSample') : t('liveExtra.noDiskIo')
}

function chartLabel(panel: { key: LiveMetric; label: string }): string {
  const device = panel.key === 'network' ? network.value : panel.key === 'disk' ? selectedDisk.value?.mount_point : undefined
  return device ? `${panel.label} ${device}` : panel.label
}

const panels = computed(() => [
  { key: 'cpu' as const, label: t('liveExtra.cpuUsage'), selected: '',
    readings: [{ name: t('liveExtra.current'), value: percent(props.system?.cpu_percent), color: '#0f9485' }],
    note: props.system ? t('liveExtra.cores', { n: props.system.cpu_count }) : t('liveExtra.waitSystem') },
  { key: 'memory' as const, label: t('liveExtra.memUsage'), selected: '',
    readings: [{ name: t('liveExtra.used'), value: bytes(props.system?.memory_used_bytes), color: '#8874cf' }],
    note: t('liveExtra.totalOf', { pct: percent(percentage(props.system?.memory_used_bytes, props.system?.memory_total_bytes)), total: bytes(props.system?.memory_total_bytes) }) },
  { key: 'swap' as const, label: t('liveExtra.swapUsage'), selected: '',
    readings: [{ name: t('liveExtra.used'), value: bytes(props.system?.swap_used_bytes), color: '#c79441' }],
    note: props.system?.swap_total_bytes === 0 ? t('liveExtra.noSwapConfigured') : t('liveExtra.totalOf', { pct: percent(percentage(props.system?.swap_used_bytes, props.system?.swap_total_bytes)), total: bytes(props.system?.swap_total_bytes) }) },
  { key: 'processes' as const, label: t('liveExtra.processCount'), selected: '',
    readings: [{ name: t('liveExtra.visibleProcesses'), value: props.top ? t('liveExtra.countUnit', { n: props.top.total_visible }) : '—', color: '#5885b6' }],
    note: props.top ? t('liveExtra.processSampled', { time: clock(props.top.sampled_at_unix_ms) }) : t('liveExtra.waitProcesses') },
  { key: 'network' as const, label: t('liveExtra.networkIo'), selected: network.value,
    readings: [{ name: t('liveExtra.receive'), value: `${bytes(selectedNetwork.value?.received_bytes_per_second)}/s`, color: '#0f9485' },
      { name: t('liveExtra.transmit'), value: `${bytes(selectedNetwork.value?.transmitted_bytes_per_second)}/s`, color: '#8874cf' }],
    note: selectedNetwork.value && (selectedNetwork.value.received_bytes_per_second != null || selectedNetwork.value.transmitted_bytes_per_second != null)
      ? t('liveExtra.selectedNic') : networkUnavailableMessage(network.value) },
  { key: 'disk' as const, label: t('liveExtra.diskIo'), selected: disk.value,
    readings: [{ name: t('liveExtra.read'), value: `${bytes(selectedDisk.value?.read_bytes_per_second)}/s`, color: '#5885b6' },
      { name: t('liveExtra.write'), value: `${bytes(selectedDisk.value?.written_bytes_per_second)}/s`, color: '#c79441' }],
    note: props.system?.platform === 'linux' ? t('liveExtra.selectedDisk') : t('liveExtra.diskUnsupported') },
])
</script>
<template>
  <section class="live-trends" :aria-label="t('liveExtra.lastMinute')">
    <div class="live-toolbar"><div><h2>{{ t('liveExtra.lastMinute') }}</h2><p>{{ t('live.toolbarHint') }}</p></div><button class="text-button" @click="$emit('history')">{{ t('liveExtra.openHistory') }}<ArrowRight :size="14" /></button></div>
    <div class="live-card-grid">
      <section v-for="panel in panels" :key="panel.key" class="panel live-panel">
        <div class="panel-heading"><h2>{{ panel.label }}</h2>
          <select v-if="panel.key === 'network'" v-model="network" :aria-label="t('liveExtra.networkSelect')"><option v-if="!system?.networks.length" value="">{{ t('liveExtra.noNetwork') }}</option><option v-for="item in system?.networks" :key="item.name" :value="item.name">{{ item.name }}</option></select>
          <select v-else-if="panel.key === 'disk'" v-model="disk" :aria-label="t('liveExtra.diskSelect')"><option v-if="!system?.disks.length" value="">{{ t('liveExtra.noDisk') }}</option><option v-for="item in system?.disks" :key="diskKey(item)" :value="diskKey(item)">{{ item.mount_point }} · {{ item.name }}</option></select>
          <span v-else class="panel-meta">{{ t('live.window60') }}</span>
        </div>
        <div class="live-readings"><div v-for="reading in panel.readings" :key="reading.name" class="live-reading"><span><i class="legend-dot" :style="{ background: reading.color }"></i>{{ reading.name }}</span><strong>{{ reading.value }}</strong></div></div>
        <p class="live-card-note">{{ panel.note }}</p>
        <LiveChart :series="liveSeries(samples, panel.key, panel.selected, end)" :end="end" :unit="liveUnit(panel.key)" :label="chartLabel(panel)" :empty-message="emptyMessage(panel.key, panel.selected)" />
      </section>
    </div>
    <p class="live-note">{{ t('live.footerNote') }}</p>
  </section>
</template>
