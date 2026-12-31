import { api } from '../api'

export interface ReviewFileLabel {
  label: string
}

export interface ReviewPack {
  pack_id: string
  title: string
  creator: string
  created_at: string
  expires_at: string | null
  status: string
  visits: number
  file_count: number
  pack_url: string | null
  last_visit_at: string | null
  files: ReviewFileLabel[]
}

export interface ReviewPackList {
  packs: ReviewPack[]
  truncated: boolean
}

const timeoutMs = 15_000

export function listPacks(signal?: AbortSignal): Promise<ReviewPackList> {
  return api<ReviewPackList>('/api/admin/packs', { signal, timeoutMs })
}

export function getPack(id: string, signal?: AbortSignal): Promise<ReviewPack> {
  return api<ReviewPack>(`/api/admin/packs/${encodeURIComponent(id)}`, { signal, timeoutMs })
}

export function registerPack(body: { title: string; creator: string; path: string }, csrf: string): Promise<ReviewPack> {
  return api<ReviewPack>('/api/admin/packs', {
    method: 'POST',
    headers: { 'X-CSRF-Token': csrf },
    body: JSON.stringify(body),
    timeoutMs,
  })
}

export function mintPreview(id: string, ttlHours: number, csrf: string): Promise<ReviewPack> {
  return api<ReviewPack>(`/api/admin/packs/${encodeURIComponent(id)}/preview`, {
    method: 'POST',
    headers: { 'X-CSRF-Token': csrf },
    body: JSON.stringify({ ttl_hours: ttlHours }),
    timeoutMs,
  })
}

export function revokePack(id: string, csrf: string): Promise<ReviewPack> {
  return api<ReviewPack>(`/api/admin/packs/${encodeURIComponent(id)}/revoke`, {
    method: 'POST',
    headers: { 'X-CSRF-Token': csrf },
    body: '{}',
    timeoutMs,
  })
}
