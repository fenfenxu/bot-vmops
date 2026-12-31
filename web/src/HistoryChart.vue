<script setup lang="ts">
import { onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import * as echarts from 'echarts/core'
import { LineChart } from 'echarts/charts'
import { GridComponent, TooltipComponent } from 'echarts/components'
import { CanvasRenderer } from 'echarts/renderers'
import type { HistoryMetric } from './types'
import { bytes, percent } from './metrics'
import { cssVar } from './theme'
echarts.use([LineChart, GridComponent, TooltipComponent, CanvasRenderer])
type SeriesPoint = [number, number | null]
const props = defineProps<{ averageSeries: SeriesPoint[]; peakSeries: SeriesPoint[]; from: number; to: number; metric: HistoryMetric; color: string; label: string }>()
const { t } = useI18n()
const element = ref<HTMLDivElement>()
const hasData = ref(false)
let chart: ReturnType<typeof echarts.init> | undefined
let observer: ResizeObserver | undefined
function update() {
  const axis = cssVar('--chart-axis', '#94a3ae')
  const split = cssVar('--chart-split', '#eff2f4')
  const isPercent = ['cpu_percent', 'memory_percent', 'swap_percent', 'process_cpu_percent'].includes(props.metric)
  const isRate = ['network_received', 'network_transmitted', 'disk_read', 'disk_written'].includes(props.metric)
  const isBytes = props.metric === 'process_rss_bytes'
  const averages = props.averageSeries
  hasData.value = averages.some(([, value]) => value != null)
  const showPoints = averages.filter(([, value]) => value != null).length <= 2
  chart?.setOption({ animation: false, grid: { top: 16, right: 18, bottom: 30, left: 42 },
    tooltip: { trigger: 'axis', valueFormatter: (value: unknown) => {
      if (value == null) return t('charts.noData')
      const number = Number(Array.isArray(value) ? value[1] : value)
      return !Number.isFinite(number) ? t('charts.noData') : isPercent ? percent(number)
        : isRate ? `${bytes(number)}/s` : isBytes ? bytes(number) : props.metric === 'process_count'
          ? t('charts.countUnit', { n: number.toFixed(Number.isInteger(number) ? 0 : 1) }) : number.toFixed(1)
    } },
    xAxis: { type: 'time', min: props.from, max: props.to, axisLine: { show: false }, axisTick: { show: false }, axisLabel: { color: axis, fontSize: 10, hideOverlap: true } },
    yAxis: { type: 'value', min: 0, max: isPercent ? 100 : undefined, minInterval: props.metric === 'process_count' ? 1 : undefined,
      axisLabel: { color: axis, fontSize: 10, formatter: isPercent ? (value: number) => percent(value)
        : isRate ? (value: number) => `${bytes(value)}/s` : isBytes ? (value: number) => bytes(value) : `{value}` }, splitLine: { lineStyle: { color: split, type: 'dashed' } } },
    series: [
      { name: t('charts.avg'), type: 'line', data: averages, showSymbol: showPoints, symbolSize: 5, connectNulls: false, lineStyle: { color: props.color, width: 2 }, itemStyle: { color: props.color }, areaStyle: { color: `${props.color}12` } },
      { name: t('charts.peak'), type: 'line', data: props.peakSeries, showSymbol: false, connectNulls: false, lineStyle: { color: props.color, width: 1, type: 'dashed', opacity: .55 }, itemStyle: { color: props.color } }
    ]
  }, true)
}
onMounted(() => { chart = echarts.init(element.value!); observer = new ResizeObserver(() => chart?.resize()); observer.observe(element.value!); window.addEventListener('vmops-theme', update); update() })
watch(() => [props.averageSeries, props.peakSeries, props.from, props.to, props.metric], update)
onBeforeUnmount(() => { window.removeEventListener('vmops-theme', update); observer?.disconnect(); chart?.dispose() })
</script>
<template><div class="live-chart-wrap"><div ref="element" class="live-chart history-chart" role="img" :aria-label="t('charts.historyAria', { label })"></div><span v-if="!hasData" class="live-chart-empty">{{ t('charts.noDataRange') }}</span></div></template>
