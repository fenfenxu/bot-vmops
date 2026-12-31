import { createI18n } from 'vue-i18n'
import en from './en'
import zhCN from './zh-CN'

export const LOCALE_STORAGE_KEY = 'bot-vm-ops.locale'
export type AppLocale = 'zh-CN' | 'en'

export function detectLocale(language = typeof navigator !== 'undefined' ? navigator.language : 'en'): AppLocale {
  try {
    const stored = localStorage.getItem(LOCALE_STORAGE_KEY)
    if (stored === 'zh-CN' || stored === 'en') return stored
  } catch { /* ignore */ }
  return language.toLowerCase().startsWith('zh') ? 'zh-CN' : 'en'
}

export function localeTag(locale: AppLocale): string {
  return locale === 'zh-CN' ? 'zh-CN' : 'en'
}

export function applyDocumentLocale(locale: AppLocale) {
  if (typeof document === 'undefined') return
  document.documentElement.lang = localeTag(locale)
}

export const i18n = createI18n({
  legacy: false,
  locale: detectLocale(),
  fallbackLocale: 'en',
  messages: {
    'zh-CN': zhCN,
    en,
  },
})

applyDocumentLocale(i18n.global.locale.value as AppLocale)

export function setLocale(locale: AppLocale) {
  i18n.global.locale.value = locale
  try { localStorage.setItem(LOCALE_STORAGE_KEY, locale) } catch { /* ignore */ }
  applyDocumentLocale(locale)
}

export function currentLocale(): AppLocale {
  const value = i18n.global.locale.value
  return value === 'zh-CN' ? 'zh-CN' : 'en'
}

/** Translate outside of setup() (stores, plain TS helpers). */
export function t(key: string, named?: Record<string, unknown>): string {
  return i18n.global.t(key, named ?? {})
}
