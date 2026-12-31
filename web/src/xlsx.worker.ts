import * as XLSX from 'xlsx'

type Result = { sheets: Array<{ name: string; rows: string[][] }> } | { error: string }

self.onmessage = (event: MessageEvent<ArrayBuffer>) => {
  try {
    const workbook = XLSX.read(event.data, { type: 'array', dense: true, cellFormula: false, cellStyles: false, WTF: false })
    if (workbook.SheetNames.length > 32) throw new Error('SHEET_TOO_MANY')
    const sheets = workbook.SheetNames.map(name => {
      const sheet = workbook.Sheets[name]
      const range = sheet['!ref'] ? XLSX.utils.decode_range(sheet['!ref']) : { s: { r: 0, c: 0 }, e: { r: -1, c: -1 } }
      const rowCount = range.e.r - range.s.r + 1
      const columnCount = range.e.c - range.s.c + 1
      if (rowCount * columnCount > 20_000) throw new Error(`SHEET_CELLS:${name}`)
      const rows = XLSX.utils.sheet_to_json<unknown[]>(sheet, { header: 1, raw: false, defval: '', blankrows: true })
        .slice(0, 500)
        .map(row => row.slice(0, 40).map(value => String(value).slice(0, 2000)))
      return { name, rows }
    })
    self.postMessage({ sheets } satisfies Result)
  } catch (error) {
    self.postMessage({ error: error instanceof Error ? error.message : 'SHEET_UNAVAILABLE' } satisfies Result)
  }
}
