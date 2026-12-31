<script setup lang="ts">
import { computed, nextTick, onBeforeUnmount, reactive, ref, watch } from 'vue'
import { useI18n } from 'vue-i18n'
import { ChevronRight, ChevronsDownUp, File, Folder, FolderOpen, LoaderCircle, MoreHorizontal, RefreshCw } from '@lucide/vue'
import { api } from './api'
import { filePath, parentPath, toApiFilePath, FILE_DRAG_MIME, canDropInto, type Directory, type FileEntry } from './fileTypes'

const props = defineProps<{ directory?: Directory; activeFile?: string; disabled: boolean; rootId: string }>()
const emit = defineEmits<{
  navigate: [directory: Directory]
  open: [entry: FileEntry, path: string]
  context: [entry: FileEntry, path: string, event: MouseEvent]
  dropMove: [source: string, destinationDirectory: string]
}>()
const { t } = useI18n()
const cache = reactive(new Map<string, Directory>())
const expanded = reactive(new Set<string>(['']))
const pending = reactive(new Set<string>())
const errors = reactive(new Map<string, string>())
const requests = new Map<string, AbortController>()
const focused = ref(''), tree = ref<HTMLElement>()
const MAX_DIRECTORIES = 32, MAX_ENTRIES = 8000
let revealSequence = 0
interface Row { entry: FileEntry; path: string; depth: number; position: number; siblings: number }
const rows = computed(() => {
  const result: Row[] = []
  function append(path: string, depth: number) {
    const entries = cache.get(path)?.entries || []
    entries.forEach((entry, index) => {
      const full = filePath(path, entry.name)
      result.push({ entry, path: full, depth, position: index + 1, siblings: entries.length })
      if (entry.kind === 'directory' && expanded.has(full)) append(full, depth + 1)
    })
  }
  append('', 0)
  return result
})
const rootName = computed(() => props.directory?.root.split('/').filter(Boolean).at(-1) || t('fileTree.workingDir'))
const tabbable = computed(() => rows.value.some(row => row.path === focused.value) ? focused.value : rows.value[0]?.path)

function remove(path: string) {
  for (const key of new Set([...cache.keys(), ...expanded, ...errors.keys(), ...pending])) {
    if (key === path || key.startsWith(`${path}/`)) {
      cache.delete(key); expanded.delete(key); errors.delete(key)
      requests.get(key)?.abort(); requests.delete(key); pending.delete(key)
    }
  }
}
function remember(directory: Directory) {
  for (const key of cache.keys()) {
    if (parentPath(key) === directory.path && key !== '' && !directory.entries.some(entry => entry.kind === 'directory' && !entry.blocked && filePath(directory.path, entry.name) === key)) remove(key)
  }
  const count = [...cache].reduce((total, [key, value]) => total + (key === directory.path ? 0 : value.entries.length), 0)
  if ((!cache.has(directory.path) && cache.size >= MAX_DIRECTORIES) || count + directory.entries.length > MAX_ENTRIES) {
    throw new Error(t('fileTree.expandLimit'))
  }
  cache.set(directory.path, directory)
}
async function load(path: string, force = false): Promise<Directory | undefined> {
  if (!force && cache.has(path)) return cache.get(path)
  if (pending.has(path)) return
  if (pending.size >= 4) { errors.set(path, t('fileTree.busyElsewhere')); return }
  const controller = new AbortController()
  requests.set(path, controller); pending.add(path); errors.delete(path)
  try {
    const directory = await api<Directory>(`/api/files?path=${encodeURIComponent(toApiFilePath(props.rootId, path))}`, { signal: AbortSignal.any([controller.signal, AbortSignal.timeout(5000)]) })
    if (requests.get(path) !== controller) return
    remember(directory)
    return directory
  } catch (caught) {
    if (!controller.signal.aborted) errors.set(path, caught instanceof Error ? caught.message : t('fileTree.readFailed'))
  } finally {
    if (requests.get(path) === controller) { requests.delete(path); pending.delete(path) }
  }
}
async function reveal(path: string) {
  const sequence = ++revealSequence
  const parts = path.split('/').filter(Boolean)
  for (let i = 0; i <= parts.length; i++) {
    if (sequence !== revealSequence) return
    const ancestor = parts.slice(0, i).join('/')
    expanded.add(ancestor)
    if (ancestor !== path && !await load(ancestor)) return
  }
}
watch(() => props.directory, directory => {
  if (!directory) return
  try { remember(directory) } catch (caught) { errors.set(directory.path, (caught as Error).message) }
  void reveal(directory.path)
}, { immediate: true })

async function toggle(row: Row) {
  if (props.disabled || row.entry.blocked) return
  focused.value = row.path
  if (row.entry.kind !== 'directory') { emit('open', row.entry, row.path); return }
  if (expanded.has(row.path)) { revealSequence++; remove(row.path); return }
  expanded.add(row.path)
  const directory = await load(row.path)
  if (directory && focused.value === row.path && expanded.has(row.path)) emit('navigate', directory)
}
async function refresh(paths: string[]) {
  for (const path of new Set(paths)) {
    if (expanded.has(path)) await load(path, true)
  }
}
function collapse() {
  revealSequence++
  for (const row of rows.value.filter(row => row.depth === 0 && row.entry.kind === 'directory')) remove(row.path)
}
async function focus(path?: string) {
  if (!path) return
  focused.value = path
  await nextTick()
  const target = [...(tree.value?.querySelectorAll<HTMLElement>('[role=treeitem]') || [])].find(item => item.dataset.path === path)
  target?.focus()
}
async function keydown(event: KeyboardEvent, row: Row) {
  const index = rows.value.findIndex(item => item.path === row.path)
  if (!['ArrowDown', 'ArrowUp', 'ArrowRight', 'ArrowLeft', 'Home', 'End'].includes(event.key)) return
  event.preventDefault()
  if (event.key === 'ArrowDown') await focus(rows.value[index + 1]?.path)
  else if (event.key === 'ArrowUp') await focus(rows.value[index - 1]?.path)
  else if (event.key === 'Home') await focus(rows.value[0]?.path)
  else if (event.key === 'End') await focus(rows.value.at(-1)?.path)
  else if (event.key === 'ArrowLeft') {
    if (expanded.has(row.path)) remove(row.path)
    else await focus(parentPath(row.path))
  } else if (row.entry.kind === 'directory' && !row.entry.blocked) {
    if (!expanded.has(row.path)) await toggle(row)
    else await focus(rows.value[index + 1]?.depth === row.depth + 1 ? rows.value[index + 1]?.path : undefined)
  }
}
onBeforeUnmount(() => { for (const request of requests.values()) request.abort(); clearHoverTimer() })
defineExpose({ refresh })

const draggingPath = ref(''), dropTarget = ref('')
let hoverTimer: ReturnType<typeof setTimeout> | undefined

function clearHoverTimer() { if (hoverTimer !== undefined) { clearTimeout(hoverTimer); hoverTimer = undefined } }
function draggable(row: Row) { return !props.disabled && !row.entry.blocked && !row.entry.name.includes('/') }
function canDrop(source: string, directory: string) { return canDropInto(source, directory) }
function dragstart(row: Row, event: DragEvent) {
  if (!draggable(row) || !event.dataTransfer) { event.preventDefault(); return }
  draggingPath.value = row.path
  event.dataTransfer.setData(FILE_DRAG_MIME, row.path)
  event.dataTransfer.setData('text/plain', row.path)
  event.dataTransfer.effectAllowed = 'move'
}
function dragend() { draggingPath.value = ''; dropTarget.value = ''; clearHoverTimer() }
function dragover(row: Row, event: DragEvent) {
  if (!draggingPath.value || row.entry.kind !== 'directory' || row.entry.blocked || !canDrop(draggingPath.value, row.path)) return
  event.preventDefault()
  if (event.dataTransfer) event.dataTransfer.dropEffect = 'move'
  if (dropTarget.value !== row.path) { dropTarget.value = row.path; clearHoverTimer() }
  if (hoverTimer === undefined && !expanded.has(row.path)) {
    hoverTimer = setTimeout(() => { hoverTimer = undefined; if (dropTarget.value === row.path && !expanded.has(row.path)) void toggle(row) }, 700)
  }
}
function dragleave(row: Row) { if (dropTarget.value === row.path) { dropTarget.value = ''; clearHoverTimer() } }
function drop(row: Row, event: DragEvent) {
  const source = draggingPath.value || event.dataTransfer?.getData(FILE_DRAG_MIME) || ''
  dragend()
  if (!row.entry.blocked && row.entry.kind === 'directory' && canDrop(source, row.path)) { event.preventDefault(); emit('dropMove', source, row.path) }
}
function rootDragover(event: DragEvent) {
  if (!draggingPath.value || !canDrop(draggingPath.value, '')) return
  event.preventDefault(); dropTarget.value = ''
  if (event.dataTransfer) event.dataTransfer.dropEffect = 'move'
}
function rootDrop(event: DragEvent) {
  const source = draggingPath.value || event.dataTransfer?.getData(FILE_DRAG_MIME) || ''
  dragend()
  if (canDrop(source, '')) { event.preventDefault(); emit('dropMove', source, '') }
}
</script>

<template>
  <aside class="file-tree">
    <div class="tree-heading"><span>{{ t('fileTree.explorer') }}</span><button :aria-label="t('fileTree.collapseAll')" :title="t('fileTree.collapseAll')" :disabled="disabled" @click="collapse"><ChevronsDownUp :size="15" /></button></div>
    <button class="tree-root" :class="{ 'drop-target': dropTarget === '' && draggingPath }" :disabled="disabled" @click="cache.has('') && emit('navigate', cache.get('')!)" @dragover="rootDragover" @drop="rootDrop"><ChevronRight :size="13" class="expanded" /><FolderOpen :size="16" /><strong>{{ rootName }}</strong></button>
    <div ref="tree" class="tree-scroll" role="tree" :aria-label="t('fileTree.treeAria')" :aria-busy="pending.size > 0">
      <div v-for="row in rows" :key="row.path" class="tree-node">
        <div class="tree-row" :class="{ selected: (activeFile || directory?.path) === row.path, blocked: row.entry.blocked, dragging: draggingPath === row.path, 'drop-target': dropTarget === row.path }" :style="{ paddingLeft: `${12 + row.depth * 16}px` }" :draggable="draggable(row)" @dragstart="dragstart(row, $event)" @dragend="dragend" @dragover="dragover(row, $event)" @dragleave="dragleave(row)" @drop="drop(row, $event)">
          <button role="treeitem" :data-path="row.path" :aria-label="row.entry.name" :aria-level="row.depth + 1" :aria-posinset="row.position" :aria-setsize="row.siblings" :aria-selected="(activeFile || directory?.path) === row.path" :aria-expanded="row.entry.kind === 'directory' && !row.entry.blocked ? expanded.has(row.path) : undefined" :aria-disabled="row.entry.blocked || disabled" :tabindex="tabbable === row.path ? 0 : -1" class="tree-name" :title="row.path" @focus="focused = row.path" @click="toggle(row)" @keydown="keydown($event, row)" @contextmenu.prevent="!row.entry.blocked && !disabled && emit('context', row.entry, row.path, $event)">
            <LoaderCircle v-if="pending.has(row.path)" :size="13" class="tree-chevron spinning" /><ChevronRight v-else-if="row.entry.kind === 'directory'" :size="13" class="tree-chevron" :class="{ expanded: expanded.has(row.path) }" /><span v-else class="tree-chevron" />
            <FolderOpen v-if="row.entry.kind === 'directory' && expanded.has(row.path)" :size="16" class="folder-icon" /><Folder v-else-if="row.entry.kind === 'directory'" :size="16" class="folder-icon" /><File v-else :size="15" class="file-icon" />
            <span class="tree-label">{{ row.entry.name }}</span><small v-if="row.entry.blocked">{{ row.entry.kind === 'symlink' ? t('fileTree.symlink') : t('fileTree.protected') }}</small>
          </button>
          <button v-if="!row.entry.blocked" class="tree-more" :aria-label="t('fileTree.fileOps', { name: row.entry.name })" :disabled="disabled" :title="t('files.fileOps')" @click="emit('context', row.entry, row.path, $event)"><MoreHorizontal :size="15" /></button>
        </div>
        <div v-if="expanded.has(row.path) && errors.has(row.path)" class="tree-message tree-error" :style="{ paddingLeft: `${32 + row.depth * 16}px` }" role="alert">{{ errors.get(row.path) }}<button :disabled="disabled" :aria-label="t('fileTree.retryRead', { name: row.entry.name })" @click="load(row.path, true)"><RefreshCw :size="12" />{{ t('fileTree.retry') }}</button></div>
        <div v-else-if="expanded.has(row.path) && cache.get(row.path)?.entries.length === 0" class="tree-message" :style="{ paddingLeft: `${44 + row.depth * 16}px` }">{{ t('fileTree.emptyDir') }}</div>
        <div v-if="expanded.has(row.path) && cache.get(row.path)?.truncated" class="tree-message tree-error" :style="{ paddingLeft: `${32 + row.depth * 16}px` }">{{ t('fileTree.truncated', { n: cache.get(row.path)?.limit }) }}</div>
      </div>
      <div v-if="!rows.length" class="tree-message">{{ directory ? t('fileTree.empty') : t('fileTree.reading') }}</div>
      <div v-if="errors.has('')" class="tree-message tree-error" role="alert">{{ errors.get('') }}</div>
      <div v-if="cache.get('')?.truncated" class="tree-message tree-error">{{ t('fileTree.truncated', { n: cache.get('')?.limit }) }}</div>
    </div>
    <div class="tree-bottom">{{ t('fileTree.hint') }}</div>
  </aside>
</template>

<style scoped>
.file-tree{display:flex;flex-direction:column;min-width:220px;max-width:100%;background:#f8fafb;border-right:1px solid #e5ebee;width:270px;flex-shrink:0}.tree-heading{height:39px;padding:0 14px 0 18px;display:flex;align-items:center;justify-content:space-between;font-size:10px;color:#83949d;letter-spacing:1px}.tree-heading button{display:flex;padding:4px;border-radius:4px}.tree-heading button:hover{background:#e9eff0}.tree-root{display:flex;align-items:center;gap:7px;text-align:left;padding:9px 12px;color:#49665f;background:#eff4f3;border-top:1px solid #e7eeee;border-bottom:1px solid #e7eeee}.tree-root strong{font-size:11px;font-weight:600;overflow:hidden;text-overflow:ellipsis;white-space:nowrap}.expanded{transform:rotate(90deg)}.tree-scroll{flex:1;overflow:auto;padding:7px 0 18px;min-height:0}.tree-row{display:flex;align-items:center;gap:2px;padding-right:7px;height:31px;position:relative;width:max-content;min-width:100%}.tree-row:hover,.tree-row:focus-within{background:#edf2f3}.tree-row.selected{background:#e1efea;color:#167a68}.tree-row.blocked{opacity:.5}.tree-row.dragging{opacity:.45}.tree-row.drop-target,.tree-root.drop-target{outline:2px solid #2f8d78;outline-offset:-2px;background:#dff0e9}.tree-name{display:flex;align-items:center;gap:6px;text-align:left;min-width:0;flex:1;height:100%;font-size:11px;color:#637782}.tree-name:focus-visible{outline:1px solid #75aa9d;outline-offset:-1px}.tree-row.selected .tree-name{color:#247b68}.tree-chevron{flex-shrink:0;width:13px;height:13px;color:#98a8ad;transition:transform .14s}.folder-icon{color:#bfa56b;flex-shrink:0}.file-icon{color:#94a6b1;flex-shrink:0}.tree-label{white-space:nowrap}.tree-name small{font-size:9px;color:#99a5ab;white-space:nowrap}.tree-more{display:flex;opacity:0;color:#6f8b81;padding:3px;border-radius:3px}.tree-row:hover .tree-more,.tree-row:focus-within .tree-more,.tree-row.selected .tree-more{opacity:1}.tree-message{font-size:10px;line-height:1.8;padding:5px 16px;color:#9aa8ad;overflow-wrap:anywhere;white-space:nowrap}.tree-error{color:#af7166}.tree-error button{display:inline-flex;align-items:center;gap:3px;margin-left:6px;color:#578b7d}.tree-bottom{padding:10px 16px;border-top:1px solid #e7edef;color:#9aa9af;font-size:9px}.spinning{animation:tree-spin 1s linear infinite}@keyframes tree-spin{to{transform:rotate(360deg)}}
@media(max-width:1100px){.file-tree{width:235px}}@media(max-width:700px){.file-tree{width:100%;max-height:260px;border-right:0;border-bottom:1px solid #e5ebee}.tree-scroll{min-height:100px}.tree-bottom{display:none}.tree-more{opacity:1}}
</style>
