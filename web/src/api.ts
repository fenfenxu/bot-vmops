import type { AuditResult, UpdateStatus } from './types'
import { t } from './i18n'

export class ApiError extends Error { constructor(public status: number, message: string) { super(message) } }

export async function api<T>(path: string, options: RequestInit & { timeoutMs?: number } = {}): Promise<T> {
  const { timeoutMs = 5000, ...request } = options
  const timeout = AbortSignal.timeout(timeoutMs)
  const signal = request.signal ? AbortSignal.any([request.signal, timeout]) : timeout
  const response = await fetch(path, { credentials: 'same-origin', ...request, signal,
    headers: { Accept: 'application/json', ...(request.body ? { 'Content-Type': 'application/json' } : {}), ...request.headers } })
  const result = await response.json()
  if (!response.ok) throw new ApiError(response.status, result.error?.message || t('common.requestFailed', { status: response.status }))
  if (result.schema_version !== 1) throw new Error(t('common.schemaMismatch'))
  return result.data as T
}

export function getAudit(path: string, signal: AbortSignal): Promise<AuditResult> {
  return api<AuditResult>(path, { signal })
}

export function checkUpdate(): Promise<UpdateStatus> {
  return api<UpdateStatus>('/api/update/check')
}
