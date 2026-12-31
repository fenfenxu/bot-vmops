import { readFileSync } from 'node:fs'
import { resolve } from 'node:path'
import { afterEach, describe, expect, it } from 'vitest'
import { normalizePreference, readPreference, resolveTheme, setPreference, THEME_STORAGE_KEY } from './theme'

describe('theme resolve', () => {
  it('follows the system scheme only when the preference is system', () => {
    expect(resolveTheme('system', false)).toBe('light')
    expect(resolveTheme('system', true)).toBe('dark')
    expect(resolveTheme('light', true)).toBe('light')
    expect(resolveTheme('dark', false)).toBe('dark')
    expect(resolveTheme('nope', true)).toBe('dark')
    expect(resolveTheme('nope', false)).toBe('light')
    expect(normalizePreference(null)).toBe('system')
    expect(normalizePreference('dark')).toBe('dark')
  })

  it('persists light, dark, and system under the shared key', () => {
    const store = new Map<string, string>()
    const storage = {
      getItem: (key: string) => store.get(key) ?? null,
      setItem: (key: string, value: string) => { store.set(key, value) },
      removeItem: (key: string) => { store.delete(key) },
    }
    Object.defineProperty(globalThis, 'localStorage', { configurable: true, value: storage })
    expect(readPreference()).toBe('system')
    expect(setPreference('dark')).toBe('dark')
    expect(localStorage.getItem(THEME_STORAGE_KEY)).toBe('dark')
    expect(readPreference()).toBe('dark')
    setPreference('system')
    expect(readPreference()).toBe('system')
    localStorage.setItem(THEME_STORAGE_KEY, 'light')
    expect(readPreference()).toBe('light')
  })

  it('uses the same storage key in the console bootstrap and the review page', () => {
    const root = resolve(import.meta.dirname, '../..')
    const index = readFileSync(resolve(root, 'web/index.html'), 'utf8')
    const viewer = readFileSync(resolve(root, 'src/review_viewer.html'), 'utf8')
    const runtime = readFileSync(resolve(root, 'web/src/themeRuntime.js'), 'utf8')
    expect(runtime).toContain(THEME_STORAGE_KEY)
    expect(index).toContain(THEME_STORAGE_KEY)
    expect(index).toContain("pref==='system'?(dark?'dark':'light'):pref")
    expect(viewer).toContain('__VMOPS_THEME__')
    expect(viewer).toContain('data-theme-toggle')
    expect(viewer).toContain('data-theme-current>系统')
    expect(viewer).toContain('<div class="theme-switch" data-theme-switch>')
    expect(viewer).toContain('aria-expanded="false"')
    expect(viewer).toContain('class="theme-switch-menu"')
    expect(viewer).toContain('data-theme-choice="light"')
    expect(viewer).toContain('data-theme-choice="dark"')
    expect(viewer).toContain('data-theme-choice="system"')
  })
})

afterEach(() => {
  Reflect.deleteProperty(globalThis, 'localStorage')
})
