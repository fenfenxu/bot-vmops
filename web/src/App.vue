<script setup lang="ts">
import { computed, defineAsyncComponent, onBeforeUnmount, onMounted, ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import { Bot, FolderOpen, Activity, ArrowDown, ArrowRight, ArrowUp, ArrowUpDown, ChevronDown, ChevronLeft, ChevronRight, CircleAlert, Clock3, HardDrive, LayoutDashboard, ListTree, LogOut, Package, Search, Server, ShieldCheck, Terminal } from '@lucide/vue'
import LocaleSwitch from './components/LocaleSwitch.vue'
import ThemeSwitch from './components/ThemeSwitch.vue'
const FileManager = defineAsyncComponent(() => import('./FileManager.vue'))
const HistoryPanel = defineAsyncComponent(() => import('./HistoryPanel.vue'))
const AuditPanel = defineAsyncComponent(() => import('./audit/AuditPanel.vue'))
const BotList = defineAsyncComponent(() => import('./bots/BotList.vue'))
const ReviewPacks = defineAsyncComponent(() => import('./review/ReviewPacks.vue'))
import { bytes, clock, percent, percentage, uptime } from './metrics'
import { useMonitor } from './useMonitor'
import ProcessThreads from './ProcessThreads.vue'
import LiveTrends from './LiveTrends.vue'
import { api, checkUpdate } from './api'
import type { Health, UpdateStatus } from './types'
import type { ProcessMetrics } from './types'
const { csrf, checking, submitting, token, loginError, error, tab, system, top, list, samples, liveEnd, connection, sort, order, processSearch, offset, limit,
  autoRefreshEnabled, refreshIntervalMs, login, logout, clearSession, selectTab, search, sortProcesses, page, setAutoRefresh, setRefreshInterval } = useMonitor()
const { t } = useI18n()
const version = ref('')
const updateStatus = ref<UpdateStatus | null>(null)
const updateChecking = ref(false)
const updateCopied = ref(false)
onMounted(async () => {
  try { const health = await api<Health>('/api/health'); version.value = health.version }
  catch { /* version stays empty when the service is unreachable */ }
})
async function checkForUpdate() {
  updateChecking.value = true
  updateCopied.value = false
  try { updateStatus.value = await checkUpdate() }
  catch (e) { updateStatus.value = { current_version: version.value, latest_version: 'unknown', update_available: false, instructions: t('update.failed', { error: e instanceof Error ? e.message : t('update.unknownError') }) } }
  finally { updateChecking.value = false }
}
function copyUpdateInstructions() {
  if (!updateStatus.value) return
  navigator.clipboard.writeText(updateStatus.value.instructions).then(() => {
    updateCopied.value = true
    setTimeout(() => updateCopied.value = false, 2000)
  })
}
const auditVisible = ref(new URLSearchParams(location.search).get('view') === 'audit')
const botsVisible = ref(location.pathname === '/bots' || new URLSearchParams(location.search).get('view') === 'bots')
const selectedBot = ref(new URLSearchParams(location.search).get('bot'))
const expandedProcess = ref<string | null>(null)
const processKey = (process: ProcessMetrics) => `${process.pid}:${process.start_time_unix_seconds}`
function toggleThreads(process: ProcessMetrics) {
  const key = processKey(process)
  expandedProcess.value = expandedProcess.value === key ? null : key
}
watch(list, value => {
  if (!value?.processes.some(process => processKey(process) === expandedProcess.value)) expandedProcess.value = null
})
watch(tab, () => { expandedProcess.value = null })
const platformName = computed(() => system.value?.platform === 'macos' ? 'macOS' : system.value?.platform === 'linux' ? 'Linux' : system.value?.platform || t('connection.waitingSample'))
const connectionName = computed(() => connection.value === 'live' ? t('connection.live') : connection.value === 'connecting' ? t('connection.connecting') : t('connection.offline'))
const pageTitle = computed(() => botsVisible.value ? selectedBot.value ? t('nav.botDetail') : t('nav.bots') : auditVisible.value ? t('nav.audit') : ({ overview: t('nav.overview'), history: t('nav.history'), files: t('nav.files'), processes: t('nav.processes'), bots: t('nav.bots'), 'review-packs': t('nav.reviewPacks') })[tab.value])
const pageDescription = computed(() => botsVisible.value ? t('page.botsDesc') : auditVisible.value ? t('page.auditDesc') : ({ overview: t('page.overviewDesc'), history: t('page.historyDesc'), files: t('page.filesDesc'), processes: t('page.processesDesc'), bots: t('page.botsDesc'), 'review-packs': t('page.reviewDesc') })[tab.value])
const progress = (value: number | null | undefined) => ({ width: `${Math.min(100, Math.max(0, value ?? 0))}%` })
function selectPageTab(value: 'overview' | 'history' | 'files' | 'processes' | 'bots' | 'review-packs') {
  if (value === 'bots') { showBots(); return }
  auditVisible.value = false
  botsVisible.value = false
  selectedBot.value = null
  selectTab(value)
}
function showBots(id: string | null = null) {
  tab.value = 'bots'
  const query = new URLSearchParams()
  if (id != null) query.set('bot', id)
  const path = query.size ? `/bots?${query}` : '/bots'
  if (location.pathname + location.search !== path) history.pushState({}, '', path)
  syncPageRoute()
}
function showAudit() {
  botsVisible.value = false
  selectedBot.value = null
  auditVisible.value = true
  if (new URLSearchParams(location.search).get('view') !== 'audit') history.pushState({}, '', '/?view=audit')
}
function syncPageRoute() {
  const query = new URLSearchParams(location.search)
  auditVisible.value = query.get('view') === 'audit'
  botsVisible.value = location.pathname === '/bots' || query.get('view') === 'bots'
  selectedBot.value = botsVisible.value ? query.get('bot') : null
}
onMounted(() => window.addEventListener('popstate', syncPageRoute))
onBeforeUnmount(() => window.removeEventListener('popstate', syncPageRoute))
</script>

<template>
  <div v-if="!csrf" class="login-shell">
    <div class="login-brand"><span class="brand-icon"><Activity :size="23" /></span><strong>Bot VM Ops</strong><span class="brand-divider"></span><span class="login-sub">{{ t('login.brandSub') }}</span><div class="login-prefs"><LocaleSwitch class="login-locale" /><ThemeSwitch class="login-theme" /></div></div>
    <main class="login-main">
      <section class="login-story"><div class="eyebrow">YOUR HOST, AT A GLANCE</div><h1>{{ t('login.title') }}<br>{{ t('login.title2') }}</h1><p>{{ t('login.lede') }}<br>{{ t('login.lede2') }}</p><div class="story-line"><span></span><Activity :size="18" /><span></span></div><div class="story-footer"><Server :size="16" /> {{ t('login.story') }}</div></section>
      <section class="login-card"><div class="login-lock"><ShieldCheck :size="25" /></div><h2>{{ t('login.cardTitle') }}</h2><p>{{ t('login.cardLede') }}</p><form @submit.prevent="login"><label for="token">{{ t('login.tokenLabel') }}</label><input id="token" v-model="token" type="password" autocomplete="off" spellcheck="false" maxlength="64" :placeholder="t('login.tokenPlaceholder')" required :disabled="checking || submitting"><p v-if="loginError" role="alert" class="form-error">{{ loginError }}</p><button class="primary-button" :disabled="checking || submitting">{{ checking ? t('login.checking') : submitting ? t('login.submitting') : t('login.submit') }}<ArrowRight :size="17" /></button></form><div class="credential-note"><Terminal :size="16" /><span>{{ t('login.tokenNote') }}<br><code>{{ t('login.tokenNoteFile') }}</code> {{ t('login.tokenNoteSuffix') }}</span></div><div class="login-foot"><ShieldCheck :size="14" /> {{ t('login.noStore') }}</div></section>
    </main><footer class="login-bottom">Bot VM Ops <span>·</span> {{ t('login.footer') }}</footer>
  </div>
  <div v-else class="app-shell">
    <aside class="sidebar"><a class="brand" href="/" @click.prevent="selectPageTab('overview')"><span class="brand-icon"><Activity :size="22" /></span><span>Bot VM Ops<small>{{ t('login.brandSub') }}</small></span></a><div class="workspace"><div class="workspace-icon"><Server :size="18" /></div><div><strong>{{ t('nav.currentHost') }}</strong><span>{{ platformName }} <template v-if="system">/ {{ system.architecture }}</template></span></div><span class="tiny-dot" :class="connection" /></div><div class="nav-label">{{ t('nav.workspace') }}</div><nav :aria-label="t('nav.main')"><button :class="{ active: tab === 'overview' && !auditVisible && !botsVisible }" @click="selectPageTab('overview')"><LayoutDashboard :size="18" />{{ t('nav.overview') }}<ChevronRight v-if="tab === 'overview' && !auditVisible && !botsVisible" :size="14" class="nav-arrow" /></button><button :class="{ active: tab === 'history' && !auditVisible && !botsVisible }" @click="selectPageTab('history')"><Clock3 :size="18" />{{ t('nav.history') }}<ChevronRight v-if="tab === 'history' && !auditVisible && !botsVisible" :size="14" class="nav-arrow" /></button><button :class="{ active: tab === 'processes' && !auditVisible && !botsVisible }" @click="selectPageTab('processes')"><ListTree :size="18" />{{ t('nav.processes') }}<ChevronRight v-if="tab === 'processes' && !auditVisible && !botsVisible" :size="14" class="nav-arrow" /></button><button :class="{ active: tab === 'files' && !auditVisible && !botsVisible }" @click="selectPageTab('files')"><FolderOpen :size="18" />{{ t('nav.files') }}<ChevronRight v-if="tab === 'files' && !auditVisible && !botsVisible" :size="14" class="nav-arrow" /></button><button :class="{ active: tab === 'review-packs' && !auditVisible && !botsVisible }" @click="selectPageTab('review-packs')"><Package :size="18" />{{ t('nav.reviewPacks') }}<ChevronRight v-if="tab === 'review-packs' && !auditVisible && !botsVisible" :size="14" class="nav-arrow" /></button><button :class="{ active: botsVisible }" @click="showBots()"><Bot :size="18" />{{ t('nav.bots') }}<ChevronRight v-if="botsVisible" :size="14" class="nav-arrow" /></button><button :class="{ active: auditVisible }" @click="showAudit"><ShieldCheck :size="18" />{{ t('nav.audit') }}<ChevronRight v-if="auditVisible" :size="14" class="nav-arrow" /></button></nav><div class="sidebar-bottom"><div class="sidebar-prefs"><LocaleSwitch class="sidebar-locale" /><ThemeSwitch class="sidebar-theme" /></div><div class="scope-note"><ShieldCheck :size="17" /><span>{{ t('nav.scope') }}<small>{{ t('nav.scopeSub') }}</small></span></div><button class="logout" @click="logout"><LogOut :size="15" />{{ t('nav.logout') }}</button><div class="version">BOT VM OPS <span v-if="version">v{{ version }}</span><button class="update-check" :disabled="updateChecking" @click="checkForUpdate">{{ updateChecking ? t('nav.checkingUpdate') : t('nav.checkUpdate') }}</button></div></div></aside>
    <div class="main-shell"><header class="topbar"><div class="breadcrumb">{{ t('nav.workspace') }}<ChevronRight :size="13" /><strong>{{ pageTitle }}</strong></div><div class="status-pill" :class="connection"><span class="tiny-dot" :class="connection" />{{ connectionName }}</div></header>
      <main class="dashboard"><div class="page-title"><div><div class="eyebrow">HOST OBSERVABILITY</div><h1>{{ pageTitle }}</h1><p>{{ pageDescription }}</p></div><div v-if="system" class="host-meta"><span><Server :size="14" />{{ platformName }} · {{ system.architecture }}</span><small>{{ t('page.uptime', { value: uptime(system.uptime_seconds) }) }}</small></div></div>
        <div v-if="error" role="alert" class="notice"><CircleAlert :size="16" />{{ error }}</div>
        <template v-if="tab === 'overview' && !auditVisible && !botsVisible">
          <LiveTrends :samples="samples" :system="system" :top="top" :end="liveEnd" @history="selectPageTab('history')" />
          <section class="panel disk-panel disk-space-panel"><div class="panel-heading"><h2><HardDrive :size="17" />{{ t('overview.diskSpace') }}</h2><span class="panel-meta">{{ t('overview.mounts', { n: system?.disks.length ?? '—' }) }}</span></div><div class="disk-list"><div v-for="disk in system?.disks" :key="disk.mount_point + disk.name" class="disk-item"><div class="disk-title"><span :title="disk.mount_point">{{ disk.mount_point }}</span><small>{{ t('overview.available', { free: bytes(disk.available_bytes), total: bytes(disk.total_bytes) }) }}</small></div><div class="disk-track"><span :style="progress(percentage(disk.total_bytes != null && disk.available_bytes != null ? disk.total_bytes - disk.available_bytes : null, disk.total_bytes))" /></div></div><div v-if="!system?.disks.length" class="empty-state">{{ t('overview.waitDisk') }}</div></div></section>
          <section class="panel"><div class="panel-heading"><h2><ListTree :size="17" />{{ t('overview.memRank') }}</h2><button class="text-button" @click="selectPageTab('processes')">{{ t('overview.allProcesses') }}<ArrowRight :size="14" /></button></div><div class="table-scroll"><table><thead><tr><th>{{ t('overview.process') }}</th><th>PID</th><th>{{ t('overview.status') }}</th><th class="numeric">CPU</th><th class="numeric">{{ t('overview.memoryRss') }}</th></tr></thead><tbody><tr v-for="process in top?.processes.slice(0, 6)" :key="process.pid + ':' + process.start_time_unix_seconds"><td><span class="process-icon"><Terminal :size="13" /></span><span class="process-name-stack"><strong>{{ process.name }}</strong><small v-if="process.command_hint" class="process-command-hint">{{ t('overview.entry', { hint: process.command_hint }) }}</small></span></td><td class="mono">{{ process.pid }}</td><td><span class="process-status">{{ process.status }}</span></td><td class="numeric mono">{{ percent(process.cpu_percent) }}</td><td class="numeric mono">{{ bytes(process.rss_bytes) }}</td></tr><tr v-if="!top?.processes.length"><td colspan="5" class="empty-state">{{ t('overview.waitProcesses') }}</td></tr></tbody></table></div></section>
        </template>
        <HistoryPanel v-else-if="tab === 'history' && !auditVisible && !botsVisible" @expired="clearSession" />
        <FileManager v-else-if="tab === 'files' && !auditVisible && !botsVisible" :csrf="csrf" />
        <AuditPanel v-else-if="auditVisible" @expired="clearSession" />
        <BotList v-else-if="botsVisible" :selected-id="selectedBot" @expired="clearSession" @navigate="showBots" />
        <ReviewPacks v-else-if="tab === 'review-packs' && !auditVisible && !botsVisible" :csrf="csrf" @expired="clearSession" />
        <section v-else class="panel processes-panel"><div class="process-toolbar"><form class="search-box" @submit.prevent="search"><Search :size="16" /><input v-model="processSearch" :placeholder="t('processes.searchPlaceholder')" :aria-label="t('processes.searchAria')" maxlength="128"><button type="submit">{{ t('common.search') }}</button></form><div class="process-refresh"><label class="refresh-toggle"><input type="checkbox" :checked="autoRefreshEnabled" :aria-label="t('processes.autoRefreshAria')" @change="setAutoRefresh(($event.target as HTMLInputElement).checked)">{{ t('processes.autoRefresh') }}</label><select :value="refreshIntervalMs" :aria-label="t('processes.intervalAria')" :disabled="!autoRefreshEnabled" @change="setRefreshInterval(Number(($event.target as HTMLSelectElement).value))"><option :value="2000">{{ t('processes.sec2') }}</option><option :value="5000">{{ t('processes.sec5') }}</option><option :value="10000">{{ t('processes.sec10') }}</option></select><span class="process-sort-hint">{{ t('processes.sortHint') }}</span></div></div><div v-if="list?.cache_truncated" class="notice compact"><CircleAlert :size="15" />{{ t('processes.truncated', { n: list.cached_count }) }}</div><div class="table-scroll"><table><thead><tr><th>{{ t('overview.process') }}</th><th>{{ t('processes.pidParent') }}</th><th>{{ t('overview.status') }}</th><th>{{ t('processes.userId') }}</th><th class="numeric sortable" :aria-sort="sort === 'cpu' ? (order === 'desc' ? 'descending' : 'ascending') : 'none'"><button class="column-sort" :class="{ active: sort === 'cpu' }" :aria-label="sort === 'cpu' && order === 'desc' ? t('processes.sortCpuAsc') : t('processes.sortCpuDesc')" @click="sortProcesses('cpu')">CPU<component :is="sort === 'cpu' ? (order === 'desc' ? ArrowDown : ArrowUp) : ArrowUpDown" :size="13" aria-hidden="true" /></button></th><th class="numeric sortable" :aria-sort="sort === 'memory' ? (order === 'desc' ? 'descending' : 'ascending') : 'none'"><button class="column-sort" :class="{ active: sort === 'memory' }" :aria-label="sort === 'memory' && order === 'desc' ? t('processes.sortMemAsc') : t('processes.sortMemDesc')" @click="sortProcesses('memory')">{{ t('overview.memoryRss') }}<component :is="sort === 'memory' ? (order === 'desc' ? ArrowDown : ArrowUp) : ArrowUpDown" :size="13" aria-hidden="true" /></button></th></tr></thead><tbody><template v-for="process in list?.processes" :key="processKey(process)">
              <tr :data-process-pid="process.pid"><td><button class="thread-toggle" :aria-label="expandedProcess === processKey(process) ? t('processes.collapseThreads') : t('processes.expandThreads')" :aria-expanded="expandedProcess === processKey(process)" :aria-controls="`process-threads-${process.pid}`" @click="toggleThreads(process)"><ChevronDown v-if="expandedProcess === processKey(process)" :size="15" /><ChevronRight v-else :size="15" /></button><span class="process-icon"><Terminal :size="13" /></span><span class="process-name-stack"><strong>{{ process.name }}</strong><small v-if="process.command_hint" class="process-command-hint">{{ t('overview.entry', { hint: process.command_hint }) }}</small></span></td><td class="mono">{{ process.pid }}<small class="parent-pid">{{ process.parent_pid ?? '—' }}</small></td><td><span class="process-status">{{ process.status }}</span></td><td class="mono">{{ process.user_id ?? '—' }}</td><td class="numeric mono">{{ percent(process.cpu_percent) }}</td><td class="numeric mono">{{ bytes(process.rss_bytes) }}</td></tr>
              <tr v-if="expandedProcess === processKey(process)" class="thread-detail-row"><td colspan="6"><ProcessThreads :process="process" :sampled-at="list?.sampled_at_unix_ms ?? 0" @expired="clearSession" /></td></tr>
            </template><tr v-if="!list?.processes.length"><td colspan="6" class="empty-state">{{ list ? t('processes.emptyMatch') : t('processes.loading') }}</td></tr></tbody></table></div><div class="table-footer"><span>{{ t('processes.footer', { n: list?.matched_count ?? '—' }) }}</span><div><button :aria-label="t('common.prevPage')" :disabled="offset === 0" @click="page(-1)"><ChevronLeft :size="16" /></button><span>{{ t('common.page', { n: Math.floor(offset / limit) + 1 }) }}</span><button :aria-label="t('common.nextPage')" :disabled="!list || offset + limit >= list.matched_count" @click="page(1)"><ChevronRight :size="16" /></button></div></div></section>
        <footer class="dashboard-footer"><span><span class="tiny-dot" :class="connection" />{{ system ? t('overview.systemSampled', { time: clock(system.sampled_at_unix_ms) }) : t('overview.waitSystem') }}</span><span>{{ t('overview.visibleSystem') }} · {{ top ? t('overview.processSampled', { time: clock(top.sampled_at_unix_ms) }) : t('overview.processPreparing') }}</span></footer>
      </main>
    </div>
  </div>
  <div v-if="updateStatus" class="update-modal-overlay" @click.self="updateStatus = null">
    <div class="update-modal">
      <div class="update-modal-header">
        <h3>{{ t('update.title') }}</h3>
        <button class="update-modal-close" @click="updateStatus = null">×</button>
      </div>
      <div class="update-modal-body">
        <div class="update-versions">
          <span>{{ t('update.current') }} <strong>{{ updateStatus.current_version }}</strong></span>
          <span>{{ t('update.latest') }} <strong>{{ updateStatus.latest_version }}</strong></span>
          <span v-if="updateStatus.update_available" class="update-badge">{{ t('update.available') }}</span>
          <span v-else class="update-badge current">{{ t('update.currentBadge') }}</span>
        </div>
        <pre class="update-instructions">{{ updateStatus.instructions }}</pre>
      </div>
      <div class="update-modal-footer">
        <button class="primary-button" @click="copyUpdateInstructions">{{ updateCopied ? t('common.copied') : t('update.copy') }}</button>
        <button class="text-button" @click="updateStatus = null">{{ t('common.close') }}</button>
      </div>
    </div>
  </div>
</template>

<style scoped>
@media(max-width:540px){.sidebar nav{flex-wrap:wrap;justify-content:flex-start;gap:4px}.sidebar nav button{flex:1 0 28%;justify-content:center;min-height:36px}}
</style>
