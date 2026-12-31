<script setup lang="ts">
import { ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import { api, ApiError } from './api'
import { clock, percent } from './metrics'
import type { ProcessDetail, ProcessMetrics } from './types'

const props = defineProps<{ process: ProcessMetrics; sampledAt: number }>()
const emit = defineEmits<{ expired: [] }>()
const { t } = useI18n()
type State = { kind: 'loading' } | { kind: 'ready'; detail: ProcessDetail } | { kind: 'error'; message: string }
const state = ref<State>({ kind: 'loading' })
const retry = ref(0)

watch(() => [props.process.pid, props.process.start_time_unix_seconds, props.sampledAt, retry.value], async (_, __, cleanup) => {
  const controller = new AbortController()
  cleanup(() => controller.abort())
  state.value = { kind: 'loading' }
  try {
    const detail = await api<ProcessDetail>(`/api/processes/${props.process.pid}`, {
      signal: AbortSignal.any([controller.signal, AbortSignal.timeout(5000)]),
    })
    if (controller.signal.aborted) return
    if (detail.process.pid !== props.process.pid || detail.process.start_time_unix_seconds !== props.process.start_time_unix_seconds) {
      state.value = { kind: 'error', message: t('threadsExtra.exited') }
      return
    }
    state.value = { kind: 'ready', detail }
  } catch (caught) {
    if (controller.signal.aborted) return
    if (caught instanceof ApiError && caught.status === 401) emit('expired')
    state.value = { kind: 'error', message: caught instanceof ApiError && caught.status === 404
      ? t('threadsExtra.missing')
      : caught instanceof Error ? caught.message : t('threads.error') }
  }
}, { immediate: true })
</script>

<template>
  <div :id="`process-threads-${process.pid}`" class="thread-panel" role="region" :aria-label="t('threadsExtra.region', { pid: process.pid })">
    <div class="thread-heading"><strong>{{ t('threadsExtra.heading') }}</strong><span v-if="state.kind === 'ready'">{{ state.detail.threads.status === 'available' ? t('threadsExtra.countSampled', { n: state.detail.threads.threads.length, time: clock(state.detail.sampled_at_unix_ms) }) : t('threadsExtra.sampledAt', { time: clock(state.detail.sampled_at_unix_ms) }) }}</span></div>
    <p v-if="state.kind === 'loading'" role="status">{{ t('threadsExtra.loading') }}</p>
    <p v-else-if="state.kind === 'error'" role="alert">{{ state.message }} <button class="text-button" @click="retry++">{{ t('threadsExtra.retry') }}</button></p>
    <template v-else>
      <div v-if="state.detail.process.exe_path || state.detail.process.cwd" class="process-detail">
        <div v-if="state.detail.process.exe_path" class="process-detail-row">
          <span class="process-detail-label">{{ t('threadsExtra.exe') }}</span>
          <code class="process-detail-value">{{ state.detail.process.exe_path }}</code>
        </div>
        <div v-if="state.detail.process.cwd" class="process-detail-row">
          <span class="process-detail-label">{{ t('threadsExtra.cwd') }}</span>
          <code class="process-detail-value">{{ state.detail.process.cwd }}</code>
        </div>
      </div>
      <template v-if="state.detail.threads.status === 'available'">
        <p>{{ t('threadsExtra.collected', { n: state.detail.threads.threads.length }) }}</p>
        <p v-if="state.detail.threads.cache_truncated" class="thread-warning">{{ t('threadsExtra.truncated') }}</p>
        <table :aria-label="t('threadsExtra.table')"><thead><tr><th>{{ t('threadsExtra.thread') }}</th><th>TID</th><th>{{ t('threads.status') }}</th><th class="numeric">CPU</th></tr></thead>
          <tbody><tr v-for="thread in state.detail.threads.threads" :key="thread.tid + ':' + thread.start_time_ticks" :data-thread-tid="thread.tid">
            <td>{{ thread.name }} <span v-if="thread.tid === process.pid" class="process-status">{{ t('threadsExtra.main') }}</span></td><td class="mono">{{ thread.tid }}</td><td>{{ thread.status }}</td><td class="numeric mono">{{ percent(thread.cpu_percent) }}</td>
          </tr></tbody>
        </table>
      </template>
      <p v-else-if="state.detail.threads.status === 'unsupported'">{{ t('threadsExtra.unsupported') }}</p>
      <p v-else>{{ t('threadsExtra.unavailable') }}</p>
    </template>
  </div>
</template>
