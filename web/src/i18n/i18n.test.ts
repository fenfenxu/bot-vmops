import { describe, expect, it, beforeEach, afterEach } from 'vitest'
import { detectLocale, LOCALE_STORAGE_KEY, setLocale, currentLocale, i18n } from './index'

describe('i18n locale helpers', () => {
  const original = globalThis.localStorage

  beforeEach(() => {
    const store = new Map<string, string>()
    Object.defineProperty(globalThis, 'localStorage', {
      configurable: true,
      value: {
        getItem: (key: string) => store.get(key) ?? null,
        setItem: (key: string, value: string) => { store.set(key, value) },
        removeItem: (key: string) => { store.delete(key) },
      },
    })
  })

  afterEach(() => {
    Object.defineProperty(globalThis, 'localStorage', { configurable: true, value: original })
    i18n.global.locale.value = 'zh-CN'
  })

  it('detects zh from navigator when unset', () => {
    expect(detectLocale('zh-CN')).toBe('zh-CN')
    expect(detectLocale('en-US')).toBe('en')
  })

  it('prefers stored locale', () => {
    localStorage.setItem(LOCALE_STORAGE_KEY, 'en')
    expect(detectLocale('zh-CN')).toBe('en')
  })

  it('setLocale persists and updates i18n', () => {
    setLocale('en')
    expect(currentLocale()).toBe('en')
    expect(localStorage.getItem(LOCALE_STORAGE_KEY)).toBe('en')
    expect(i18n.global.t('nav.overview')).toBe('Live overview')
    setLocale('zh-CN')
    expect(i18n.global.t('nav.overview')).toBe('实时总览')
  })
})
