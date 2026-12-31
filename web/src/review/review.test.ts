import { beforeEach, describe, expect, it } from 'vitest'
import { setLocale } from '../i18n'
import { reviewOpenUrl, reviewStatusLabel, reviewTimeLabel } from './review'

describe('reviewStatusLabel', () => {
  beforeEach(() => { setLocale('zh-CN') })
  it('maps worker statuses to Chinese labels', () => {
    expect(reviewStatusLabel('pending')).toEqual({ label: '未发放', tone: 'muted' })
    expect(reviewStatusLabel('active')).toEqual({ label: '有效', tone: 'success' })
    expect(reviewStatusLabel('expired')).toEqual({ label: '已过期', tone: 'warning' })
    expect(reviewStatusLabel('revoked')).toEqual({ label: '已撤销', tone: 'danger' })
    expect(reviewStatusLabel('other')).toEqual({ label: '未知', tone: 'muted' })
  })
})

describe('reviewTimeLabel', () => {
  it('formats timestamps and leaves empty values blank', () => {
    expect(reviewTimeLabel(null)).toBe('—')
    expect(reviewTimeLabel('')).toBe('—')
    expect(reviewTimeLabel('not-a-date')).toBe('not-a-date')
    expect(reviewTimeLabel('2026-10-28T01:02:03.000Z')).toMatch(/2026/)
  })
})

describe('reviewOpenUrl', () => {
  it('allows public http(s) links and rejects other schemes', () => {
    expect(reviewOpenUrl('https://review.example.com/p/pack_1')).toBe('https://review.example.com/p/pack_1')
    expect(reviewOpenUrl('javascript:alert(1)')).toBeNull()
    expect(reviewOpenUrl('https://user:secret@review.example.com/p/pack_1')).toBeNull()
    expect(reviewOpenUrl('')).toBeNull()
  })
})
