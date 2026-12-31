<script setup lang="ts">
import { computed, onMounted, ref } from 'vue'
import { useI18n } from 'vue-i18n'
import { ChevronDown, ChevronRight, CircleAlert, ExternalLink, RefreshCw } from '@lucide/vue'
import { ApiError } from '../api'
import { getPack, listPacks, mintPreview, registerPack, revokePack, type ReviewPack } from './api'
import { reviewOpenUrl, reviewStatusLabel, reviewTimeLabel } from './review'

const props = defineProps<{ csrf: string }>()
const emit = defineEmits<{ expired: [] }>()
const { t } = useI18n()

const packs = ref<ReviewPack[]>([])
const truncated = ref(false)
const loading = ref(false)
const error = ref('')
const notice = ref('')
const expanded = ref<string | null>(null)
const details = ref<Record<string, ReviewPack>>({})
const detailLoading = ref(false)
const detailError = ref('')
const pending = ref<ReviewPack | null>(null)
const revoking = ref(false)
const title = ref('')
const creator = ref('')
const directory = ref('')
const registering = ref(false)
const previewPack = ref<ReviewPack | null>(null)
const ttlHours = ref(168)
const previewUrl = ref('')
const minting = ref(false)
let sequence = 0

const pendingTitle = computed(() => pending.value?.title || pending.value?.pack_id || '')

function fail(caught: unknown): boolean {
  if (caught instanceof ApiError && caught.status === 401) {
    emit('expired')
    return true
  }
  return false
}

async function load() {
  const current = ++sequence
  loading.value = true
  error.value = ''
  try {
    const result = await listPacks()
    if (current !== sequence) return
    packs.value = result.packs
    truncated.value = result.truncated
  } catch (caught) {
    if (current !== sequence || fail(caught)) return
    error.value = caught instanceof Error ? caught.message : t('reviewUi.unavailable')
  } finally {
    if (current === sequence) loading.value = false
  }
}

function rowDetail(pack: ReviewPack): ReviewPack {
  return details.value[pack.pack_id] ?? pack
}

async function toggle(pack: ReviewPack) {
  if (expanded.value === pack.pack_id) {
    expanded.value = null
    detailError.value = ''
    return
  }
  expanded.value = pack.pack_id
  detailError.value = ''
  detailLoading.value = true
  try {
    const detail = await getPack(pack.pack_id)
    details.value = { ...details.value, [pack.pack_id]: detail }
  } catch (caught) {
    if (fail(caught)) return
    detailError.value = caught instanceof Error ? caught.message : t('reviewUi.detailFailed')
  } finally {
    detailLoading.value = false
  }
}

async function register() {
  registering.value = true
  error.value = ''
  notice.value = ''
  try {
    await registerPack({ title: title.value.trim(), creator: creator.value.trim(), path: directory.value.trim() }, props.csrf)
    title.value = ''
    directory.value = ''
    notice.value = t('reviewUi.registeredHint')
    await load()
  } catch (caught) {
    if (!fail(caught)) error.value = caught instanceof Error ? caught.message : t('reviewUi.registerFailed')
  } finally {
    registering.value = false
  }
}

function askPreview(pack: ReviewPack) {
  previewPack.value = pack
  previewUrl.value = pack.pack_url || ''
  notice.value = ''
}

async function confirmPreview() {
  const pack = previewPack.value
  if (!pack || minting.value) return
  minting.value = true
  error.value = ''
  try {
    const updated = await mintPreview(pack.pack_id, ttlHours.value, props.csrf)
    previewUrl.value = updated.pack_url || ''
    notice.value = updated.pack_url ? t('reviewUi.createdHint') : t('reviewUi.updated')
    await load()
    details.value = { ...details.value, [pack.pack_id]: updated }
  } catch (caught) {
    if (!fail(caught)) error.value = caught instanceof Error ? caught.message : t('reviewUi.mintFailed')
  } finally {
    minting.value = false
  }
}

async function copyPreview() {
  if (!previewUrl.value) return
  await navigator.clipboard.writeText(previewUrl.value)
  notice.value = t('reviewUi.copied')
}

function askRevoke(pack: ReviewPack) {
  if (revoking.value) return
  pending.value = pack
  notice.value = ''
}

function cancelRevoke() {
  if (!revoking.value) pending.value = null
}

async function confirmRevoke() {
  const pack = pending.value
  if (!pack || revoking.value) return
  revoking.value = true
  error.value = ''
  try {
    await revokePack(pack.pack_id, props.csrf)
    pending.value = null
    if (previewPack.value?.pack_id === pack.pack_id) {
      previewPack.value = null
      previewUrl.value = ''
    }
    notice.value = t('reviewUi.revoked')
    await load()
  } catch (caught) {
    if (!fail(caught)) error.value = caught instanceof Error ? caught.message : t('reviewUi.revokeFailed')
  } finally {
    revoking.value = false
  }
}

onMounted(() => { void load() })
</script>

<template>
  <section class="review-panel" :aria-label="t('reviewUi.title')">
    <form class="review-register" @submit.prevent="register">
      <label>{{ t('reviewUi.colTitle') }}<input v-model="title" required maxlength="120" :placeholder="t('reviewUi.titlePlaceholder')"></label>
      <label>{{ t('reviewUi.creator') }}<input v-model="creator" required maxlength="120" :placeholder="t('reviewUi.creatorPlaceholder')"></label>
      <label class="review-path">{{ t('reviewUi.pathLabel') }}<input v-model="directory" required :placeholder="t('reviewUi.pathPlaceholder')" spellcheck="false"></label>
      <button class="btn btn-primary" type="submit" :disabled="registering">{{ registering ? t('reviewUi.registering') : t('reviewUi.register') }}</button>
    </form>
    <div class="review-toolbar">
      <p>{{ t('reviewUi.blurb') }}</p>
      <button class="btn btn-sm" type="button" :disabled="loading" @click="load"><RefreshCw :size="14" />{{ t('reviewUi.refresh') }}</button>
    </div>
    <p v-if="notice" class="review-notice" role="status">{{ notice }}</p>
    <p v-if="truncated" class="review-notice">{{ t('reviewUi.truncated') }}</p>
    <div v-if="previewPack" class="review-confirm" role="dialog" aria-modal="true" aria-labelledby="review-preview-title">
      <h2 id="review-preview-title">{{ t('reviewUi.askPreviewTitle') }}</h2>
      <p>{{ t('reviewUi.askPreviewBody', { title: previewPack.title }) }}</p>
      <label>{{ t('reviewUi.ttlLabel') }}
        <select v-model.number="ttlHours" :aria-label="t('reviewUi.ttl')">
          <option :value="24">{{ t('reviewUi.hours24') }}</option>
          <option :value="72">{{ t('reviewUi.days3') }}</option>
          <option :value="168">{{ t('reviewUi.days7') }}</option>
          <option :value="720">{{ t('reviewUi.days30') }}</option>
        </select>
      </label>
      <input v-if="previewUrl" class="review-url" readonly :value="previewUrl" :aria-label="t('reviewUi.preview')">
      <div>
        <button class="btn btn-primary" type="button" :disabled="minting" @click="confirmPreview">{{ minting ? t('reviewUi.minting') : t('reviewUi.mint') }}</button>
        <button class="btn btn-sm" type="button" :disabled="!previewUrl" @click="copyPreview">{{ t('reviewUi.copy') }}</button>
        <button class="btn btn-sm" type="button" @click="previewPack = null">{{ t('reviewUi.close') }}</button>
      </div>
    </div>
    <div v-if="pending" class="review-confirm" role="dialog" aria-modal="true" aria-labelledby="review-revoke-title">
      <h2 id="review-revoke-title">{{ t('reviewUi.revokeTitle') }}</h2>
      <p>{{ t('reviewUi.revokeBody', { title: pendingTitle }) }}</p>
      <div>
        <button class="btn review-danger" type="button" :disabled="revoking" @click="confirmRevoke">{{ revoking ? t('reviewUi.revoking') : t('reviewUi.revokeConfirm') }}</button>
        <button class="btn btn-sm" type="button" :disabled="revoking" @click="cancelRevoke">{{ t('reviewUi.cancel') }}</button>
      </div>
    </div>
    <div class="review-content" aria-live="polite" :aria-busy="loading">
      <p v-if="loading && !packs.length" class="review-state" role="status">{{ t('reviewUi.loading') }}</p>
      <div v-else-if="error && !packs.length" class="review-error" role="alert"><CircleAlert :size="17" /><span>{{ error }}</span><button class="btn btn-sm" type="button" @click="load"><RefreshCw :size="14" />{{ t('reviewUi.retry') }}</button></div>
      <p v-else-if="!packs.length" class="review-state">{{ t('reviewUi.empty') }}</p>
      <template v-else>
        <p v-if="error" class="review-error review-error-inline" role="alert"><CircleAlert :size="16" /><span>{{ error }}</span></p>
        <div class="review-table-wrap">
          <table class="review-table">
            <thead>
              <tr>
                <th scope="col">{{ t('reviewUi.colTitle') }}</th>
                <th scope="col">ID</th>
                <th scope="col">{{ t('reviewUi.colCreator') }}</th>
                <th scope="col">{{ t('reviewUi.colCreated') }}</th>
                <th scope="col">{{ t('reviewUi.colExpires') }}</th>
                <th scope="col">{{ t('reviewUi.colStatus') }}</th>
                <th scope="col" class="numeric">{{ t('reviewUi.colVisits') }}</th>
                <th scope="col" class="numeric">{{ t('reviewUi.colFiles') }}</th>
                <th scope="col">{{ t('reviewUi.colActions') }}</th>
              </tr>
            </thead>
            <tbody>
              <template v-for="pack in packs" :key="pack.pack_id">
                <tr>
                  <td><strong>{{ pack.title }}</strong></td>
                  <td class="review-id">{{ pack.pack_id }}</td>
                  <td>{{ pack.creator }}</td>
                  <td>{{ reviewTimeLabel(pack.created_at) }}</td>
                  <td>{{ reviewTimeLabel(pack.expires_at) }}</td>
                  <td><span class="review-status" :class="`tone-${reviewStatusLabel(pack.status).tone}`">{{ reviewStatusLabel(pack.status).label }}</span></td>
                  <td class="numeric">{{ pack.visits }}</td>
                  <td class="numeric">{{ pack.file_count }}</td>
                  <td>
                    <div class="review-actions">
                      <button class="btn btn-sm" type="button" :aria-expanded="expanded === pack.pack_id" @click="toggle(pack)"><ChevronDown v-if="expanded === pack.pack_id" :size="14" /><ChevronRight v-else :size="14" />{{ t('reviewUi.detail') }}</button>
                      <button class="btn btn-sm" type="button" @click="askPreview(pack)">{{ t('reviewUi.askPreview') }}</button>
                      <a v-if="reviewOpenUrl(pack.pack_url)" class="btn btn-sm" :href="reviewOpenUrl(pack.pack_url) || undefined" target="_blank" rel="noopener noreferrer">{{ t('reviewUi.open') }}<ExternalLink :size="14" /></a>
                      <button class="btn btn-sm" type="button" :disabled="pack.status === 'pending' || revoking" @click="askRevoke(pack)">{{ t('reviewUi.revoke') }}</button>
                    </div>
                  </td>
                </tr>
                <tr v-if="expanded === pack.pack_id" class="review-detail-row">
                  <td colspan="9">
                    <p v-if="detailLoading" role="status">{{ t('reviewUi.detailLoading') }}</p>
                    <p v-else-if="detailError" class="review-error review-error-inline" role="alert">{{ detailError }}</p>
                    <dl v-else class="review-detail">
                      <div><dt>{{ t('reviewUi.lastVisit') }}</dt><dd>{{ reviewTimeLabel(rowDetail(pack).last_visit_at) }}</dd></div>
                      <div><dt>{{ t('reviewUi.colStatus') }}</dt><dd>{{ reviewStatusLabel(rowDetail(pack).status).label }}</dd></div>
                      <div><dt>{{ t('reviewUi.colCreator') }}</dt><dd>{{ rowDetail(pack).creator }}</dd></div>
                      <div><dt>{{ t('reviewUi.colFiles') }}</dt><dd>{{ rowDetail(pack).file_count }}</dd></div>
                      <div class="review-files"><dt>{{ t('reviewUi.filesLabel') }}</dt><dd>{{ rowDetail(pack).files.length ? rowDetail(pack).files.map(file => file.label).join(', ') : t('reviewUi.noFiles') }}</dd></div>
                    </dl>
                  </td>
                </tr>
              </template>
            </tbody>
          </table>
        </div>
        <ul class="review-cards" :aria-label="t('reviewUi.list')">
          <li v-for="pack in packs" :key="pack.pack_id" class="review-card">
            <div class="review-card-title"><strong>{{ pack.title }}</strong><span class="review-status" :class="`tone-${reviewStatusLabel(pack.status).tone}`">{{ reviewStatusLabel(pack.status).label }}</span></div>
            <dl>
              <div><dt>ID</dt><dd class="review-id">{{ pack.pack_id }}</dd></div>
              <div><dt>{{ t('reviewUi.colCreator') }}</dt><dd>{{ pack.creator }}</dd></div>
              <div><dt>{{ t('reviewUi.colCreated') }}</dt><dd>{{ reviewTimeLabel(pack.created_at) }}</dd></div>
              <div><dt>{{ t('reviewUi.colExpires') }}</dt><dd>{{ reviewTimeLabel(pack.expires_at) }}</dd></div>
              <div><dt>{{ t('reviewUi.colVisits') }}</dt><dd>{{ pack.visits }}</dd></div>
              <div><dt>{{ t('reviewUi.colFiles') }}</dt><dd>{{ pack.file_count }}</dd></div>
            </dl>
            <div class="review-actions">
              <button class="btn btn-sm" type="button" @click="toggle(pack)">{{ t('reviewUi.detail') }}</button>
              <button class="btn btn-sm" type="button" @click="askPreview(pack)">{{ t('reviewUi.askPreview') }}</button>
              <a v-if="reviewOpenUrl(pack.pack_url)" class="btn btn-sm" :href="reviewOpenUrl(pack.pack_url) || undefined" target="_blank" rel="noopener noreferrer">{{ t('reviewUi.open') }}</a>
              <button class="btn btn-sm" type="button" :disabled="pack.status === 'pending' || revoking" @click="askRevoke(pack)">{{ t('reviewUi.revoke') }}</button>
            </div>
            <p v-if="expanded === pack.pack_id">{{ detailError || (rowDetail(pack).files.length ? rowDetail(pack).files.map(file => file.label).join(', ') : t('reviewUi.noFiles')) }}</p>
          </li>
        </ul>
      </template>
    </div>
  </section>
</template>

<style scoped>
.review-panel { min-width: 0; overflow: hidden; border: 1px solid var(--color-line); border-radius: 14px; background: var(--color-surface); }
.review-register { display: grid; grid-template-columns: minmax(140px, .8fr) minmax(120px, .6fr) minmax(220px, 1.4fr) auto; gap: 10px; align-items: end; padding: 16px 18px; border-bottom: 1px solid var(--color-line); }
.review-register label { display: grid; gap: 6px; min-width: 0; color: var(--color-muted); font-size: 12px; font-weight: 600; }
.review-register input, .review-confirm select, .review-url { width: 100%; min-width: 0; height: 38px; padding: 0 10px; border: 1px solid var(--color-line-strong); border-radius: 8px; color: var(--color-text-strong); background: var(--color-surface); font: inherit; }
.review-toolbar { display: flex; align-items: center; justify-content: space-between; gap: 12px; padding: 16px 18px; border-bottom: 1px solid var(--color-line); }
.review-toolbar p, .review-notice { margin: 0; color: var(--color-muted); font-size: 12px; line-height: 1.6; }
.review-notice { padding: 10px 18px 0; }
.review-confirm { display: grid; gap: 8px; margin: 12px 18px 0; padding: 14px; border: 1px solid var(--color-line-strong); border-radius: 10px; background: var(--color-surface-muted); }
.review-confirm h2 { margin: 0; font-size: 14px; }
.review-confirm p { margin: 0; color: var(--color-muted-strong); font-size: 13px; }
.review-confirm label { display: grid; gap: 6px; color: var(--color-muted); font-size: 12px; font-weight: 600; }
.review-confirm div, .review-actions { display: flex; flex-wrap: wrap; gap: 8px; }
.review-state { display: grid; min-height: 140px; place-items: center; margin: 0; padding: 24px; color: var(--color-muted); font-size: 14px; text-align: center; }
.review-error { display: flex; min-height: 140px; align-items: center; justify-content: center; gap: 10px; padding: 24px; color: var(--color-danger); font-size: 14px; }
.review-error-inline { min-height: 0; justify-content: flex-start; padding: 12px 18px; }
.review-table-wrap { overflow-x: auto; }
.review-table { width: 100%; border-collapse: collapse; text-align: left; }
.review-table th, .review-table td { padding: 14px 16px; border-bottom: 1px solid var(--color-line-soft); white-space: nowrap; }
.review-table th { color: var(--color-muted); background: var(--color-surface-muted); font-size: 12px; font-weight: 600; }
.review-table td { color: var(--color-text-strong); font-size: 13px; }
.review-table .numeric { text-align: right; font-variant-numeric: tabular-nums; }
.review-id { font-family: ui-monospace, SFMono-Regular, Consolas, monospace; font-size: 12px; }
.review-status { display: inline-flex; padding: 3px 8px; border-radius: 999px; font-size: 12px; font-weight: 600; }
.tone-success { color: var(--color-success); background: var(--color-success-soft); }
.tone-warning { color: #8a5a12; background: #fff6e8; }
.tone-danger { color: var(--color-danger); background: var(--color-danger-soft); }
.tone-muted { color: var(--color-muted-strong); background: var(--color-surface-muted); }
.review-danger { color: #fff; border-color: var(--color-danger); background: var(--color-danger); }
.review-detail-row td { background: var(--color-surface-muted); white-space: normal; }
.review-detail { display: grid; grid-template-columns: repeat(4, minmax(0, 1fr)); gap: 12px; margin: 0; }
.review-detail div { display: grid; gap: 4px; min-width: 0; }
.review-detail dt { color: var(--color-muted); font-size: 11px; }
.review-detail dd { margin: 0; overflow-wrap: anywhere; }
.review-files { grid-column: 1 / -1; }
.review-cards { display: none; margin: 0; padding: 0; list-style: none; }
.review-card { display: grid; gap: 12px; padding: 16px; border-bottom: 1px solid var(--color-line-soft); }
.review-card-title { display: flex; align-items: center; justify-content: space-between; gap: 8px; }
.review-card dl { display: grid; grid-template-columns: 1fr 1fr; gap: 10px; margin: 0; }
.review-card dl div { display: grid; gap: 4px; min-width: 0; }
.review-card dt { color: var(--color-muted); font-size: 11px; }
.review-card dd { margin: 0; overflow-wrap: anywhere; }
@media (max-width: 900px) {
  .review-register { grid-template-columns: 1fr; }
  .review-toolbar { align-items: flex-start; flex-direction: column; }
  .review-table-wrap { display: none; }
  .review-cards { display: grid; }
  .review-detail { grid-template-columns: 1fr 1fr; }
}
</style>
