import './themeRuntime.js'

export const THEME_STORAGE_KEY = 'bot-vm-ops.theme'
export type ThemePreference = 'light' | 'dark' | 'system'
export type ResolvedTheme = 'light' | 'dark'

interface ThemeApi {
  STORAGE_KEY: string
  normalizePreference: (value: unknown) => ThemePreference
  resolveTheme: (preference: unknown, systemDark: boolean) => ResolvedTheme
  readPreference: () => ThemePreference
  setPreference: (value: unknown) => ThemePreference
  sync: () => ResolvedTheme
  subscribe: (listener: () => void) => () => void
}

const api = (globalThis as typeof globalThis & { VmopsTheme?: ThemeApi }).VmopsTheme
if (!api || api.STORAGE_KEY !== THEME_STORAGE_KEY) throw new Error('theme runtime missing')

export const normalizePreference = api.normalizePreference
export const resolveTheme = api.resolveTheme
export const readPreference = api.readPreference
export const setPreference = api.setPreference
export const syncTheme = api.sync
export const subscribeTheme = api.subscribe

export function cssVar(name: string, fallback: string): string {
  if (typeof document === 'undefined') return fallback
  const value = getComputedStyle(document.documentElement).getPropertyValue(name).trim()
  return value || fallback
}
