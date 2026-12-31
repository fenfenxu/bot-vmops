import { describe, expect, it } from 'vitest'
import { documentShell, previewKind } from './filePreview'

describe('file preview selection', () => {
  it('routes media, source-renderable, browser Office previews, and plain text by extension', () => {
    expect(previewKind('assets/photo.PNG')).toBe('image')
    expect(previewKind('audio/interview.MP3')).toBe('audio')
    expect(previewKind('audio/voice-note.opus')).toBe('audio')
    expect(previewKind('clips/demo.webm')).toBe('video')
    expect(previewKind('notes.md')).toBe('markdown')
    expect(previewKind('pages/index.html')).toBe('html')
    expect(previewKind('books/report.xlsx')).toBe('spreadsheet')
    expect(previewKind('books/report.docx')).toBe('word')
    expect(previewKind('slides/deck.pptx')).toBe('presentation')
    expect(previewKind('slides/legacy.ppt')).toBe('legacy-office')
    expect(previewKind('config/service.toml')).toBe('text')
  })

  it('places rendered source in a restrictive isolated document', () => {
    const result = documentShell('<h1>Preview</h1>')
    expect(result).toContain('<h1>Preview</h1>')
    expect(result).toContain("default-src 'none'")
    expect(result).toContain("form-action 'none'")
  })
})
