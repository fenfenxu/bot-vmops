import { currentLocale, localeTag, t } from '../i18n'

export function reviewStatusLabel(status: string): { label: string; tone: 'success' | 'warning' | 'danger' | 'muted' } {
  switch (status) {
    case 'active': return { label: t('reviewLabels.active'), tone: 'success' }
    case 'pending': return { label: t('reviewLabels.pending'), tone: 'muted' }
    case 'expired': return { label: t('reviewLabels.expired'), tone: 'warning' }
    case 'revoked': return { label: t('reviewLabels.revoked'), tone: 'danger' }
    default: return { label: t('reviewLabels.unknown'), tone: 'muted' }
  }
}

export function reviewTimeLabel(value: string | null | undefined): string {
  if (!value) return '—'
  const parsed = Date.parse(value)
  if (!Number.isFinite(parsed)) return value
  return new Intl.DateTimeFormat(localeTag(currentLocale()), {
    year: 'numeric', month: '2-digit', day: '2-digit', hour: '2-digit', minute: '2-digit', hourCycle: 'h23',
  }).format(parsed)
}

/** Only http(s) URLs without credentials can be opened from the pack row. */
export function reviewOpenUrl(value: string | null | undefined): string | null {
  if (!value) return null
  try {
    const url = new URL(value)
    if (url.protocol !== 'https:' && url.protocol !== 'http:') return null
    if (url.username || url.password) return null
    return url.toString()
  } catch {
    return null
  }
}
