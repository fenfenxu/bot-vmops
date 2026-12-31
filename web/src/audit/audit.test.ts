import { beforeEach, describe, expect, it } from 'vitest'
import { setLocale } from '../i18n'
import { AUDIT_MAX_PAGE_SIZE, AUDIT_PAGE_SIZE, auditOutcomeLabel, auditOutcomeTone, auditOperationLabel, auditPathSummary, auditQueryUrl } from './audit'

describe('audit page queries and presentation', () => {
  beforeEach(() => { setLocale('zh-CN') })

  it('uses bounded page requests and carries only selected filters and cursor', () => {
    const url = new URL(auditQueryUrl({
      from: 1_700_000_000_000,
      to: 1_700_000_060_000,
      operation: 'mkdir',
      outcome: 'success',
      cursor: 87,
    }), 'http://localhost')

    expect(url.pathname).toBe('/api/audit')
    expect(Object.fromEntries(url.searchParams)).toEqual({
      from: '1700000000000',
      to: '1700000060000',
      limit: String(AUDIT_PAGE_SIZE),
      cursor: '87',
      operation: 'mkdir',
      outcome: 'success',
    })
    expect(AUDIT_PAGE_SIZE).toBeLessThanOrEqual(AUDIT_MAX_PAGE_SIZE)
    expect(new URL(auditQueryUrl({ from: 1, to: 2, limit: 5_000 }), 'http://localhost').searchParams.get('limit')).toBe(String(AUDIT_MAX_PAGE_SIZE))
  })

  it('shows safe labels for public action and outcome codes', () => {
    expect(auditOperationLabel('mkdir')).toBe('创建目录')
    expect(auditOperationLabel('download')).toBe('下载文件')
    expect(auditOperationLabel('process_signal')).toBe('进程信号')
    expect(auditOutcomeLabel('failure')).toBe('失败')
    expect(auditOperationLabel('/home/private/key.txt')).toBe('其他操作')
    expect(auditOutcomeLabel('private-correlation-id')).toBe('未知结果')
    expect(auditOutcomeTone('failure')).toBe('failure')
    expect(auditOutcomeTone('private-correlation-id')).toBe('neutral')
  })

  it('redacts full source and destination paths with one fixed summary', () => {
    const source = '/private-audit-dir-sentinel/private-audit-file-sentinel.txt'
    const destination = '/private-destination-dir-sentinel/destination-file-sentinel.txt'
    const summary = '路径已隐藏'

    expect(auditPathSummary({ path: source, destination })).toBe(summary)
    expect(auditPathSummary({ path: source })).toBe(summary)
    expect(auditPathSummary({ destination })).toBe(summary)
    expect(auditPathSummary({})).toBe(summary)
    expect(auditPathSummary({ path: null, destination: null })).toBe(summary)
    expect(auditPathSummary({ path: '', destination: '' })).toBe(summary)
    for (const sentinel of ['private-audit-dir-sentinel', 'private-audit-file-sentinel', 'private-destination-dir-sentinel', 'destination-file-sentinel']) {
      expect(summary).not.toContain(sentinel)
    }
  })
})
