export interface FileEntry { name: string; kind: string; size_bytes: number; modified_at_unix_ms: number | null; blocked: boolean }
export interface Directory { root: string; path: string; entries: FileEntry[]; truncated: boolean; limit: number; root_id?: string }
export const filePath = (parent: string, name: string) => parent ? `${parent}/${name}` : name
export const parentPath = (path: string) => path.split('/').slice(0, -1).join('/')
/**
 * 含 `/` 的文件 API 路径把第一段当作根 ID。嵌套目录必须是 `rootId/相对路径`，
 * 根目录本身是 `rootId/`。相对路径不含根 ID；与根 ID 同名的目录写成
 * `rootId/rootId/...`，不会被收成根本身。
 */
export function toApiFilePath(rootId: string, relative: string): string {
  if (!rootId) return relative
  if (relative === '' || relative === '/') return `${rootId}/`
  return `${rootId}/${relative.startsWith('/') ? relative.slice(1) : relative}`
}
/** 按绝对路径顺序取第一个 files 用途的根，与 `RootsRegistry::list` 和 `resolve_service` 一致。 */
export function defaultFilesRootId(roots: readonly { id: string; path: string; purposes: readonly string[] }[]): string {
  return roots
    .filter(root => root.purposes.includes('files'))
    .slice()
    .sort((a, b) => (a.path < b.path ? -1 : a.path > b.path ? 1 : 0))[0]?.id ?? ''
}
export const FILE_DRAG_MIME = 'application/x-bot-vm-ops-file'
/** 判断能否把 source 路径移动进 directory：排除原地、自身及自身内部。 */
export const canDropInto = (source: string, directory: string) =>
  !!source && source !== directory && parentPath(source) !== directory && !directory.startsWith(`${source}/`)
