<script setup lang="ts">
import { computed, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import * as echarts from 'echarts/core'
import { LineChart } from 'echarts/charts'
import { GridComponent, MarkLineComponent, TooltipComponent } from 'echarts/components'
import { CanvasRenderer } from 'echarts/renderers'
import { formatLiveValue, liveInspectSnapPx, nearestLiveSampleTime, nextPinnedTime, pinnedReadings } from './live'
import type { LiveSeries, LiveUnit, PinnedReading } from './live'
import { clock, exactClock, liveWindowMs } from './metrics'
import { cssVar } from './theme'
echarts.use([LineChart, GridComponent, MarkLineComponent, TooltipComponent, CanvasRenderer])
const props = defineProps<{ series: LiveSeries[]; end: number; unit: LiveUnit; label: string; emptyMessage: string }>()
const { t } = useI18n()
const element = ref<HTMLDivElement>()
const hasData = computed(() => props.series.some(series => series.points.some(point => point[1] != null)))
const sampleCount = computed(() => Math.max(0, ...props.series.map(series => series.points.length)))
const pinnedTime = ref<number | null>(null)
const noReadings: PinnedReading[] = []
const readings = computed(() => pinnedTime.value == null ? noReadings : pinnedReadings(props.series, pinnedTime.value, props.unit))
const pinnedLabel = computed(() => pinnedTime.value == null ? '' : exactClock(pinnedTime.value))
const pinnedStamp = computed(() => pinnedTime.value == null ? undefined : new Date(pinnedTime.value).toISOString())
const ariaLabel = computed(() => pinnedTime.value == null
  ? t('charts.liveSamples', { label: props.label, n: sampleCount.value })
  : t('charts.livePinned', { label: props.label, pinned: pinnedLabel.value }))
let chart: ReturnType<typeof echarts.init> | undefined
let observer: ResizeObserver | undefined
function clearPin() { pinnedTime.value = null }
function update() {
  const axis = cssVar('--chart-axis', '#94a3ae')
  const split = cssVar('--chart-split', '#eff2f4')
  const mark = cssVar('--chart-mark', '#087f70')
  const unitFormatter = (value: number) => formatLiveValue(props.unit, value)
  chart?.setOption({ animation: false, grid: { top: 12, right: 16, bottom: 26, left: props.unit === 'bytes_per_second' ? 68 : 44 },
    tooltip: { trigger: 'axis', valueFormatter: (value: unknown) => {
      const number = Array.isArray(value) ? value[1] : value
      return typeof number !== 'number' ? t('charts.noData') : unitFormatter(number)
    } },
    xAxis: { type: 'time', min: props.end - liveWindowMs, max: props.end, splitNumber: 3,
      axisLine: { show: false }, axisTick: { show: false }, axisLabel: { formatter: clock, color: axis, fontSize: 10, hideOverlap: true } },
    yAxis: { type: 'value', min: 0, ...(props.unit === 'percent' ? { max: 100, interval: 50 } : props.unit === 'count' ? { minInterval: 1 } : { minInterval: 1 }),
      axisLabel: { color: axis, fontSize: 10, formatter: unitFormatter },
      splitLine: { lineStyle: { color: split, type: 'dashed' } } },
    series: props.series.map((series, index) => ({ name: series.name, type: 'line', data: series.points, connectNulls: false,
      showSymbol: true, symbolSize: (value: unknown) => Array.isArray(value) && value[0] === pinnedTime.value ? 8 : 4, smooth: false,
      lineStyle: { color: series.color, width: 2 }, itemStyle: { color: series.color },
      areaStyle: { color: new echarts.graphic.LinearGradient(0, 0, 0, 1, [{ offset: 0, color: `${series.color}18` }, { offset: 1, color: `${series.color}00` }]) },
      ...(index === 0 && pinnedTime.value != null ? { markLine: { silent: true, symbol: 'none', animation: false, label: { show: false },
        lineStyle: { color: mark, width: 1 }, data: [{ xAxis: pinnedTime.value }] } } : {}) })) }, { notMerge: true })
}
function onCanvasClick(event: { offsetX?: number; offsetY?: number }) {
  if (!chart || typeof event.offsetX !== 'number' || typeof event.offsetY !== 'number') return
  const clickX = event.offsetX
  const clickY = event.offsetY
  try {
    const inside = chart.containPixel({ gridIndex: 0 }, [clickX, clickY])
    if (!inside) { pinnedTime.value = nextPinnedTime(pinnedTime.value, null); return }
    const anchors = props.series.flatMap(series => series.points.map(point => {
      const pixel = chart?.convertToPixel({ xAxisIndex: 0 }, point[0])
      return { time: point[0], x: typeof pixel === 'number' ? pixel : Number.NaN }
    }))
    pinnedTime.value = nextPinnedTime(pinnedTime.value, nearestLiveSampleTime(anchors, clickX, liveInspectSnapPx))
  } catch { /* Ignore clicks before the chart has a layout. */ }
}
function onKeydown(event: KeyboardEvent) { if (event.key === 'Escape') clearPin() }
onMounted(() => {
  if (!element.value) return
  chart = echarts.init(element.value)
  chart.getZr().on('click', onCanvasClick)
  observer = new ResizeObserver(() => chart?.resize())
  observer.observe(element.value)
  window.addEventListener('keydown', onKeydown)
  window.addEventListener('vmops-theme', update)
  update()
})
watch(() => [props.series, props.end, pinnedTime.value], update)
watch(readings, value => { if (pinnedTime.value != null && value.length === 0) clearPin() })
onBeforeUnmount(() => {
  window.removeEventListener('keydown', onKeydown)
  window.removeEventListener('vmops-theme', update)
  chart?.getZr().off('click', onCanvasClick)
  observer?.disconnect()
  chart?.dispose()
})
</script>
<template>
  <div class="live-chart-wrap">
    <div ref="element" class="live-chart" role="img" :aria-label="ariaLabel"></div>
    <span v-if="!hasData" class="live-chart-empty">{{ emptyMessage }}</span>
    <p v-if="readings.length" class="live-chart-pin" role="status">
      <time :datetime="pinnedStamp">{{ pinnedLabel }}</time>
      <span v-for="item in readings" :key="item.name"><i class="legend-dot" :style="{ background: item.color }"></i>{{ item.name }} {{ item.value }}</span>
      <button type="button" class="text-button" :aria-label="t('charts.clearPinned')" @click="clearPin">{{ t('charts.clear') }}</button>
    </p>
  </div>
</template>
