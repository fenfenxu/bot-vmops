import type { AdapterCapabilities, BotResourceSample, CapabilityStatus } from './api'
import { t } from '../i18n'

export type CapabilityKey = keyof AdapterCapabilities

export const CAPABILITY_ORDER: CapabilityKey[] = [
  'process_discovery',
  'resource_usage',
  'logs',
  'diagnostics',
]

export function capabilityLabel(key: CapabilityKey): string {
  return t(`botsLabels.${key}`)
}

/** @deprecated Prefer capabilityLabel(); kept for call sites that need a snapshot map. */
export function capabilityLabels(): Record<CapabilityKey, string> {
  return {
    process_discovery: t('botsLabels.process_discovery'),
    resource_usage: t('botsLabels.resource_usage'),
    logs: t('botsLabels.logs'),
    diagnostics: t('botsLabels.diagnostics'),
  }
}

export const CAPABILITY_LABELS: Record<CapabilityKey, string> = {
  get process_discovery() { return t('botsLabels.process_discovery') },
  get resource_usage() { return t('botsLabels.resource_usage') },
  get logs() { return t('botsLabels.logs') },
  get diagnostics() { return t('botsLabels.diagnostics') },
}

export function capabilitySupported(capability: CapabilityStatus): boolean {
  return capability.status === 'supported'
}

export function capabilityReason(capability: CapabilityStatus): string {
  return capability.status === 'unsupported' ? capability.reason : ''
}

/** Count of supported capabilities, used for the summary badge. */
export function supportedCount(capabilities: AdapterCapabilities): number {
  return CAPABILITY_ORDER.filter(key => capabilitySupported(capabilities[key])).length
}

/** A short label describing the configured match source, or null when none is set. */
export function matchSourceLabel(conditions: {
  process_name?: string | null
  systemd_unit?: string | null
  cgroup?: string | null
}): string | null {
  if (conditions.process_name) return t('botsLabels.processName', { name: conditions.process_name })
  if (conditions.systemd_unit) return `systemd ${conditions.systemd_unit}`
  if (conditions.cgroup) return `cgroup ${conditions.cgroup}`
  return null
}

// --- Runtime state (AC1) ---

export type RuntimeTone = 'ok' | 'warn' | 'error' | 'muted'

const CONFLICT_REASONS = [
  'multiple_matching_processes',
  'multiple_bots_for_process',
  'overlapping_process_trees',
  'ambiguous_parent_pid',
  'duplicate_process_identity',
] as const

const UNAVAILABLE_REASONS = [
  'no_supported_match_condition',
  'unsupported_match_condition',
  'process_limit_exceeded',
  'process_cache_truncated',
  'process_identity_unavailable',
  'registry_changed_before_rescan',
] as const

function conflictReasonLabel(reason: string): string {
  return (CONFLICT_REASONS as readonly string[]).includes(reason) ? t(`botsLabels.${reason}`) : reason
}

function unavailableReasonLabel(reason: string): string {
  return (UNAVAILABLE_REASONS as readonly string[]).includes(reason) ? t(`botsLabels.${reason}`) : reason
}

/** Human-readable label and tone for a Bot's runtime association status. */
export function runtimeStatusLabel(runtime: BotResourceSample | null): { label: string; tone: RuntimeTone } {
  if (!runtime) return { label: t('botsLabels.waiting'), tone: 'muted' }
  switch (runtime.association.status) {
    case 'associated':
      return { label: t('botsLabels.running'), tone: 'ok' }
    case 'unmatched':
      return { label: t('botsLabels.unmatched'), tone: 'muted' }
    case 'conflict':
      return { label: t('botsLabels.conflictPrefix', { reason: conflictReasonLabel(runtime.association.reason) }), tone: 'error' }
    case 'unavailable':
      return { label: t('botsLabels.unavailablePrefix', { reason: unavailableReasonLabel(runtime.association.reason) }), tone: 'warn' }
  }
}

/** Resource accounting scope label for AC1: cgroup vs process-tree sum. */
export function resourceScopeLabel(runtime: BotResourceSample | null): string {
  if (!runtime) return '—'
  const parts: string[] = []
  if (runtime.cgroup.status === 'available') {
    parts.push('cgroup')
  }
  if (runtime.tree_rss_bytes != null) {
    parts.push(t('botsLabels.treeSum'))
  }
  return parts.length ? parts.join(' · ') : t('botsLabels.none')
}

/** Short resource usage summary for the list, e.g. "1.2 GB / 2 GB". */
export function resourceUsageLabel(runtime: BotResourceSample | null, bytes: (v: number | null | undefined) => string): string {
  if (!runtime) return '—'
  if (runtime.cgroup.status === 'available') {
    const used = bytes(runtime.cgroup.metrics.memory_current_bytes)
    const limit = runtime.cgroup.metrics.memory_limit_bytes
    return limit != null ? `${used} / ${bytes(limit)}` : used
  }
  if (runtime.tree_rss_bytes != null) return t('botsLabels.treeRss', { value: bytes(runtime.tree_rss_bytes) })
  return t('botsLabels.unavailable')
}
