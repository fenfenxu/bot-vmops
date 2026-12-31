import type { AuditQuery } from '../types'
import { currentLocale, localeTag, t } from '../i18n'

export const AUDIT_PAGE_SIZE = 100
export const AUDIT_MAX_PAGE_SIZE = 200

export function auditQueryUrl(options: AuditQuery): string {
  const limit = Math.min(AUDIT_MAX_PAGE_SIZE, Math.max(1, Math.floor(options.limit ?? AUDIT_PAGE_SIZE)))
  const query = new URLSearchParams({ from: String(options.from), to: String(options.to), limit: String(limit) })
  if (options.cursor != null && options.cursor > 0) query.set('cursor', String(Math.floor(options.cursor)))
  if (options.operation) query.set('operation', options.operation)
  if (options.outcome) query.set('outcome', options.outcome)
  return `/api/audit?${query}`
}

const OPERATION_KEYS = ['mkdir', 'delete', 'move', 'upload', 'edit', 'download', 'process_signal', 'login'] as const
const OUTCOME_KEYS = ['attempt', 'allowed', 'failure', 'denied', 'success'] as const

export const AUDIT_OPERATIONS = [...OPERATION_KEYS]
export const AUDIT_OUTCOMES = [...OUTCOME_KEYS]

export function auditOperationLabel(operation: string): string {
  return OPERATION_KEYS.includes(operation as typeof OPERATION_KEYS[number])
    ? t(`auditLabels.${operation}`)
    : t('auditLabels.other')
}

export function auditOutcomeLabel(outcome: string): string {
  return OUTCOME_KEYS.includes(outcome as typeof OUTCOME_KEYS[number])
    ? t(`auditLabels.${outcome}`)
    : t('auditLabels.unknownOutcome')
}

export function auditOutcomeTone(outcome: string): 'success' | 'failure' | 'neutral' {
  if (outcome === 'success' || outcome === 'allowed') return 'success'
  if (outcome === 'failure' || outcome === 'denied') return 'failure'
  return 'neutral'
}

export function auditPathSummary(item: { path?: string | null; destination?: string | null }): string {
  // Ignore raw values entirely so no source or destination path reaches rendered output.
  void item
  return t('auditLabels.pathHidden')
}

export function auditTimeLabel(timestamp: number): string {
  return new Intl.DateTimeFormat(localeTag(currentLocale()), { dateStyle: 'medium', timeStyle: 'medium' }).format(timestamp)
}
