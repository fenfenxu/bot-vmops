import { beforeEach, describe, expect, it } from 'vitest'
import { setLocale } from '../i18n'
import {
  CAPABILITY_ORDER,
  capabilityReason,
  capabilitySupported,
  matchSourceLabel,
  resourceScopeLabel,
  resourceUsageLabel,
  runtimeStatusLabel,
  supportedCount,
} from './bots'
import { botGroupOptions, filterBots, sortBots } from './api'
import type { AdapterCapabilities, BotCard, BotOverview, BotResourceSample } from './api'

beforeEach(() => { setLocale('zh-CN') })


const supported = { status: 'supported' } as const
const unsupported = (reason: string) => ({ status: 'unsupported' as const, reason })

const allSupported: AdapterCapabilities = {
  process_discovery: supported,
  resource_usage: supported,
  logs: supported,
  diagnostics: supported,
}

describe('capability helpers', () => {
  it('treats supported as enabled and reports no reason', () => {
    expect(capabilitySupported(supported)).toBe(true)
    expect(capabilityReason(supported)).toBe('')
  })

  it('treats unsupported as disabled and surfaces the reason', () => {
    const capability = unsupported('no systemd on this host')
    expect(capabilitySupported(capability)).toBe(false)
    expect(capabilityReason(capability)).toBe('no systemd on this host')
  })

  it('counts only supported capabilities', () => {
    expect(supportedCount(allSupported)).toBe(CAPABILITY_ORDER.length)
    const partial: AdapterCapabilities = {
      process_discovery: supported,
      resource_usage: unsupported('cgroup unavailable'),
      logs: unsupported('log root not authorized'),
      diagnostics: unsupported('no evidence source'),
    }
    expect(supportedCount(partial)).toBe(1)
  })
})

describe('matchSourceLabel', () => {
  it('prefers process name, then systemd unit, then cgroup', () => {
    expect(matchSourceLabel({ process_name: 'grok-bot' })).toBe('进程名 grok-bot')
    expect(matchSourceLabel({ systemd_unit: 'grok.service' })).toBe('systemd grok.service')
    expect(matchSourceLabel({ cgroup: '/agent' })).toBe('cgroup /agent')
    expect(matchSourceLabel({ process_name: 'a', systemd_unit: 'b' })).toBe('进程名 a')
  })

  it('returns null when no condition is configured', () => {
    expect(matchSourceLabel({})).toBeNull()
    expect(matchSourceLabel({ process_name: null, systemd_unit: null, cgroup: null })).toBeNull()
  })
})

const sample = (association: BotResourceSample['association'], cgroup: BotResourceSample['cgroup'], treeRss: number | null = null): BotResourceSample => ({
  bot_id: 'b1',
  sampled_at_unix_ms: 1000,
  generation: null,
  association,
  cgroup,
  tree_rss_bytes: treeRss,
})

const fmt = (v: number | null | undefined) => v == null ? '—' : `${v}B`

describe('runtimeStatusLabel', () => {
  it('maps null to waiting state', () => {
    expect(runtimeStatusLabel(null)).toEqual({ label: '等待采样', tone: 'muted' })
  })
  it('maps associated to running', () => {
    expect(runtimeStatusLabel(sample({ status: 'associated' }, { status: 'unavailable', reason: 'missing_data' })).label).toBe('运行中')
  })
  it('maps conflict to error tone with reason', () => {
    const result = runtimeStatusLabel(sample({ status: 'conflict', reason: 'multiple_matching_processes' }, { status: 'unavailable', reason: 'missing_data' }))
    expect(result.tone).toBe('error')
    expect(result.label).toContain('多个同名进程')
  })
  it('maps unavailable to warn tone with reason', () => {
    const result = runtimeStatusLabel(sample({ status: 'unavailable', reason: 'no_supported_match_condition' }, { status: 'unavailable', reason: 'missing_data' }))
    expect(result.tone).toBe('warn')
    expect(result.label).toContain('无可用匹配条件')
  })
})

describe('resourceScopeLabel', () => {
  it('labels cgroup and process-tree accounting', () => {
    const withCgroup = sample({ status: 'associated' }, { status: 'available', metrics: { sampled_at_unix_ms: 1, cpu_percent: 1, memory_current_bytes: 1, memory_limit_bytes: null } })
    expect(resourceScopeLabel(withCgroup)).toBe('cgroup')
    const withTree = sample({ status: 'associated' }, { status: 'unavailable', reason: 'missing_data' }, 512)
    expect(resourceScopeLabel(withTree)).toBe('进程树求和')
    expect(resourceScopeLabel(null)).toBe('—')
  })
})

describe('resourceUsageLabel', () => {
  it('prefers cgroup usage with limit', () => {
    const s = sample({ status: 'associated' }, { status: 'available', metrics: { sampled_at_unix_ms: 1, cpu_percent: 1, memory_current_bytes: 512, memory_limit_bytes: 1024 } })
    expect(resourceUsageLabel(s, fmt)).toBe('512B / 1024B')
  })
  it('falls back to process-tree sum when cgroup unavailable', () => {
    const s = sample({ status: 'associated' }, { status: 'unavailable', reason: 'missing_data' }, 256)
    expect(resourceUsageLabel(s, fmt)).toBe('256B（进程树）')
  })
  it('reports unavailable when neither source has data', () => {
    const s = sample({ status: 'associated' }, { status: 'unavailable', reason: 'missing_data' }, null)
    expect(resourceUsageLabel(s, fmt)).toBe('不可用')
  })
})

function overview(partial: { id: string; name: string; group: string | null; unavailable?: boolean; activity?: number | null; disk?: number | null }): BotOverview {
  const activityMissing = partial.activity === undefined
  const diskMissing = partial.disk == null
  const card: BotCard = {
    identity: {
      name: partial.name, description: null, description_truncated: false, has_avatar: false,
      group: partial.group, group_unavailable: partial.unavailable ?? false, pinned: false, hidden_from_sidebar: false,
    },
    activity: {
      unavailable_reason: activityMissing ? 'search_index_unavailable' : null,
      last_message_unix_ms: activityMissing ? null : partial.activity ?? null,
      user_messages: activityMissing ? null : 1,
      assistant_messages: activityMissing ? null : 0,
      total_messages: activityMissing ? null : 1,
    },
    disk: {
      unavailable_reason: diskMissing ? 'disk_unavailable' : null,
      total_bytes: diskMissing ? null : partial.disk ?? null,
      attachments_bytes: null, assets_bytes: null, blobs_bytes: null, cursor_store_bytes: null,
      truncated: false, sampled_at_unix_ms: null,
    },
    routines: {
      completeness: 'disk_may_be_incomplete', notice: '本地磁盘上的例程可能不完整',
      unavailable_reason: null, routines: [], routines_truncated: false, completion_inbox_count: null,
    },
  }
  return {
    bot: { id: partial.id, name: partial.name, adapter_kind: 'grok', working_dir: '', match_conditions: {}, capabilities: allSupported, card, runtime: null },
    state: 'running', statusLabel: '', statusReason: '', sampledAt: null, generation: null, restartedAt: null,
    cpu: null, memory: null, memoryLimit: null, cgroupSampledAt: null, cgroupPath: null,
    treeRss: null, treeRssSampledAt: null, rssShared: null, rssReason: '', resourceReason: '', requestError: '',
  }
}

describe('management filters', () => {
  const rows = [
    overview({ id: 'a', name: 'Demo Bot', group: 'demo-group', activity: 3000, disk: 10 }),
    overview({ id: 'b', name: '乙', group: 'demo-group-b', activity: 1000, disk: 50 }),
    overview({ id: 'c', name: '丙', group: null, activity: null, disk: 5 }),
    overview({ id: 'd', name: '丁', group: null, unavailable: true }),
  ]

  it('filters sidebar groups and keeps unknown groups out of ungrouped', () => {
    expect(filterBots(rows, '', '', '', 'demo-group').map(row => row.bot.id)).toEqual(['a'])
    expect(filterBots(rows, '', '', '', 'ungrouped').map(row => row.bot.id)).toEqual(['c'])
    expect(filterBots(rows, '', '', '', '').map(row => row.bot.id)).toEqual(['a', 'b', 'c', 'd'])
  })

  it('derives group filter options from bot data', () => {
    expect(botGroupOptions(rows)).toEqual(['demo-group', 'demo-group-b'])
  })

  it('sorts disk and activity with missing values last', () => {
    expect(sortBots(rows, 'disk').map(row => row.bot.id)).toEqual(['b', 'a', 'c', 'd'])
    expect(sortBots(rows, 'activity').map(row => row.bot.id)).toEqual(['a', 'b', 'c', 'd'])
    expect(sortBots(rows, 'default').map(row => row.bot.id)).toEqual(['a', 'b', 'c', 'd'])
  })

  it('does not put message text on the card type used for sorting', () => {
    const encoded = JSON.stringify(rows[0]?.bot.card)
    expect(encoded).not.toContain('body')
    expect(encoded).toContain('可能不完整')
  })
})
