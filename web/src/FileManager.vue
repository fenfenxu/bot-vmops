<script setup lang="ts">
import { computed, defineAsyncComponent, nextTick, onMounted, ref } from 'vue'
import { ArrowLeft, ChevronRight, Download, File, FileText, Folder, FolderOpen, FolderPlus, Home, List, ListTree, LoaderCircle, Pencil, RefreshCw, Search, Trash2, Upload, X, Shield, Lock, Key } from '@lucide/vue'
import { useI18n } from 'vue-i18n'
import { currentLocale, localeTag } from './i18n'
import { api, ApiError } from './api'
import { bytes } from './metrics'
import FileTree from './FileTree.vue'
import FilePreview from './FilePreview.vue'
import { previewKind, sanitizedDocument, type FilePreviewKind } from './filePreview'
import { filePath, parentPath, toApiFilePath, defaultFilesRootId, FILE_DRAG_MIME, canDropInto, type FileEntry as Entry, type Directory } from './fileTypes'
const TextEditor = defineAsyncComponent(() => import('./TextEditor.vue'))
const props = defineProps<{ csrf: string }>()
const { t } = useI18n()
interface TextFile { path: string; content: string; revision: string }
type RootInfo = {
  id: string
  path: string
  label?: string
  mode: 'ro' | 'rw'
  purposes: ('files' | 'grok-agents')[]
  locked: boolean
  added_by: string
}
const directory = ref<Directory>(), path = ref(''), rootId = ref(''), filter = ref(''), error = ref(''), loading = ref(false), busy = ref(false), notice = ref('')
const picker = ref<HTMLInputElement>()
const dialog = ref<'mkdir' | 'newfile' | 'move' | 'delete' | 'request-auth' | 'request-revoke'>(), selected = ref<Entry>(), target = ref('')
const editor = ref<TextFile>(), content = ref(''), saved = ref('')
const activePreview = ref<{ path: string; kind: FilePreviewKind }>()
const rendered = ref(false)
const runtimeUrl = ref('')
const viewMode = ref<'tree' | 'list'>('list'), tree = ref<InstanceType<typeof FileTree>>()
const treeWidth = ref(320)
function startTreeResize(event: MouseEvent) {
  event.preventDefault()
  const startX = event.clientX, startWidth = treeWidth.value
  const move = (moveEvent: MouseEvent) => { treeWidth.value = Math.min(640, Math.max(220, startWidth + moveEvent.clientX - startX)) }
  const stop = () => { window.removeEventListener('mousemove', move); window.removeEventListener('mouseup', stop) }
  window.addEventListener('mousemove', move); window.addEventListener('mouseup', stop)
}
const selectedPath = ref(''), operationDirectory = ref('')
const context = ref<{ entry: Entry; path: string; x: number; y: number }>()
const contextMenu = ref<HTMLElement>()

// 授权目录相关
const activeTab = ref<'files' | 'roots'>('files')
const roots = ref<RootInfo[]>([])
const rootsLoading = ref(false)
const rootsError = ref('')
const requestPath = ref('')
const requestLabel = ref('')
const requestReason = ref('')
const requestMode = ref<'ro' | 'rw'>('ro')
const requestPurpose = ref<'files' | 'grok-agents'>('files')
const requestRootId = ref('')
const requestPrompt = ref('')
const requestCopied = ref(false)
const crumbs = computed(() => path.value.split('/').filter(Boolean))
const entries = computed(() => directory.value?.entries.filter(item => item.name.toLocaleLowerCase().includes(filter.value.toLocaleLowerCase())) || [])
const changed = computed(() => content.value !== saved.value)
let sequence = 0
const full = (name: string) => filePath(path.value, name)
const apiPath = (relative: string) => toApiFilePath(rootId.value, relative)
const headers = () => ({ 'X-CSRF-Token': props.csrf })
const message = (caught: unknown) => caught instanceof ApiError && caught.status === 409 ? t('files.changedConflict') : caught instanceof Error ? caught.message : t('files.opFailed')
function acceptDirectory(result: Directory) { if (result.root_id) rootId.value = result.root_id; directory.value = result; path.value = result.path; filter.value = '' }
async function browse(value = path.value) {
  const current = ++sequence
  loading.value = true; error.value = ''
  try { const result = await api<Directory>(`/api/files?path=${encodeURIComponent(apiPath(value))}`); if (current === sequence) acceptDirectory(result) }
  catch (caught) { if (current === sequence) error.value = message(caught) }
  finally { if (current === sequence) loading.value = false }
}
function openDialog(mode: typeof dialog.value, entry?: Entry, entryPath = entry ? full(entry.name) : '') {
  context.value = undefined; selected.value = entry; selectedPath.value = entryPath; operationDirectory.value = path.value
  dialog.value = mode; error.value = ''; target.value = mode === 'move' ? entryPath : ''
}
function openContext(entry: Entry, entryPath: string, event: MouseEvent) {
  context.value = { entry, path: entryPath, x: Math.max(8, Math.min(event.clientX, window.innerWidth - 200)), y: Math.max(8, Math.min(event.clientY, window.innerHeight - 180)) }
  void nextTick(() => contextMenu.value?.querySelector<HTMLElement>('button, a')?.focus())
}
async function edit(entry: Entry, entryPath = full(entry.name)) {
  context.value = undefined
  if (entry.blocked || busy.value || editor.value?.path === entryPath || activePreview.value?.path === entryPath) return
  if (changed.value && !window.confirm(t('files.discardOpen'))) return
  busy.value = true; error.value = ''
  try {
    const kind = previewKind(entryPath)
    if (kind !== 'text' && kind !== 'markdown' && kind !== 'html') {
      editor.value = undefined; content.value = ''; saved.value = ''; activePreview.value = { path: entryPath, kind }
    } else {
      const result = await api<TextFile>(`/api/files/text?path=${encodeURIComponent(apiPath(entryPath))}`)
      editor.value = result; activePreview.value = undefined; content.value = result.content; saved.value = content.value; rendered.value = false; runtimeUrl.value = ''
    }
    if (parentPath(entryPath) !== path.value) await browse(parentPath(entryPath))
  }
  catch (caught) { error.value = message(caught) }
  finally { busy.value = false }
}
async function toggleRendered() {
  if (!editor.value) return
  const html = previewKind(editor.value.path) === 'html'
  if (rendered.value) { rendered.value = false; runtimeUrl.value = ''; return }
  if (html) {
    if (changed.value) { error.value = t('files.saveBeforePreview'); return }
    busy.value = true; error.value = ''
    try {
      const result = await api<{ token: string }>('/api/files/preview-runtime', { method: 'POST', headers: headers(), body: JSON.stringify({ path: apiPath(editor.value.path) }) })
      const entry = encodeURIComponent(editor.value.path.split('/').at(-1) || '')
      runtimeUrl.value = `${window.location.origin}/__preview/${result.token}/${entry}`
      rendered.value = true
    } catch (caught) { error.value = message(caught) }
    finally { busy.value = false }
  } else rendered.value = true
}
function closeEditor() { if (!changed.value || window.confirm(t('files.discardClose'))) { editor.value = undefined; activePreview.value = undefined; content.value = ''; saved.value = ''; rendered.value = false; error.value = '' } }
async function save() {
  if (!editor.value || busy.value || !changed.value) return
  busy.value = true; error.value = ''
  try { const result = await api<TextFile>('/api/files/text', { method: 'PUT', headers: headers(), body: JSON.stringify({ path: apiPath(editor.value.path), revision: editor.value.revision, content: content.value }) }); editor.value = result; saved.value = result.content; notice.value = t('files.saved'); await tree.value?.refresh([parentPath(result.path)]); await browse() }
  catch (caught) { error.value = message(caught) }
  finally { busy.value = false }
}
async function sendFile(name: string, body: Blob, destination = path.value) {
  if (body.size > 64 * 1024 * 1024) throw new Error(t('files.uploadLimit'))
  const response = await fetch(`/api/files/upload?path=${encodeURIComponent(apiPath(filePath(destination, name)))}`, { method: 'POST', headers: headers(), body, credentials: 'same-origin', signal: AbortSignal.timeout(120000) })
  const result = await response.json()
  if (!response.ok) throw new ApiError(response.status, result.error?.message || t('files.uploadFailed'))
}
async function upload(event: Event) {
  const input = event.target as HTMLInputElement, file = input.files?.[0]
  if (!file) return
  busy.value = true; error.value = ''; notice.value = ''
  try { await sendFile(file.name, file); notice.value = t('files.uploaded', { name: file.name }); await browse() }
  catch (caught) { error.value = message(caught) }
  finally { busy.value = false; input.value = '' }
}
async function execute() {
  const mode = dialog.value, entry = selected.value
  busy.value = true; error.value = ''
  try {
    if (mode === 'newfile') await sendFile(target.value, new Blob([''], { type: 'text/plain' }), operationDirectory.value)
    else if (mode === 'mkdir') await api('/api/files/mkdir', { method: 'POST', headers: headers(), body: JSON.stringify({ path: apiPath(filePath(operationDirectory.value, target.value)) }) })
    else if (mode === 'move' && entry) await api('/api/files/move', { method: 'POST', headers: headers(), body: JSON.stringify({ path: apiPath(selectedPath.value), destination: apiPath(target.value), confirm: true }) })
    else if (mode === 'delete' && entry) await api('/api/files/delete', { method: 'POST', headers: headers(), body: JSON.stringify({ path: apiPath(selectedPath.value), confirm: true }) })
    if ((mode === 'move' || mode === 'delete') && editor.value && (editor.value.path === selectedPath.value || editor.value.path.startsWith(`${selectedPath.value}/`))) {
      if (mode === 'move') editor.value.path = target.value + editor.value.path.slice(selectedPath.value.length)
      else { editor.value = undefined; content.value = ''; saved.value = '' }
    }
    if ((mode === 'move' || mode === 'delete') && activePreview.value && (activePreview.value.path === selectedPath.value || activePreview.value.path.startsWith(`${selectedPath.value}/`))) {
      if (mode === 'move') activePreview.value.path = target.value + activePreview.value.path.slice(selectedPath.value.length)
      else activePreview.value = undefined
    }
    const refreshPaths = mode === 'move' ? [parentPath(selectedPath.value), parentPath(target.value)] : [mode === 'delete' ? parentPath(selectedPath.value) : operationDirectory.value]
    if ((mode === 'move' || mode === 'delete') && (path.value === selectedPath.value || path.value.startsWith(`${selectedPath.value}/`))) path.value = parentPath(selectedPath.value)
    dialog.value = undefined; notice.value = t('files.done'); await tree.value?.refresh(refreshPaths); await browse()
  } catch (caught) { error.value = message(caught) }
  finally { busy.value = false }
}
function date(value: number | null) { return value == null ? '—' : new Date(value).toLocaleString(localeTag(currentLocale()), { hour12: false }) }
async function dropMove(source: string, destinationDirectory: string) {
  if (busy.value) return
  const name = source.split('/').at(-1)!
  const destination = filePath(destinationDirectory, name)
  busy.value = true; error.value = ''; notice.value = ''
  try {
    await api('/api/files/move', { method: 'POST', headers: headers(), body: JSON.stringify({ path: apiPath(source), destination: apiPath(destination), confirm: true }) })
    if (editor.value && (editor.value.path === source || editor.value.path.startsWith(`${source}/`))) editor.value.path = destination + editor.value.path.slice(source.length)
    if (activePreview.value && (activePreview.value.path === source || activePreview.value.path.startsWith(`${source}/`))) activePreview.value.path = destination + activePreview.value.path.slice(source.length)
    notice.value = t('files.moved', { path: destination })
    await tree.value?.refresh([parentPath(source), destinationDirectory]); await browse()
  } catch (caught) { error.value = message(caught) }
  finally { busy.value = false }
}
const dragSource = ref(''), dropTarget = ref('')
function canDropHere(source: string, directory: string) { return canDropInto(source, directory) }
function rowDraggable(entry: Entry) { return !busy.value && !entry.blocked && !entry.name.includes('/') }
function rowDragstart(entry: Entry, event: DragEvent) {
  if (!rowDraggable(entry) || !event.dataTransfer) { event.preventDefault(); return }
  dragSource.value = full(entry.name)
  event.dataTransfer.setData(FILE_DRAG_MIME, dragSource.value)
  event.dataTransfer.setData('text/plain', dragSource.value)
  event.dataTransfer.effectAllowed = 'move'
}
function rowDragend() { dragSource.value = ''; dropTarget.value = '' }
function readDragSource(event: DragEvent) { return dragSource.value || event.dataTransfer?.getData(FILE_DRAG_MIME) || '' }
function entryDragover(entry: Entry, event: DragEvent) {
  if (entry.kind !== 'directory' || entry.blocked || !canDropHere(dragSource.value, full(entry.name))) return
  event.preventDefault(); dropTarget.value = full(entry.name)
  if (event.dataTransfer) event.dataTransfer.dropEffect = 'move'
}
function entryDragleave(entry: Entry) { if (dropTarget.value === full(entry.name)) dropTarget.value = '' }
function entryDrop(entry: Entry, event: DragEvent) {
  const source = readDragSource(event), destination = full(entry.name)
  rowDragend()
  if (entry.kind === 'directory' && !entry.blocked && canDropHere(source, destination)) { event.preventDefault(); void dropMove(source, destination) }
}
function crumbDragover(crumbPath: string, event: DragEvent) {
  if (!canDropHere(dragSource.value, crumbPath)) return
  event.preventDefault(); dropTarget.value = crumbPath
  if (event.dataTransfer) event.dataTransfer.dropEffect = 'move'
}
function crumbDrop(crumbPath: string, event: DragEvent) {
  const source = readDragSource(event)
  rowDragend()
  if (canDropHere(source, crumbPath)) { event.preventDefault(); void dropMove(source, crumbPath) }
}
onMounted(() => { browse(''); loadRoots() })

// 授权目录相关函数
async function loadRoots() {
  rootsLoading.value = true
  rootsError.value = ''
  try {
    const result = await api<RootInfo[] | { roots?: RootInfo[] }>('/api/roots')
    const list = Array.isArray(result) ? result : (result.roots ?? [])
    roots.value = list
    if (!rootId.value) rootId.value = defaultFilesRootId(list)
  } catch (caught) {
    rootsError.value = caught instanceof Error ? caught.message : t('files.rootsLoadFailed')
  } finally {
    rootsLoading.value = false
  }
}

function openRequestDialog(mode: 'request-auth' | 'request-revoke', root?: RootInfo) {
  dialog.value = mode
  requestPath.value = root?.path || ''
  requestLabel.value = root?.label || ''
  requestReason.value = ''
  requestMode.value = root?.mode || 'ro'
  requestPurpose.value = root?.purposes[0] || 'files'
  requestRootId.value = root?.id || ''
  requestPrompt.value = ''
  requestCopied.value = false
  error.value = ''
}

function generatePrompt() {
  const host = window.location.hostname || t('files.thisHost')
  const reason = requestReason.value.trim()
  if (dialog.value === 'request-revoke') {
    if (!requestRootId.value) { error.value = t('files.missingRootId'); return }
    const command = `sudo bot-vm-ops roots remove ${requestRootId.value}`
    requestPrompt.value = t('files.promptRevoke', {
      host,
      command,
      path: requestPath.value,
      reason: reason ? t('files.reasonLine', { reason }) : '',
    })
    error.value = ''
    return
  }
  const path = requestPath.value.trim()
  if (!path) { error.value = t('files.needPath'); return }
  if (!path.startsWith('/')) { error.value = t('files.needAbsolute'); return }
  const mode = requestMode.value
  const purpose = requestPurpose.value
  const label = requestLabel.value.trim()
  const labelArg = label ? ` --label "${label}"` : ''
  const command = `sudo bot-vm-ops roots add "${path}" --mode ${mode} --purpose ${purpose}${labelArg}`
  requestPrompt.value = t('files.promptAuth', {
    host,
    command,
    path,
    mode: mode === 'ro' ? t('files.modeRo') : t('files.modeRw'),
    purpose: purpose === 'files' ? t('files.purposeFiles') : t('files.purposeBots'),
    label: label ? t('files.labelLine', { label }) : '',
    reason: reason ? t('files.reasonLine', { reason }) : '',
  })
  error.value = ''
}

async function copyPrompt() {
  if (!requestPrompt.value) return
  try {
    await navigator.clipboard.writeText(requestPrompt.value)
    requestCopied.value = true
    setTimeout(() => { requestCopied.value = false }, 2000)
  } catch {
    // Fallback for older browsers
    const textarea = document.createElement('textarea')
    textarea.value = requestPrompt.value
    document.body.appendChild(textarea)
    textarea.select()
    document.execCommand('copy')
    document.body.removeChild(textarea)
    requestCopied.value = true
    setTimeout(() => { requestCopied.value = false }, 2000)
  }
}
</script>

<template>
  <section class="panel files-panel">
    <div class="files-root">
      <div class="files-tabs" role="tablist" :aria-label="t('files.tabsAria')">
        <button role="tab" :aria-selected="activeTab === 'files'" :class="{ active: activeTab === 'files' }" @click="activeTab = 'files'"><Folder :size="16" />{{ t('files.browseTab') }}</button>
        <button role="tab" :aria-selected="activeTab === 'roots'" :class="{ active: activeTab === 'roots' }" @click="activeTab = 'roots'"><Shield :size="16" />{{ t('files.rootsTab') }}</button>
      </div>
      <code>{{ directory?.root || t('files.waitingRoot') }}</code>
      <span class="files-limit">{{ t('files.transferLimit') }}</span>
    </div>
    <div v-if="activeTab === 'files'">
      <div class="file-viewbar"><div class="file-view-title"><FolderOpen :size="16" /><span>{{ t('files.workspace') }}</span></div><div class="file-view-switch" role="group" :aria-label="t('files.viewAria')"><button :aria-pressed="viewMode === 'tree'" :class="{ active: viewMode === 'tree' }" @click="viewMode = 'tree'"><ListTree :size="15" />{{ t('files.tree') }}</button><button :aria-pressed="viewMode === 'list'" :class="{ active: viewMode === 'list' }" @click="viewMode = 'list'"><List :size="15" />{{ t('files.list') }}</button></div></div>
    <div class="file-toolbar">
      <div class="file-breadcrumb"><button :aria-label="t('files.rootAria')" :disabled="busy" :class="{ 'drop-target': dragSource && dropTarget === '' && canDropHere(dragSource, '') }" @click="browse('')" @dragover="crumbDragover('', $event)" @dragleave="dropTarget = ''" @drop="crumbDrop('', $event)"><Home :size="16" /></button><span v-if="!crumbs.length" class="breadcrumb-root">{{ t('files.rootLabel') }}</span><template v-for="(part, index) in crumbs" :key="index"><ChevronRight :size="13" /><button :disabled="busy" :class="{ 'drop-target': dropTarget === crumbs.slice(0, index + 1).join('/') && dragSource }" @click="browse(crumbs.slice(0, index + 1).join('/'))" @dragover="crumbDragover(crumbs.slice(0, index + 1).join('/'), $event)" @dragleave="dropTarget = ''" @drop="crumbDrop(crumbs.slice(0, index + 1).join('/'), $event)">{{ part }}</button></template></div>
      <div class="file-tools"><button :title="t('files.up')" :aria-label="t('files.up')" :disabled="!path || busy" @click="browse(crumbs.slice(0, -1).join('/'))"><ArrowLeft :size="16" /></button><button :aria-label="t('files.refreshAria')" :disabled="busy || loading" @click="browse()"><RefreshCw :size="16" /></button><button :disabled="busy || !directory" @click="openDialog('mkdir')"><FolderPlus :size="16" />{{ t('files.mkdir') }}</button><button :disabled="busy || !directory" @click="openDialog('newfile')"><FileText :size="16" />{{ t('files.newFile') }}</button><button class="file-upload" :disabled="busy || !directory" @click="picker?.click()"><LoaderCircle v-if="busy" :size="16" class="spinning" /><Upload v-else :size="16" />{{ busy ? t('files.uploading') : t('files.upload') }}</button><input ref="picker" type="file" hidden @change="upload"></div>
    </div>
    <div v-if="error && !editor && !dialog" class="notice file-notice" role="alert">{{ error }}</div><div v-if="notice" class="file-success" role="status">{{ notice }}</div>
    <div class="files-workspace" :class="{ 'tree-layout': viewMode === 'tree' }">
      <FileTree v-show="viewMode === 'tree'" ref="tree" :directory="directory" :root-id="rootId" :active-file="editor?.path || activePreview?.path" :disabled="busy || loading" :style="{ width: `${treeWidth}px` }" @navigate="acceptDirectory" @open="edit" @context="openContext" @drop-move="dropMove" /><div v-show="viewMode === 'tree'" class="tree-resizer" role="separator" aria-orientation="vertical" :title="t('files.resizeTree')" @mousedown="startTreeResize" />
      <div v-show="viewMode === 'list'" class="file-list-view">
        <div class="file-search"><Search :size="15" /><input v-model="filter" :placeholder="t('files.searchPlaceholder')" :aria-label="t('files.searchAria')"></div>
        <div v-if="directory?.truncated" class="notice compact">{{ t('files.truncatedEntries', { n: directory.limit }) }}</div>
        <div class="table-scroll"><table class="files-table"><thead><tr><th>{{ t('files.name') }}</th><th>{{ t('files.size') }}</th><th>{{ t('files.modified') }}</th><th class="numeric">{{ t('files.actions') }}</th></tr></thead><tbody>
          <tr v-for="entry in entries" :key="entry.name" :draggable="rowDraggable(entry)" :class="{ 'drag-row': true, dragging: dragSource === full(entry.name), 'drop-target': dropTarget === full(entry.name) && entry.kind === 'directory' }" @dragstart="rowDragstart(entry, $event)" @dragend="rowDragend" @dragover="entryDragover(entry, $event)" @dragleave="entryDragleave(entry)" @drop="entryDrop(entry, $event)"><td><button class="file-name" :disabled="entry.blocked || busy || loading" @click="entry.kind === 'directory' ? browse(full(entry.name)) : edit(entry)"><Folder v-if="entry.kind === 'directory'" :size="18" class="folder-color" /><File v-else :size="17" /><strong>{{ entry.name }}</strong></button><span v-if="entry.blocked" class="file-blocked">{{ entry.kind === 'symlink' ? t('files.symlink') : t('files.protected') }}</span></td><td class="mono">{{ entry.kind === 'directory' ? '—' : bytes(entry.size_bytes) }}</td><td class="file-date">{{ date(entry.modified_at_unix_ms) }}</td><td><div class="file-actions"><a v-if="entry.kind === 'file' && !entry.blocked" :href="`/api/files/download?path=${encodeURIComponent(apiPath(full(entry.name)))}`" :download="entry.name" :aria-label="t('files.downloadAria', { name: entry.name })" :title="t('files.download')"><Download :size="15" /></a><button v-if="entry.kind === 'file'" :disabled="entry.blocked || busy" :aria-label="t('files.previewEditAria', { name: entry.name })" :title="t('files.previewEdit')" @click="edit(entry)"><FileText :size="15" /></button><button :disabled="entry.blocked || busy" :aria-label="t('files.moveRenameAria', { name: entry.name })" :title="t('files.moveRename')" @click="openDialog('move', entry)"><Pencil :size="15" /></button><button :disabled="entry.blocked || busy" :aria-label="t('files.deleteAria', { name: entry.name })" class="delete-action" :title="t('files.delete')" @click="openDialog('delete', entry)"><Trash2 :size="15" /></button></div></td></tr>
          <tr v-if="!entries.length"><td colspan="4" class="empty-state">{{ loading ? t('files.emptyLoading') : filter ? t('files.emptyFilter') : directory ? t('files.emptyDir') : t('files.emptyWait') }}</td></tr>
        </tbody></table></div><div class="file-footer">{{ t('files.entryCount', { n: entries.length }) }}<span>{{ t('files.footerHint') }}</span></div>
      </div>
      <div v-if="editor || activePreview" :class="viewMode === 'tree' ? 'inline-editor' : 'file-modal-backdrop'" @keydown.esc="closeEditor">
        <section :class="viewMode === 'tree' ? 'file-editor-pane' : 'file-editor-modal'" :role="viewMode === 'list' ? 'dialog' : 'region'" :aria-modal="viewMode === 'list' ? true : undefined" :aria-label="editor ? t('files.textEditor') : t('files.filePreview')" @keydown.ctrl.s.prevent="save" @keydown.meta.s.prevent="save">
          <button v-if="viewMode === 'list'" class="editor-modal-close" :aria-label="t('files.closeEsc')" :title="t('files.closeEsc')" :disabled="busy" @click="closeEditor"><X :size="17" /></button>
          <div class="file-editor-tabbar"><div class="file-editor-tab"><FileText :size="15" /><span :title="editor?.path || activePreview?.path">{{ (editor?.path || activePreview?.path || '').split('/').at(-1) }}</span><span v-if="changed" class="unsaved-dot" :aria-label="t('files.unsaved')" /></div><template v-if="editor && (previewKind(editor.path) === 'markdown' || previewKind(editor.path) === 'html')"><button class="render-toggle" :aria-pressed="rendered" :disabled="busy" @click="toggleRendered">{{ rendered ? t('files.viewSource') : previewKind(editor.path) === 'html' ? t('files.runPreview') : t('files.renderPreview') }}</button></template><span class="editor-format">{{ editor ? 'UTF-8' : t('files.preview') }}</span></div>
          <div class="file-editor-location"><span :title="editor?.path || activePreview?.path">{{ editor?.path || activePreview?.path }}</span><span>{{ editor ? changed ? t('files.unsavedChanges') : t('files.synced') : t('files.readOnlyPreview') }}</span></div>
          <div v-if="error" role="alert" class="file-dialog-error">{{ error }}</div>
          <TextEditor v-if="editor && (!rendered || (previewKind(editor.path) !== 'markdown' && previewKind(editor.path) !== 'html'))" :key="editor.path" v-model="content" />
          <iframe v-else-if="editor" :key="`${editor.path}:${rendered}`" class="rendered-text-preview" :src="previewKind(editor.path) === 'html' ? runtimeUrl : undefined" :srcdoc="previewKind(editor.path) === 'markdown' ? sanitizedDocument(content, true) : undefined" :title="t('files.renderTitle', { path: editor.path })" :sandbox="previewKind(editor.path) === 'html' ? 'allow-scripts' : ''" referrerpolicy="no-referrer" />
          <FilePreview v-else-if="activePreview" :key="activePreview.path" :path="activePreview.path" :root-id="rootId" :kind="activePreview.kind" />
          <div class="file-editor-footer"><span>{{ editor ? t('files.footerText') : activePreview?.kind === 'spreadsheet' ? t('files.footerSheet') : t('files.readOnlyPreview') }}</span><button v-if="editor" class="primary-button" :disabled="busy || !changed" @click="save">{{ busy ? t('files.saving') : t('files.saveChanges') }}</button></div>
        </section>
      </div>
      <div v-else-if="viewMode === 'tree'" class="editor-empty"><div class="editor-empty-icon"><FileText :size="30" :stroke-width="1.3" /></div><h2>{{ t('files.pickFile') }}</h2><p>{{ t('files.pickFileHint') }}</p><div class="editor-shortcuts"><span><ListTree :size="14" />{{ t('files.treeAlwaysVisible') }}</span><span><Pencil :size="14" />{{ t('files.contextHint') }}</span></div><small>{{ t('files.utf8Limit') }}</small></div>
    </div>
    <div v-if="viewMode === 'tree'" class="workspace-status"><span><span class="workspace-dot" />{{ editor?.path || activePreview?.path || t('files.treeView') }}</span><span>{{ changed ? t('files.unsaved') : activePreview ? t('files.preview') : t('files.ready') }}</span></div>
    </div>

    <!-- 授权目录视图 -->
    <div v-if="activeTab === 'roots'" class="roots-view">
      <div class="roots-header">
        <div class="roots-title"><Shield :size="17" /><span>{{ t('files.rootsManage') }}</span></div>
        <button class="primary-button" @click="openRequestDialog('request-auth')"><Key :size="15" />{{ t('files.requestAuth') }}</button>
      </div>
      <div v-if="rootsError" class="notice file-notice" role="alert">{{ rootsError }}</div>
      <div v-if="rootsLoading" class="roots-loading">{{ t('files.rootsLoading') }}</div>
      <div v-else-if="!roots.length" class="roots-empty">{{ t('files.rootsEmpty') }}</div>
      <div v-else class="roots-list">
        <div v-for="root in roots" :key="root.id" class="root-card" :class="{ locked: root.locked }">
          <div class="root-info">
            <div class="root-path"><Folder :size="16" /><code>{{ root.path }}</code><Lock v-if="root.locked" :size="14" class="lock-icon" /></div>
            <div class="root-meta">
              <span class="root-mode" :class="root.mode">{{ root.mode === 'ro' ? t('files.modeRo') : t('files.modeRw') }}</span>
              <span v-for="p in root.purposes" :key="p" class="root-purpose">{{ p === 'files' ? t('files.purposeFiles') : t('files.purposeBots') }}</span>
              <span v-if="root.added_by === 'builtin'" class="root-label">{{ t('files.builtin') }}</span>
              <span v-else-if="root.label" class="root-label">{{ root.label }}</span>
            </div>
          </div>
          <button v-if="!root.locked" class="secondary-button" @click="openRequestDialog('request-revoke', root)">{{ t('files.requestRevoke') }}</button>
        </div>
      </div>
      <div class="roots-hint">
        <p>{{ t('files.rootsHint1') }}</p>
        <p>{{ t('files.rootsHint2') }}</p>
      </div>
    </div>

    <!-- 申请授权/撤销对话框 -->
    <div v-if="dialog === 'request-auth' || dialog === 'request-revoke'" class="file-modal-backdrop">
      <section class="file-modal" role="dialog" aria-modal="true" :aria-label="dialog === 'request-auth' ? t('files.requestAuth') : t('files.requestRevoke')">
        <div class="file-modal-heading">
          <h2>{{ dialog === 'request-auth' ? t('files.requestAuthTitle') : t('files.requestRevokeTitle') }}</h2>
          <button :aria-label="t('files.close')" :disabled="busy" @click="dialog = undefined"><X :size="18" /></button>
        </div>
        <form @submit.prevent="generatePrompt">
          <template v-if="dialog === 'request-auth'">
            <label for="request-path">{{ t('files.dirPath') }}</label>
            <input id="request-path" v-model="requestPath" required placeholder="/absolute/path/to/directory" :disabled="busy">
            <label for="request-label">{{ t('files.displayName') }}</label>
            <input id="request-label" v-model="requestLabel" :placeholder="t('files.displayNamePh')" :disabled="busy">
            <label for="request-mode">{{ t('files.accessMode') }}</label>
            <select id="request-mode" v-model="requestMode" :disabled="busy">
              <option value="ro">{{ t('files.modeRo') }}</option>
              <option value="rw">{{ t('files.modeRw') }}</option>
            </select>
            <label for="request-purpose">{{ t('files.purpose') }}</label>
            <select id="request-purpose" v-model="requestPurpose" :disabled="busy">
              <option value="files">{{ t('files.purposeFiles') }}</option>
              <option value="grok-agents">{{ t('files.purposeBots') }}</option>
            </select>
            <label for="request-reason">{{ t('files.reasonOptional') }}</label>
            <input id="request-reason" v-model="requestReason" :placeholder="t('files.reasonPh')" :disabled="busy">
          </template>
          <template v-else>
            <p>{{ t('files.revokeWillGenerate') }}<strong>{{ requestPath }}</strong></p>
            <label for="request-revoke-reason">{{ t('files.revokeReason') }}</label>
            <input id="request-revoke-reason" v-model="requestReason" :placeholder="t('files.revokeReasonPh')" :disabled="busy">
          </template>
          <div v-if="error" role="alert" class="file-dialog-error">{{ error }}</div>
          <div class="file-modal-buttons">
            <button type="button" :disabled="busy" @click="dialog = undefined">{{ t('files.cancel') }}</button>
            <button type="submit" class="primary-button" :disabled="busy">{{ t('files.generatePrompt') }}</button>
          </div>
        </form>
        <div v-if="requestPrompt" class="prompt-result">
          <label>{{ t('files.promptLabel') }}</label>
          <pre>{{ requestPrompt }}</pre>
          <button class="primary-button" @click="copyPrompt">
            <span v-if="requestCopied">{{ t('files.copied') }}</span>
            <span v-else>{{ t('files.copyPrompt') }}</span>
          </button>
        </div>
      </section>
    </div>
  </section>
  <div v-if="context" class="file-context-backdrop" @click="context = undefined" @contextmenu.prevent="context = undefined" @keydown.esc="context = undefined">
    <div ref="contextMenu" class="file-context-menu" role="group" :aria-label="t('files.fileOps')" :style="{ left: `${context.x}px`, top: `${context.y}px` }" @click.stop><strong>{{ context.entry.name }}</strong><button v-if="context.entry.kind === 'file'" @click="edit(context.entry, context.path)"><FileText :size="14" />{{ t('files.openFile') }}</button><a v-if="context.entry.kind === 'file'" :href="`/api/files/download?path=${encodeURIComponent(apiPath(context.path))}`" :download="context.entry.name" @click="context = undefined"><Download :size="14" />{{ t('files.download') }}</a><button @click="openDialog('move', context.entry, context.path)"><Pencil :size="14" />{{ t('files.moveRename') }}</button><button class="context-delete" @click="openDialog('delete', context.entry, context.path)"><Trash2 :size="14" />{{ t('files.delete') }}</button></div>
  </div>
  <div v-if="dialog" class="file-modal-backdrop"><section class="file-modal" role="dialog" aria-modal="true" :aria-label="dialog === 'delete' ? t('files.confirmDelete') : dialog === 'move' ? t('files.moveOrRename') : dialog === 'newfile' ? t('files.newFile') : t('files.mkdir')"><div class="file-modal-heading"><h2>{{ dialog === 'delete' ? t('files.confirmDelete') : dialog === 'move' ? t('files.moveOrRename') : dialog === 'newfile' ? t('files.newFile') : t('files.mkdir') }}</h2><button :aria-label="t('files.closeDialog')" :disabled="busy" @click="dialog = undefined"><X :size="18" /></button></div><form @submit.prevent="execute"><p v-if="dialog === 'delete'">{{ t('files.deleteBody', { path: selectedPath }) }}</p><template v-else><label for="file-target">{{ dialog === 'move' ? t('files.targetPath') : t('files.nameLabel') }}</label><input id="file-target" v-model="target" autofocus required :maxlength="dialog === 'move' ? 2048 : 255" :disabled="busy" :placeholder="dialog === 'move' ? t('files.movePh') : t('files.namePh')"><p class="file-hint">{{ dialog === 'move' ? t('files.moveHint') : t('files.createInto', { path: operationDirectory || t('files.rootLabel') }) }}</p></template><div v-if="error" role="alert" class="file-dialog-error">{{ error }}</div><div class="file-modal-buttons"><button type="button" :disabled="busy" @click="dialog = undefined">{{ t('files.cancel') }}</button><button type="submit" :class="dialog === 'delete' ? 'danger-button' : 'primary-button'" :disabled="busy">{{ busy ? t('files.uploading') : dialog === 'delete' ? t('files.confirmDeleteBtn') : t('files.confirm') }}</button></div></form></section></div>
</template>

<style scoped>

/* 授权目录样式 */
.files-tabs{display:flex;gap:8px;align-items:center}
.files-tabs button{display:flex;align-items:center;gap:6px;padding:8px 14px;border-radius:6px;font-size:11px;color:#617b76}
.files-tabs button.active{background:#087f70;color:white}
.files-tabs button:hover:not(.active){background:#eef5f1}
.roots-view{padding:0 22px 22px}
.roots-header{display:flex;align-items:center;justify-content:space-between;gap:14px;padding:18px 0;border-bottom:1px solid #edf1f3}
.roots-title{display:flex;align-items:center;gap:8px;font-size:13px;font-weight:500;color:#3b5d55}
.roots-loading,.roots-empty{padding:40px 22px;text-align:center;color:#8a9b9e;font-size:12px}
.roots-list{padding:0}
.root-card{display:flex;align-items:center;justify-content:space-between;gap:16px;padding:16px 0;border-bottom:1px solid #f0f4f3}
.root-card.locked{opacity:0.7}
.root-info{flex:1;min-width:0}
.root-path{display:flex;align-items:center;gap:8px;font-size:12px;color:#34514b}
.root-path code{background:#f0f6f3;padding:4px 8px;border-radius:4px;font-size:11px;max-width:400px;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}
.lock-icon{color:#8a9b9e;margin-left:4px}
.root-meta{display:flex;align-items:center;gap:12px;margin-top:8px;font-size:10px}
.root-mode{padding:3px 8px;border-radius:4px;background:#f0f6f3;color:#087f70}
.root-mode.rw{background:#fff3e6;color:#b8720f}
.root-purpose{color:#8a9b9e}
.root-label{color:#617b76}
.secondary-button{padding:8px 14px;border:1px solid #dfe9e5;border-radius:6px;font-size:11px;color:#607b6f;background:white}
.secondary-button:hover{background:#f0f6f3;border-color:#c8dcd2}
.roots-hint{margin-top:24px;padding:16px;background:#f7faf8;border-radius:8px;font-size:11px;color:#789c89;line-height:1.8}
.roots-hint p{margin:0}
.roots-hint p + p{margin-top:8px}
.prompt-result{margin-top:20px}
.prompt-result label{display:block;color:#7b8d98;font-size:11px;margin-bottom:9px}
.prompt-result pre{background:#f0f6f3;padding:14px;border-radius:6px;font-size:11px;color:#34514b;overflow-x:auto;white-space:pre-wrap;word-break:break-all;margin-bottom:12px}
.prompt-result button{width:100%}

.files-root{display:flex;align-items:center;gap:9px;padding:16px 22px;background:#f9fbfb;border-bottom:1px solid #edf1f3;color:#81939c;font-size:11px}.files-root code{color:#3b5d55;overflow-wrap:anywhere}.files-limit{margin-left:auto;white-space:nowrap;font-size:10px;color:#96a4ab}.file-toolbar{display:flex;align-items:center;justify-content:space-between;gap:18px;padding:18px 22px;border-bottom:1px solid #edf1f3}.file-breadcrumb{display:flex;align-items:center;gap:6px;flex-wrap:wrap;color:#7b8f98;min-width:0}.file-breadcrumb button{display:flex;align-items:center;padding:4px;overflow-wrap:anywhere}.file-tools{display:flex;align-items:center;gap:8px;flex-shrink:0}.file-tools button{display:flex;align-items:center;gap:6px;padding:8px 10px;border:1px solid #e1e9e8;border-radius:6px;font-size:11px}.file-tools .file-upload{background:#087f70;color:white;border-color:#087f70}.file-search{display:flex;gap:8px;align-items:center;margin:15px 22px;width:270px;max-width:calc(100% - 44px);color:#a4b2b8}.file-search input{border:0;background:transparent;outline:none;min-width:0;width:100%;font-size:11px;color:#49626d}.file-name{display:inline-flex;align-items:center;gap:10px;max-width:100%;text-align:left}.file-name strong{overflow-wrap:anywhere;font-weight:500}.file-name svg{flex-shrink:0;color:#91a5b2}.file-name .folder-color{color:#cbab60}.files-table td:first-child{min-width:220px}.file-blocked{font-size:9px;color:#a6adb1;margin-left:9px;white-space:nowrap}.file-date{font-size:11px;color:#91a0aa;white-space:nowrap}.file-actions{display:flex;justify-content:flex-end;gap:13px;color:#899da8}.file-actions a,.file-actions button{display:flex;align-items:center}.file-actions button:hover{color:#087f70}.file-actions .delete-action:hover{color:#bc655f}.file-footer{display:flex;justify-content:space-between;gap:15px;padding:17px 22px;border-top:1px solid #edf1f3;font-size:10px;color:#97a5ad}.file-success{padding:10px 22px;color:#168873;font-size:11px}
.files-table tr[draggable=true]{cursor:grab}
.files-table tr.dragging{opacity:.45}
.files-table tr.drop-target td{background:#dff0e9;box-shadow:inset 0 2px 0 #2f8d78,inset 0 -2px 0 #2f8d78}
.file-breadcrumb button.drop-target{outline:2px solid #2f8d78;outline-offset:-1px;border-radius:4px;background:#dff0e9}.file-notice{margin:15px 22px}.file-modal-backdrop{position:fixed;inset:0;background:#153a3c55;z-index:40;display:flex;align-items:center;justify-content:center;padding:20px;backdrop-filter:blur(3px)}.file-modal{width:460px;max-width:100%;border-radius:12px;background:white;padding:25px;box-shadow:0 20px 80px #14313630}.file-modal-heading{display:flex;align-items:flex-start;justify-content:space-between;gap:14px;margin-bottom:20px}.file-modal-heading h2{font-size:15px;display:flex;align-items:center;gap:8px;overflow-wrap:anywhere}.file-modal-heading small{display:block;margin-top:5px;color:#8d9da5;font-size:10px}.file-modal label{display:block;color:#7b8d98;font-size:11px;margin-bottom:9px}.file-modal input{width:100%;border:1px solid #dfe9e6;border-radius:6px;padding:11px 12px;outline-color:#8fcabb;color:#34514b}.file-modal p{font-size:12px;color:#788d95;line-height:1.9}.file-modal .file-hint{font-size:10px;margin-top:10px}.file-modal-buttons{display:flex;justify-content:flex-end;align-items:center;gap:14px;margin-top:25px}.file-modal-buttons .primary-button,.danger-button{width:auto;margin:0;padding:9px 20px;border-radius:6px;font-size:12px}.danger-button{background:#b6655e;color:white}.file-dialog-error{color:#b5635d;font-size:11px;padding:10px 0;line-height:1.8}.file-editor-modal{position:relative;display:flex;flex-direction:column;background:white;width:960px;height:min(780px,90vh);max-width:100%;border-radius:12px;overflow:hidden;box-shadow:0 20px 80px #14313630}.editor-modal-close{position:absolute;top:11px;right:13px;z-index:2;display:flex;align-items:center;justify-content:center;width:30px;height:30px;border-radius:7px;color:#8a9b9a;background:#f4f8f7;border:1px solid #e3ece9}.editor-modal-close:hover{background:#e7f0ec;color:#276d5d}.file-editor-modal .file-modal-heading{padding:20px 23px;margin:0;border-bottom:1px solid #e6eeec}.file-editor-modal .file-dialog-error{padding:10px 23px;background:#fff7f5}.file-editor-code{min-height:0;flex:1;overflow:hidden}.file-editor-footer{display:flex;align-items:center;justify-content:space-between;padding:14px 23px;border-top:1px solid #e6eeec;color:#94a4ab;font-size:10px}.file-editor-footer button{width:auto;margin:0;padding:9px 20px;font-size:12px}.spinning{animation:file-spin 1s linear infinite}@keyframes file-spin{to{transform:rotate(360deg)}}
@media(max-width:1100px){.file-toolbar{align-items:flex-start;flex-direction:column}.file-tools{flex-wrap:wrap}.files-limit{display:none}}@media(max-width:540px){.files-root{padding:14px 15px;flex-wrap:wrap}.files-root code{flex-basis:100%;padding-left:26px;font-size:10px}.file-toolbar{padding:14px 15px}.file-tools{gap:6px}.file-tools button{font-size:10px;padding:8px}.file-search{margin-left:15px}.file-footer{padding:14px 15px;flex-direction:column;gap:4px}.file-modal-backdrop{padding:12px}.file-editor-modal{height:92vh;height:min(92dvh,calc(100svh - 24px));max-height:calc(100svh - 24px)}.file-editor-footer{padding:12px}.file-modal{padding:22px}}
.files-panel{min-width:0}.file-viewbar{display:flex;align-items:center;justify-content:space-between;gap:14px;padding:14px 22px 0}.file-view-title{display:flex;align-items:center;gap:8px;font-size:11px;color:#617b76}.file-view-switch{display:flex;gap:3px;background:#f1f5f5;border:1px solid #e5ecea;border-radius:7px;padding:3px}.file-view-switch button{display:flex;align-items:center;gap:6px;font-size:11px;padding:6px 11px;border-radius:4px;color:#8a9b9e}.file-view-switch button.active{background:white;color:#1e806d;box-shadow:0 1px 4px #254f4210}.file-toolbar{padding-top:14px;padding-bottom:14px}.breadcrumb-root{font-size:11px;color:#889b9e}.files-workspace{min-width:0}.tree-layout{display:flex;height:clamp(560px,86vh,1500px)}.tree-resizer{width:7px;flex-shrink:0;cursor:col-resize;background:#edf2f3;border-left:1px solid #e5ebee}.tree-resizer:hover{background:#dbe6e4}.file-list-view{min-width:0;width:100%}.inline-editor{flex:1;min-width:0;height:100%}.file-editor-pane{height:100%;display:flex;flex-direction:column;min-width:0;background:white}.file-editor-tabbar{display:flex;align-items:center;height:41px;flex-shrink:0;background:#f7f9fa;border-bottom:1px solid #e6eeec;min-width:0}.file-editor-tab{display:flex;align-items:center;gap:9px;min-width:0;max-width:75%;height:100%;padding:0 12px 0 17px;border-top:2px solid #358f7b;border-right:1px solid #e6eeec;background:white;color:#4a6e64;font-size:11px}.file-editor-tab>span:first-of-type{overflow:hidden;text-overflow:ellipsis;white-space:nowrap}.file-editor-tab svg{flex-shrink:0}.file-editor-tab button{display:flex;padding:3px;color:#8da39a;border-radius:3px}.file-editor-tab button:hover{background:#eff5f1}.unsaved-dot{width:6px;height:6px;border-radius:50%;background:#6e9a87;flex-shrink:0}.editor-format{margin-left:auto;padding:0 16px;font-size:9px;letter-spacing:.5px;color:#9aaba8;white-space:nowrap}.editor-tree-switch{display:flex;align-items:center;gap:5px;margin-left:12px;font-size:10px;color:#3b8876;white-space:nowrap}.file-editor-location{display:flex;align-items:center;justify-content:space-between;padding:11px 18px;gap:15px;font-size:10px;border-bottom:1px solid #eff3f2;color:#98a7a8}.file-editor-location>span:first-child{overflow:hidden;text-overflow:ellipsis;white-space:nowrap;color:#6c8980}.file-editor-location>span:last-child{white-space:nowrap;font-size:9px}.file-editor-pane .file-dialog-error{padding:10px 18px;background:#fff7f5}.editor-empty{display:flex;flex:1;flex-direction:column;align-items:center;justify-content:center;padding:32px;text-align:center;min-width:0;background:radial-gradient(ellipse at 50% 45%,#f7faf8,white 65%)}.editor-empty-icon{display:flex;align-items:center;justify-content:center;width:69px;height:69px;border:1px solid #dfebe5;background:#f0f6f3;border-radius:18px;color:#82aa9a;margin-bottom:23px}.editor-empty h2{font-size:16px;font-weight:500;color:#52756a}.editor-empty p{font-size:11px;color:#9aaca5;margin-top:10px;line-height:1.8}.editor-shortcuts{display:flex;flex-direction:column;gap:13px;margin:28px 0;color:#8eaaa0;font-size:10px}.editor-shortcuts span{display:flex;align-items:center;gap:9px}.editor-empty>small{font-size:9px;color:#b0bdb7}.workspace-status{display:flex;align-items:center;justify-content:space-between;gap:20px;padding:9px 17px;background:#f3f8f5;border-top:1px solid #e1ece5;color:#789c89;font-size:9px}.workspace-status>span:first-child{display:flex;align-items:center;gap:7px;min-width:0;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}.workspace-status>span:last-child{white-space:nowrap}.workspace-dot{width:5px;height:5px;background:#6fa48a;border-radius:50%;flex-shrink:0}.file-context-backdrop{position:fixed;inset:0;z-index:45}.file-context-menu{position:absolute;width:190px;background:white;padding:5px;border:1px solid #dfe9e5;border-radius:7px;box-shadow:0 6px 28px #1c493620}.file-context-menu>strong{display:block;font-size:10px;font-weight:500;color:#94a49d;overflow:hidden;text-overflow:ellipsis;white-space:nowrap;padding:7px 9px;border-bottom:1px solid #edf2ef;margin-bottom:3px}.file-context-menu button,.file-context-menu a{display:flex;align-items:center;gap:9px;width:100%;padding:9px;border-radius:4px;color:#607b6f;font-size:11px;text-align:left}.file-context-menu button:hover,.file-context-menu a:hover{background:#eef5f1}.file-context-menu .context-delete{color:#b16d63}
@media(max-width:700px){.tree-layout{flex-direction:column;height:auto}.tree-resizer{display:none}.inline-editor{flex:none;height:480px}.editor-empty{padding:35px 18px;min-height:280px}.file-viewbar{padding:13px 15px 0}.file-view-switch button{padding:6px 8px;font-size:10px}.file-view-title{font-size:10px}.file-editor-location{padding:10px 12px}.file-editor-location>span:last-child{display:none}.file-editor-tab{padding-left:12px}.editor-format{padding:0 10px}.editor-tree-switch{font-size:9px;margin-left:8px;gap:3px}.file-editor-footer>span{font-size:9px;max-width:150px;line-height:1.7}.file-editor-footer button{white-space:nowrap;padding:9px 13px}.file-tools button{white-space:nowrap}}
.render-toggle{margin-left:auto;padding:6px 10px;border:1px solid #dbe8e2;border-radius:5px;color:#277761;font-size:10px;white-space:nowrap}.render-toggle:hover{background:#edf6f1}.rendered-text-preview{flex:1;width:100%;min-height:0;border:0;background:white}
</style>
