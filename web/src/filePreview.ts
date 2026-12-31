import DOMPurify from 'dompurify'
import { marked } from 'marked'

export type FilePreviewKind = 'image' | 'audio' | 'video' | 'pdf' | 'markdown' | 'html' | 'spreadsheet' | 'word' | 'presentation' | 'legacy-office' | 'text'

const extensions: Record<string, FilePreviewKind> = {
  png: 'image', jpg: 'image', jpeg: 'image', gif: 'image', webp: 'image', avif: 'image',
  mp3: 'audio', m4a: 'audio', aac: 'audio', wav: 'audio', ogg: 'audio', oga: 'audio', flac: 'audio', opus: 'audio',
  mp4: 'video', m4v: 'video', mov: 'video', webm: 'video',
  pdf: 'pdf', md: 'markdown', markdown: 'markdown', mdown: 'markdown', html: 'html', htm: 'html',
  xlsx: 'spreadsheet', xls: 'spreadsheet', csv: 'spreadsheet',
  docx: 'word', pptx: 'presentation', doc: 'legacy-office', ppt: 'legacy-office',
}

export function previewKind(path: string): FilePreviewKind {
  const extension = path.split('/').at(-1)?.split('.').at(-1)?.toLocaleLowerCase() || ''
  return extensions[extension] || 'text'
}

export function sanitizedDocument(source: string, markdown = false): string {
  const html = markdown ? marked.parse(source, { async: false }) : source
  const clean = DOMPurify.sanitize(html, {
    USE_PROFILES: { html: true },
    FORBID_TAGS: ['script', 'iframe', 'object', 'embed', 'form', 'base', 'a', 'meta', 'link'],
    FORBID_ATTR: ['srcset'],
  })
  return documentShell(clean)
}

export function documentShell(clean: string): string {
  return `<!doctype html><html><head><meta charset="utf-8"><meta http-equiv="Content-Security-Policy" content="default-src 'none'; img-src data:; style-src 'unsafe-inline'; font-src data:; form-action 'none'; base-uri 'none'"><meta name="viewport" content="width=device-width,initial-scale=1"><style>body{font:15px/1.7 system-ui,sans-serif;color:#243a35;max-width:900px;margin:32px auto;padding:0 24px;overflow-wrap:anywhere}img{max-width:100%;height:auto}pre{overflow:auto;background:#f4f7f5;padding:14px;border-radius:7px}table{border-collapse:collapse;max-width:100%;display:block;overflow:auto}th,td{border:1px solid #dbe5e0;padding:6px 10px}blockquote{border-left:3px solid #90b9a7;margin-left:0;padding-left:16px;color:#637a70}</style></head><body>${clean}</body></html>`
}
