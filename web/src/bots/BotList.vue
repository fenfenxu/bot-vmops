<script setup lang="ts">
import { computed, defineAsyncComponent, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import { ArrowLeft, ArrowRight, Bot, ChevronLeft, ChevronRight, RefreshCw, Search } from '@lucide/vue'
import { ApiError } from '../api'
import { currentLocale, localeTag } from '../i18n'
import { bytes, clock, percent } from '../metrics'
import { BOT_VIEW_PAGE_SIZE as BOT_PAGE_SIZE, botGroupOptions, createBotClient, filterBots, freshBotOverview, sortBots } from './api'
import type { BotOverview, MainDesktopCard } from './api'
import { CAPABILITY_LABELS, CAPABILITY_ORDER, capabilityReason, capabilitySupported, matchSourceLabel } from './bots'
const BotDetail = defineAsyncComponent(() => import('./BotDetail.vue'))

const props = withDefaults(defineProps<{ selectedId?: string | null }>(), { selectedId: null })
const emit = defineEmits<{ expired: []; navigate: [id: string | null] }>()
const { t } = useI18n()
const client = createBotClient()
const rows = ref<BotOverview[]>([]), loading = ref(false), error = ref('')
const searchInput = ref(''), search = ref(''), state = ref(''), source = ref(''), group = ref(''), sort = ref('default'), page = ref(1)
const mainDesktop = ref<MainDesktopCard | null>(null)
const now = ref(Date.now())
let controller: AbortController | undefined
let sequence = 0
let clockTimer: ReturnType<typeof setInterval> | undefined

const currentRows = computed(() => rows.value.map(row => freshBotOverview(row, now.value)))
const groupOptions = computed(() => botGroupOptions(currentRows.value))
const filtered = computed(() => sortBots(filterBots(currentRows.value, search.value, state.value, source.value, group.value), sort.value))
const pages = computed(() => Math.max(1, Math.ceil(filtered.value.length / BOT_PAGE_SIZE)))
const visible = computed(() => props.selectedId ? currentRows.value.filter(row => row.bot.id === props.selectedId)
  : filtered.value.slice((page.value - 1) * BOT_PAGE_SIZE, page.value * BOT_PAGE_SIZE))
const failedCount = computed(() => rows.value.filter(row => row.requestError).length)
const detailHref = (id: string) => `/bots?bot=${encodeURIComponent(id)}`
const displayName = (row: BotOverview) => row.bot.card?.identity.name || row.bot.name
const avatarUrl = (id: string) => `/api/bots/${encodeURIComponent(id)}/avatar`
function activityText(row: BotOverview) {
  const activity = row.bot.card?.activity
  if (!activity || activity.unavailable_reason) return t('botsUi.activityUnavailable')
  const time = activity.last_message_unix_ms == null ? t('botsUi.noMessages') : clock(activity.last_message_unix_ms)
  return t('botsUi.activityLine', { time, user: activity.user_messages ?? '—', assistant: activity.assistant_messages ?? '—' })
}
function hideAvatar(event: Event) {
  const image = event.target
  if (image instanceof HTMLImageElement) image.style.display = 'none'
}

async function refresh(force = true) {
  controller?.abort()
  const request = new AbortController(), current = ++sequence
  controller = request
  loading.value = true
  error.value = ''
  rows.value = []
  try {
    const result = await client.load(request.signal, force)
    if (current !== sequence || request.signal.aborted) return
    rows.value = result.rows
    mainDesktop.value = result.mainDesktop
    now.value = Date.now()
  } catch (caught) {
    if (current !== sequence || request.signal.aborted) return
    request.abort()
    if (caught instanceof ApiError && caught.status === 401) { client.clear(); emit('expired') }
    else error.value = caught instanceof Error ? caught.message : t('botsUi.listUnavailable')
  } finally {
    if (current === sequence) loading.value = false
  }
}
function applySearch() { search.value = searchInput.value.trim() }
watch([search, state, source, group, sort], () => { page.value = 1; if (loading.value) void refresh(false) })
watch(pages, value => { if (!loading.value) page.value = Math.min(page.value, value) })
watch(() => props.selectedId, () => { void refresh(false) })
onMounted(() => {
  void refresh(false)
  clockTimer = setInterval(() => { now.value = Date.now() }, 1000)
})
onBeforeUnmount(() => { sequence++; controller?.abort(); clearInterval(clockTimer); client.clear() })
</script>

<template>
  <section class="bot-section" :aria-label="t('botsUi.overviewAria')" :aria-busy="loading">
    <div class="bot-toolbar">
      <div class="bot-heading">
        <a v-if="selectedId" href="/bots" class="bot-back" @click.prevent="emit('navigate', null)"><ArrowLeft :size="16" />{{ t('botsUi.backList') }}</a>
        <h2><Bot :size="18" />{{ selectedId ? t('botsUi.detail') : t('botsUi.registered') }}</h2>
        <p>{{ t('botsUi.blurb') }}</p>
      </div>
      <button class="bot-button" :aria-label="t('botsUi.refreshList')" @click="refresh()"><RefreshCw :size="15" />{{ loading ? t('botsUi.reload') : t('botsUi.refresh') }}</button>
    </div>
    <form v-if="!selectedId" class="bot-filters" @submit.prevent="applySearch">
      <label class="bot-search"><span>{{ t('botsUi.search') }}</span><div><Search :size="16" /><input v-model="searchInput" :aria-label="t('botsUi.search')" :placeholder="t('botsUi.searchPlaceholder')" maxlength="128"><button type="submit">{{ t('botsUi.search') }}</button></div></label>
      <label><span>{{ t('botsUi.runState') }}</span><select v-model="state" :aria-label="t('botsUi.statusAria')"><option value="">{{ t('botsUi.allStates') }}</option><option value="running">{{ t('botsUi.running') }}</option><option value="restarted">{{ t('botsUi.recentRestart') }}</option><option value="unavailable">{{ t('botsUi.unavailable') }}</option></select></label>
      <label><span>{{ t('botsUi.resourceSource') }}</span><select v-model="source" :aria-label="t('botsUi.sourceAria')"><option value="">{{ t('botsUi.allSources') }}</option><option value="cgroup">cgroup</option><option value="process_tree">{{ t('botsUi.treeRssSum') }}</option><option value="unavailable">{{ t('botsUi.resourceUnavailable') }}</option></select></label>
      <label><span>{{ t('botsUi.group') }}</span><select v-model="group" :aria-label="t('botsUi.groupAria')"><option value="">{{ t('botsUi.allGroups') }}</option><option v-for="name in groupOptions" :key="name" :value="name">{{ name }}</option><option value="ungrouped">{{ t('botsUi.ungrouped') }}</option></select></label>
      <label><span>{{ t('botsUi.sort') }}</span><select v-model="sort" :aria-label="t('botsUi.sortAria')"><option value="default">{{ t('botsUi.sortDefault') }}</option><option value="activity">{{ t('botsUi.sortActivity') }}</option><option value="disk">{{ t('botsUi.sortDisk') }}</option><option value="rss">{{ t('botsUi.sortRss') }}</option><option value="cpu">{{ t('botsUi.sortCpu') }}</option><option value="name">{{ t('botsUi.sortName') }}</option></select></label>
    </form>
    <article v-if="!selectedId && mainDesktop" class="panel bot-main-desktop" data-main-desktop>
      <div class="bot-card-heading"><div><h3>{{ mainDesktop.label }}</h3><p class="bot-id">DISPLAY {{ mainDesktop.display }}</p></div><span class="bot-status" :class="mainDesktop.online ? 'running' : 'muted'">{{ mainDesktop.unavailable_reason ? t('botsUi.desktopUnknown') : mainDesktop.online ? t('botsUi.desktopOnline') : t('botsUi.desktopOffline') }}</span></div>
      <p class="bot-reason">{{ mainDesktop.note }}</p>
      <dl class="bot-values"><div><dt>CPU</dt><dd>{{ mainDesktop.cpu_percent == null ? t('botsUi.unavailable') : percent(mainDesktop.cpu_percent) }}</dd></div><div><dt>RSS</dt><dd>{{ mainDesktop.rss_bytes == null ? t('botsUi.unavailable') : bytes(mainDesktop.rss_bytes) }}</dd></div><div><dt>{{ t('botsUi.processCount') }}</dt><dd>{{ mainDesktop.process_count == null ? t('botsUi.unavailable') : mainDesktop.process_count }}</dd></div></dl>
      <p class="bot-badges"><span v-if="mainDesktop.xvfb">Xvfb</span><span v-if="mainDesktop.x11vnc">x11vnc</span><span v-if="mainDesktop.exec_daemon">exec-daemon</span></p>
    </article>
    <p class="bot-accounting">{{ t('botsUi.accounting') }}</p>
    <div v-if="error" class="bot-message bot-error" role="alert"><p>{{ error }}</p><button class="bot-button" @click="refresh()">{{ t('botsUi.retry') }}</button></div>
    <p v-else-if="loading" class="bot-message" role="status">{{ t('botsUi.loading') }}</p>
    <template v-else>
      <div v-if="failedCount" class="bot-message bot-error" role="alert"><p>{{ t('botsUi.restartFail', { n: failedCount }) }}</p><button class="bot-button" @click="refresh()">{{ t('botsUi.retryQuery') }}</button></div>
      <p v-if="!visible.length" class="bot-message" role="status">{{ selectedId ? t('botsUi.notFound') : rows.length ? t('botsUi.emptyFilter') : t('botsUi.emptyNone') }}</p>
      <div v-else class="bot-grid" :class="{ 'bot-detail': selectedId }">
        <article v-for="row in visible" :key="row.bot.id" class="panel bot-card" :data-bot-id="row.bot.id">
          <div class="bot-card-heading"><img v-if="row.bot.card?.identity.has_avatar" class="bot-avatar" :src="avatarUrl(row.bot.id)" alt="" @error="hideAvatar"><div><h3 v-if="selectedId">{{ displayName(row) }}</h3><h3 v-else><a :href="detailHref(row.bot.id)" @click.prevent="emit('navigate', row.bot.id)">{{ displayName(row) }}<ArrowRight :size="14" /></a></h3><p class="bot-id">{{ row.bot.id }} · {{ row.bot.adapter_kind }}</p><p v-if="row.bot.card?.identity.description" class="bot-bio">{{ row.bot.card.identity.description }}<span v-if="row.bot.card.identity.description_truncated">…</span></p></div><span class="bot-status" :class="row.state">{{ row.statusLabel }}</span></div>
          <p v-if="row.bot.card" class="bot-badges"><span v-if="row.bot.card.identity.group">{{ row.bot.card.identity.group }}</span><span v-else-if="row.bot.card.identity.group_unavailable">{{ t('botsUi.groupUnavailable') }}</span><span v-else>{{ t('botsUi.ungrouped') }}</span><span v-if="row.bot.card.identity.pinned" class="pin">{{ t('botsUi.pinned') }}</span><span v-if="row.bot.card.identity.hidden_from_sidebar" class="hidden">{{ t('botsUi.hidden') }}</span><span :class="row.bot.runtime?.desktop?.online ? 'online' : ''">{{ row.bot.runtime?.desktop?.online ? t('botsUi.desktopOnline') : row.bot.runtime ? t('botsUi.desktopOffline') : t('botsUi.desktopUnknown') }}</span><span v-if="row.bot.runtime?.desktop?.xvfb">Xvfb</span><span v-if="row.bot.runtime?.desktop?.x11vnc">x11vnc</span><span v-if="row.bot.runtime?.desktop?.exec_daemon">exec-daemon</span></p>
          <p v-if="row.bot.card" class="bot-reason">{{ activityText(row) }}</p>
          <p v-if="row.bot.card" class="bot-reason">{{ row.bot.card.disk.unavailable_reason ? t('botsUi.diskUnavailable') : t('botsUi.diskLine', { total: bytes(row.bot.card.disk.total_bytes), attachments: bytes(row.bot.card.disk.attachments_bytes), assets: bytes(row.bot.card.disk.assets_bytes), blobs: bytes(row.bot.card.disk.blobs_bytes), truncated: row.bot.card.disk.truncated ? t('botsUi.diskTruncated') : '' }) }}<span v-if="row.bot.card.disk.cursor_store_bytes != null"> · {{ t('botsUi.cursorStore', { value: bytes(row.bot.card.disk.cursor_store_bytes) }) }}</span></p>
          <p class="bot-reason">{{ row.statusReason }}</p>
          <div class="bot-resource-heading"><span class="bot-source">{{ row.memory != null ? 'cgroup v2' : t('botsUi.cgroupUnavailable') }}</span><span v-if="row.sampledAt">{{ t('botsUi.sampledAt', { time: clock(row.sampledAt) }) }}</span></div>
          <dl class="bot-values"><div><dt>CPU</dt><dd>{{ row.cpu == null ? t('botsUi.unavailable') : percent(row.cpu) }}</dd></div><div><dt>{{ t('botsUi.cgroupMem') }}</dt><dd>{{ row.memory == null ? t('botsUi.unavailable') : bytes(row.memory) }}</dd></div><div><dt>{{ t('botsUi.treeRssSum') }}</dt><dd :class="{ 'bot-missing': row.treeRss == null }">{{ row.treeRss == null ? t('botsUi.unavailable') : bytes(row.treeRss) }}</dd></div></dl>
          <p v-if="row.resourceReason" class="bot-reason">{{ row.resourceReason }}</p>
          <p class="bot-reason bot-rss-reason">{{ row.rssReason }}</p>
          <p v-if="row.requestError" class="bot-reason bot-query-error">{{ t('botsUi.restartEvents', { error: row.requestError }) }}</p>
          <dl class="bot-metadata"><div v-if="row.cgroupSampledAt"><dt>{{ t('botsUi.cgroupSample') }}</dt><dd>{{ clock(row.cgroupSampledAt) }}</dd></div><div v-if="row.treeRssSampledAt"><dt>{{ t('botsUi.rssSource') }}</dt><dd>{{ clock(row.treeRssSampledAt) }}</dd></div></dl>
          <dl class="bot-metadata"><div v-if="row.cgroupPath != null"><dt>{{ t('botsUi.cgroupScope') }}</dt><dd>{{ row.cgroupPath }}</dd></div><div v-if="row.memory != null"><dt>{{ t('botsUi.cgroupLimit') }}</dt><dd>{{ row.memoryLimit == null ? t('botsUi.noLimit') : bytes(row.memoryLimit) }}</dd></div><div><dt>{{ t('botsUi.workingDir') }}</dt><dd>{{ row.bot.working_dir || t('botsUi.authorizedRoot') }}</dd></div><div v-if="row.generation"><dt>{{ t('botsUi.generation') }}</dt><dd>{{ t('botsUi.pidStarted', { pid: row.generation.pid, time: new Date(row.generation.start_time_unix_seconds * 1000).toLocaleString(localeTag(currentLocale()), { hour12: false }) }) }}</dd></div></dl>
          <p class="bot-reason">{{ t('botsUi.matchSource', { label: matchSourceLabel(row.bot.match_conditions) ?? t('botsUi.matchUnset') }) }}</p>
          <ul class="bot-capabilities" :aria-label="t('botsUi.capsAria')"><li v-for="key in CAPABILITY_ORDER" :key="key" :class="{ supported: capabilitySupported(row.bot.capabilities[key]) }" :title="capabilityReason(row.bot.capabilities[key])">{{ CAPABILITY_LABELS[key] }} · {{ capabilitySupported(row.bot.capabilities[key]) ? t('botsUi.supported') : t('botsUi.unsupported') }}</li></ul>
          <a v-if="!selectedId" :href="detailHref(row.bot.id)" class="bot-open" @click.prevent="emit('navigate', row.bot.id)">{{ t('botsUi.viewDetail') }}<ArrowRight :size="14" /></a>
        </article>
      </div>
      <div v-if="!selectedId" class="bot-pagination"><span>{{ t('botsUi.matchCount', { filtered: filtered.length, total: rows.length }) }}</span><div><button class="bot-button" :aria-label="t('botsUi.prevAria')" :disabled="page <= 1" @click="page--"><ChevronLeft :size="16" /></button><span>{{ t('botsUi.page', { page, pages }) }}</span><button class="bot-button" :aria-label="t('botsUi.nextAria')" :disabled="page >= pages" @click="page++"><ChevronRight :size="16" /></button></div></div>
      <BotDetail v-if="selectedId && visible.length" :bot-id="selectedId" @expired="emit('expired')" />
    </template>
  </section>
</template>

<style scoped>
.bot-section{min-width:0;margin-bottom:22px}.bot-toolbar,.bot-heading h2,.bot-button,.bot-back,.bot-card h3 a,.bot-open{display:flex;align-items:center;gap:8px}.bot-toolbar{justify-content:space-between;gap:16px;margin-bottom:18px}.bot-heading h2{font-size:15px;font-weight:550}.bot-heading p,.bot-accounting{font-size:11px;color:#70848e;line-height:1.8}.bot-heading p{margin-top:6px}.bot-button{flex-shrink:0;border:1px solid #dce7e7;background:#fff;padding:8px 10px;border-radius:6px;font-size:11px;min-height:36px}.bot-back{color:#087f70;font-size:12px;margin-bottom:14px}.bot-filters{display:flex;align-items:flex-end;gap:12px;margin-bottom:14px;flex-wrap:wrap}.bot-filters label{display:grid;gap:6px;font-size:11px;color:#657c87;min-width:0}.bot-search{flex:1;min-width:200px!important}.bot-search>div{display:flex;align-items:center;gap:8px;background:#fff;border:1px solid #dce7e7;border-radius:6px;padding-left:10px}.bot-search input{min-width:0;flex:1;border:0;background:transparent;padding:9px 0;color:#344f59;outline-offset:0}.bot-search button{font-size:11px;padding:10px;color:#087f70}.bot-filters select{background:#fff;border:1px solid #dce7e7;border-radius:6px;padding:9px;min-height:38px;color:#344f59}.bot-accounting{margin-bottom:16px}.bot-grid{display:grid;grid-template-columns:repeat(2,minmax(0,1fr));gap:16px}.bot-card{padding:20px;min-width:0}.bot-card-heading{display:flex;justify-content:space-between;gap:12px;align-items:flex-start}.bot-card-heading>div{min-width:0}.bot-card h3{font-size:14px;margin:0;overflow-wrap:anywhere}.bot-card h3 a{color:#157d6e;flex-wrap:wrap}.bot-id{font-size:10px;color:#728790;overflow-wrap:anywhere;margin-top:5px}.bot-status{flex-shrink:0;border-radius:5px;padding:4px 7px;font-size:11px;background:#eef1f3;color:#687d87}.bot-status.running{color:#08745c;background:#eaf6f0}.bot-status.restarted{color:#8a5a14;background:#fff3dd}.bot-reason{color:#72848e;font-size:11px;line-height:1.8;margin-top:8px;overflow-wrap:anywhere}.bot-resource-heading{display:flex;flex-wrap:wrap;justify-content:space-between;gap:8px;align-items:center;margin-top:17px;color:#7b8f99;font-size:10px}.bot-source{border:1px solid #dce9e5;color:#47756a;border-radius:4px;padding:2px 6px}.bot-values{display:grid;grid-template-columns:repeat(3,minmax(0,1fr));gap:12px;margin:14px 0}.bot-values>div{min-width:0}.bot-values dt,.bot-metadata dt{font-size:10px;color:#7e919b}.bot-values dd{font-size:17px;font-weight:550;margin:6px 0 0;overflow-wrap:anywhere;font-variant-numeric:tabular-nums}.bot-values .bot-missing{color:#7c8d96;font-size:13px}.bot-metadata{border-top:1px solid #edf2f4;margin:14px 0 0;padding-top:12px;display:grid;gap:9px}.bot-metadata>div{display:grid;grid-template-columns:90px minmax(0,1fr);gap:8px}.bot-metadata dd{margin:0;overflow-wrap:anywhere;font-size:11px;color:#516d78}.bot-open{color:#087f70;font-size:11px;margin-top:16px;width:max-content}.bot-pagination,.bot-pagination>div{display:flex;align-items:center;gap:10px}.bot-pagination{justify-content:space-between;color:#718791;font-size:11px;margin-top:18px;flex-wrap:wrap}.bot-message{padding:22px;background:#fff;border:1px solid #e1e9eb;border-radius:7px;color:#70858e;display:flex;align-items:center;justify-content:space-between;gap:12px;line-height:1.8;font-size:12px;margin-bottom:16px;overflow-wrap:anywhere}.bot-error{color:#9d4e38;border-color:#efd5c9}.bot-detail{grid-template-columns:1fr}
@media(max-width:1100px){.bot-grid{grid-template-columns:1fr}}
@media(max-width:540px){.bot-toolbar{align-items:flex-start}.bot-card{padding:16px}.bot-filters{gap:10px}.bot-filters label{flex:1}.bot-filters .bot-search{flex-basis:100%}.bot-filters select{width:100%}.bot-values{gap:8px}.bot-values dd{font-size:15px}.bot-message{padding:16px;flex-wrap:wrap}.bot-metadata>div{grid-template-columns:82px minmax(0,1fr)}}
.bot-capabilities{display:flex;flex-wrap:wrap;gap:6px;list-style:none;padding:0;margin:12px 0 0;font-size:10px;color:#788b94}.bot-capabilities li{border-radius:4px;background:#f1f4f5;padding:3px 6px}.bot-capabilities .supported{background:#eaf6f0;color:#08745c}
.bot-avatar{width:40px;height:40px;border-radius:8px;object-fit:cover;flex-shrink:0;background:#e7eef0}.bot-bio{margin:6px 0 0;color:#4d656f;font-size:12px;line-height:1.5;display:-webkit-box;-webkit-line-clamp:2;-webkit-box-orient:vertical;overflow:hidden}.bot-badges{display:flex;flex-wrap:wrap;gap:6px;margin-top:10px}.bot-badges span{border-radius:4px;background:#f3f6f7;color:#5d7580;font-size:10px;padding:3px 6px}.bot-badges .pin{background:#fff3dd;color:#8a5a14}.bot-badges .hidden{background:#f8e8e4;color:#9d4e38}.bot-badges .online{background:#eaf6f0;color:#08745c}.bot-main-desktop{padding:16px 18px;margin-bottom:16px;border-color:#d5e4ea}.bot-card-heading{align-items:flex-start}
</style>
