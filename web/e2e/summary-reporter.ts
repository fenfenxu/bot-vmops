import fs from 'node:fs'
import path from 'node:path'
import type { FullResult, Reporter, TestCase, TestResult } from '@playwright/test/reporter'

type Row = { title: string; status: string; durationMs: number }

export default class SummaryReporter implements Reporter {
  private readonly rows: Row[] = []

  onTestEnd(test: TestCase, result: TestResult): void {
    this.rows.push({
      title: test.titlePath().filter(Boolean).join(' / '),
      status: result.status,
      durationMs: result.duration,
    })
  }

  onEnd(result: FullResult): void {
    const artifacts = path.resolve(path.dirname(new URL(import.meta.url).pathname), '../../.artifacts/e2e')
    fs.mkdirSync(artifacts, { recursive: true })
    const summary = {
      outcome: result.status,
      passed: this.rows.filter(row => row.status === 'passed').length,
      failed: this.rows.filter(row => row.status !== 'passed' && row.status !== 'skipped').length,
      skipped: this.rows.filter(row => row.status === 'skipped').length,
      durationMs: result.duration,
      tests: this.rows,
    }
    fs.writeFileSync(path.join(artifacts, 'summary.json'), `${JSON.stringify(summary, null, 2)}\n`)
    const items = this.rows.map(row => `<li><code>${row.status}</code> ${escapeHtml(row.title)} <small>${row.durationMs} ms</small></li>`).join('')
    const html = `<!doctype html><meta charset="utf-8"><title>bot-vm-ops e2e</title>
<style>body{font:14px/1.5 sans-serif;margin:24px} code{margin-right:8px}</style>
<h1>${summary.outcome}</h1>
<p>通过 ${summary.passed}，失败 ${summary.failed}，跳过 ${summary.skipped}，耗时 ${summary.durationMs} ms。</p>
<ul>${items}</ul>`
    fs.writeFileSync(path.join(artifacts, 'summary.html'), html)
  }
}

function escapeHtml(value: string): string {
  return value.replace(/[&<>"]/g, character => ({ '&': '&amp;', '<': '&lt;', '>': '&gt;', '"': '&quot;' })[character] ?? character)
}
