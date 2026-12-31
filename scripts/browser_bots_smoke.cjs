const fs = require('node:fs/promises');
const path = require('node:path');
const os = require('node:os');
const { createServer } = require('node:http');
const { createRequire } = require('node:module');
const { createHash } = require('node:crypto');
const { spawn, execFileSync } = require('node:child_process');
const { once } = require('node:events');
const assert = require('node:assert/strict');

const root = path.resolve(__dirname, '..');
const { chromium, devices } = createRequire(path.join(root, 'web/package.json'))('playwright');
const output = path.resolve(process.env.BOT_VM_BOTS_OUTPUT || path.join(root, '.artifacts/task-loop/B10/browser'));
const sourcePaths = ['web/src/bots/BotDetail.vue', 'web/src/bots/BotList.vue', 'web/src/bots/api.ts', 'scripts/browser_bots_smoke.cjs'];
const report = { outcome: 'fail', started_at: new Date().toISOString(), platform: process.platform, checks: [], screenshots: [], errors: [], aborted: [], source_sha256: {} };
const delay = ms => new Promise(resolve => setTimeout(resolve, ms));
const ok = name => { report.checks.push(name); console.log(`PASS ${name}`); };
let browser, fixtureServer, service, mock, temporary;
async function poll(operation, message, timeout = 60_000) {
  const end = Date.now() + timeout;
  while (Date.now() < end) { if (await operation()) return; await delay(500); }
  throw new Error(message);
}
async function stop(child) {
  if (!child || child.exitCode !== null || child.signalCode !== null) return;
  child.kill('SIGTERM');
  await Promise.race([once(child, 'exit'), delay(4000)]);
  assert(child.exitCode !== null || child.signalCode !== null, 'owned process did not stop');
}
async function screenshot(page, name) {
  await page.screenshot({ path: path.join(output, name), fullPage: true }); report.screenshots.push(name);
}
async function settled(page) {
  await page.waitForFunction(() => document.querySelector('[aria-label="Bot 历史与证据"]')?.getAttribute('aria-busy') === 'false');
}
async function logged(page) {
  await page.waitForFunction(() => !document.querySelector('[aria-label="Bot 历史与证据"]')?.textContent.includes('正在读取日志'));
}
async function context(options) {
  const result = await browser.newContext(options);
  await result.addInitScript(() => {
    localStorage.setItem('bot-vm-ops.locale', 'zh-CN');
    const NativeObserver = window.ResizeObserver;
    window.__b10ObserverTargets = new Set();
    window.ResizeObserver = class extends NativeObserver {
      targets = new Set();
      observe(target, options) { this.targets.add(target); if (target.classList.contains('evidence-chart')) window.__b10ObserverTargets.add(target); return super.observe(target, options); }
      disconnect() { for (const target of this.targets) window.__b10ObserverTargets.delete(target); this.targets.clear(); super.disconnect(); }
    };
  });
  result.on('page', page => {
    page.on('pageerror', error => report.errors.push(error.message));
    page.on('requestfailed', request => { if (request.url().includes('/api/bots')) report.aborted.push({ path: new URL(request.url()).pathname, error: request.failure()?.errorText }); });
  });
  return result;
}
const capabilities = { process_discovery: { status: 'supported' }, resource_usage: { status: 'supported' }, logs: { status: 'supported' }, diagnostics: { status: 'supported' } };
const definitions = ['fixture', 'missing'].map(id => ({ id, name: `临时 Bot ${id}`, adapter_kind: 'generic', working_dir: '', log_root: 'logs', match_conditions: {}, capabilities }));
function history(id, query) {
  const end = Number(query.get('to')), start = Number(query.get('from'));
  const generation = { pid: 800, start_time_unix_seconds: Math.floor((end - 120_000) / 1000) };
  const sample = time => ({ bot_id: id, sampled_at_unix_ms: time, generation, association: { status: 'associated' },
    cgroup: id === 'missing' ? { status: 'unavailable', reason: 'permission_denied' } : { status: 'available', metrics: { sampled_at_unix_ms: time, cpu_percent: 250, memory_current_bytes: 32 * 1024 ** 2, memory_limit_bytes: null } },
    tree_rss_bytes: id === 'missing' ? null : 10 * 1024 ** 2, tree_rss_sampled_at_unix_ms: time,
    rss_accounting: { process_tree_sum: { shared_memory_may_be_counted_multiple_times: true } } });
  return { bot_id: id, from_unix_ms: start, to_unix_ms: end, sample_interval_ms: 30_000, truncated: true, dropped_samples: 2,
    records: id === 'missing' ? [] : [end - 90_000, end - 60_000, end - 30_000].map(time => ({ sampled_at_unix_ms: time, sample: sample(time) })),
    events: id === 'missing' ? [] : [{ at_unix_ms: end - 60_000, event: { bot_id: id, at_unix_ms: end - 60_000, kind: 'process_restarted', generation } }] };
}
async function fixtureChecks() {
  fixtureServer = createServer(async (request, response) => {
    try {
      const url = new URL(request.url, 'http://127.0.0.1');
      const name = url.pathname.startsWith('/assets/') ? url.pathname.slice(1) : 'index.html';
      if (name.includes('..')) { response.writeHead(400).end(); return; }
      response.setHeader('Content-Type', name.endsWith('.js') ? 'text/javascript' : name.endsWith('.css') ? 'text/css' : 'text/html');
      response.end(await fs.readFile(path.join(root, 'web/dist', name)));
    } catch { response.writeHead(404).end(); }
  });
  await new Promise((resolve, reject) => { fixtureServer.once('error', reject); fixtureServer.listen(0, '127.0.0.1', resolve); });
  const base = `http://127.0.0.1:${fixtureServer.address().port}`;
  const isolated = await context({ viewport: { width: 1440, height: 1000 } });
  await isolated.routeWebSocket('**/api/stream', () => {});
  let held = false, release, hold = false, fail = false, expire = false, batch = 0;
  const holdEvidence = new Set(), pendingEvidence = new Map();
  const queries = [];
  await isolated.route('**/api/**', async route => {
    const url = new URL(route.request().url());
    const respond = (data, status = 200) => route.fulfill({ status, contentType: 'application/json', body: JSON.stringify(status === 200 ? { schema_version: 1, data } : { schema_version: 1, error: { message: data } }) });
    if (url.pathname === '/api/session') return respond({ csrf_token: 'fixture' });
    if (url.pathname === '/api/health') return respond({ version: 'B10-fixture' });
    const id = url.pathname.split('/')[3];
    if (url.pathname === '/api/bots') return respond({ page: 1, per_page: 50, total: 2, total_pages: 1,
      bots: definitions.map(bot => ({ ...bot, runtime: history(bot.id, new URLSearchParams({ from: String(Date.now() - 120_000), to: String(Date.now()) })).records[0]?.sample ?? null })) });
    if (/\/api\/bots\/[^/]+$/.test(url.pathname)) return respond(definitions.find(bot => bot.id === id));
    if (url.searchParams.get('limit') === '8') return respond(history(id, url.searchParams));
    queries.push({ action: url.pathname.split('/').at(-1), query: Object.fromEntries(url.searchParams) });
    const action = url.pathname.split('/').at(-1);
    if (holdEvidence.delete(action)) await new Promise(resolve => pendingEvidence.set(action, resolve));
    if (expire) return respond('fixture expired', 401);
    if (fail) return respond('fixture storage busy', 503);
    if (hold && url.pathname.endsWith('/history')) {
      hold = false; held = true;
      await new Promise(resolve => { release = resolve; });
      try { return await respond(history(id, url.searchParams)); } catch { return; }
    }
    if (url.pathname.endsWith('/history')) return respond(history(id, url.searchParams));
    if (url.pathname.endsWith('/diagnose')) return respond({ bot_id: id, analyzed_at_unix_ms: Number(url.searchParams.get('to')), analysis_window: { from_unix_ms: Number(url.searchParams.get('from')), to_unix_ms: Number(url.searchParams.get('to')) }, observed_window: null, sample_interval_ms: 30_000,
      input_truncated: true, output_truncated: true, rules: [], unavailable_metrics: [{ metric: 'cgroup_memory_current', reason: 'missing_or_unavailable' }],
      findings: [{ kind: 'insufficient_evidence', severity: 'info', window: null, threshold: null, evidence: [{ kind: 'insufficient', metrics: [] }], omitted_evidence: 2 }] });
    if (url.pathname.endsWith('/logs')) {
      batch++;
      const lines = Array.from({ length: 200 }, (_, i) => ({ timestamp_unix_ms: Number(url.searchParams.get('until_unix_ms')) || null, text: `batch-${batch}-row-${i} <script>not executed</script>` }));
      return respond({ lines, returned_bytes: Buffer.byteLength(lines.map(line => line.text).join('')), scanned_bytes: 4 * 1024 ** 2, source_file_bytes: 8 * 1024 ** 3,
        truncated: true, rotated: true, appended_during_read: true, omitted_long_lines: 3, skipped_without_timestamp: 4 });
    }
    report.errors.push(`unexpected fixture API ${url.pathname}`); return respond('unexpected request', 500);
  });
  const page = await isolated.newPage();
  await page.goto(`${base}/bots?bot=fixture`); await settled(page);
  await page.getByText('资源历史或事件已截断', { exact: false }).waitFor();
  assert.match(await page.locator('.evidence-events').innerText(), /进程重启/);
  assert.match(await page.locator('.bot-evidence').innerText(), /输入已截断，输出已截断/);
  assert.match(await page.locator('.bot-evidence').innerText(), /cgroup 内存不可用：缺失或不可读取/);
  const historyQuery = queries.find(query => query.action === 'history').query;
  const diagnosisQuery = queries.find(query => query.action === 'diagnose').query;
  assert.equal(historyQuery.from, diagnosisQuery.from); assert.equal(historyQuery.to, diagnosisQuery.to);
  assert.equal(await page.locator('.evidence-chart canvas').count(), 1);
  ok('fixture: real route renders detail, shared history/diagnosis window, restart marker, missing metrics and all diagnosis truncation notices');
  await page.getByLabel('Bot 日志相对路径').fill('huge.log');
  for (let i = 1; i <= 6; i++) {
    await page.getByRole('button', { name: '读取日志', exact: true }).click(); await logged(page);
    assert.equal(await page.locator('.evidence-logs li').count(), 200);
    assert.match(await page.locator('.evidence-logs').innerText(), new RegExp(`batch-${i}-row-199`));
    if (i > 1) assert.doesNotMatch(await page.locator('.evidence-logs').innerText(), new RegExp(`batch-${i - 1}-row-`));
  }
  const logQuery = queries.find(query => query.action === 'logs').query;
  assert.equal(logQuery.since_unix_ms, historyQuery.from); assert.equal(logQuery.until_unix_ms, historyQuery.to);
  assert.equal(logQuery.tail_lines, '200'); assert.equal(logQuery.max_bytes, '65536');
  assert.match(await page.locator('.bot-evidence').innerText(), /发生轮转/);
  assert.match(await page.locator('.bot-evidence').innerText(), /3 条超长/);
  assert.match(await page.locator('.bot-evidence').innerText(), /4 条无可识别时间戳/);
  assert.equal(await page.locator('.evidence-logs script').count(), 0);
  await screenshot(page, 'fixture-desktop-1440.png');
  ok('fixture: six large-source log reads replace batches, stay at 200 lines / 64KiB, escape text, show scan/rotation/append/long-line/unknown-time omissions');
  await page.getByLabel('按查询窗口筛选日志').uncheck();
  assert.equal(await page.locator('.evidence-logs').count(), 0);
  await page.getByRole('button', { name: '读取日志', exact: true }).click(); await logged(page);
  assert.match(await page.locator('.bot-evidence').innerText(), /日志时间可能在查询窗口之外/);
  assert.equal(queries.at(-1).query.since_unix_ms, undefined);
  await page.getByLabel('Bot 证据时间范围').selectOption('custom');
  await page.getByLabel('Bot 证据开始时间').fill('2026-01-02T12:00'); await page.getByLabel('Bot 证据结束时间').fill('2026-01-01T12:00');
  await page.getByRole('button', { name: '查询证据', exact: true }).click();
  await page.getByRole('alert').filter({ hasText: '开始必须早于结束' }).waitFor();
  assert.equal(await page.locator('.evidence-logs').count(), 0);
  await page.getByLabel('Bot 证据时间范围').selectOption('60');
  await page.getByRole('button', { name: '查询证据', exact: true }).click(); await settled(page);
  const latestHistory = queries.filter(query => query.action === 'history').at(-1).query;
  assert.equal(Number(latestHistory.to) - Number(latestHistory.from), 3_600_000);
  ok('fixture: log-time opt-out is explicit, invalid ranges clear evidence, applying one-hour preset updates all queries');
  fail = true;
  await page.getByRole('button', { name: '查询证据', exact: true }).click(); await settled(page);
  assert.match(await page.locator('.bot-evidence').innerText(), /fixture storage busy/);
  assert.equal(await page.locator('.evidence-logs').count(), 0);
  fail = false;
  await page.getByRole('button', { name: '查询证据', exact: true }).click(); await settled(page);
  assert.equal(await page.locator('.bot-evidence [role="alert"]').count(), 0);
  ok('fixture: independent HTTP failures clear old evidence and query retries recover');
  hold = true; held = false;
  await page.getByRole('button', { name: '查询证据', exact: true }).click();
  await poll(() => held, 'fixture request was not held', 5000);
  const oldChart = await page.locator('.evidence-chart').elementHandle();
  await page.evaluate(() => { history.pushState({}, '', '/bots?bot=missing'); dispatchEvent(new PopStateEvent('popstate')); });
  await settled(page); release();
  await page.getByText('所选时间内没有资源采样。', { exact: true }).waitFor();
  assert.equal(await oldChart.evaluate(node => Boolean(node.getAttribute('_echarts_instance_'))), false);
  assert.equal(await page.evaluate(() => window.__b10ObserverTargets.size), 1);
  assert.equal(await page.locator('.evidence-logs').count(), 0);
  assert(report.aborted.some(row => row.path.endsWith('/history') && row.error.includes('ABORTED')));
  await delay(100);
  assert.match(await page.locator('.evidence-panel').first().innerText(), /不可用曲线/);
  ok('fixture: switching Bot aborts pending history, rejects late data, clears logs, disposes chart and disconnects old ResizeObserver');
  await page.setViewportSize({ width: 390, height: 844 });
  await screenshot(page, 'fixture-mobile-390.png');
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth), 390);
  await page.getByRole('link', { name: '返回 Bot 列表', exact: true }).click();
  await page.waitForFunction(() => !document.querySelector('.bot-evidence'));
  assert.equal(await page.evaluate(() => window.__b10ObserverTargets.size), 0);
  ok('fixture: 390px layout fits, returning to list removes the detail and releases chart observer');
  await page.goto(`${base}/bots?bot=fixture`); await settled(page);
  await page.getByLabel('Bot 日志相对路径').fill('huge.log');
  holdEvidence.add('logs'); holdEvidence.add('diagnose');
  await page.getByRole('button', { name: '查询证据', exact: true }).click();
  await poll(() => pendingEvidence.size === 2, 'log/diagnosis cancellation fixture was not held', 5000);
  await page.getByRole('link', { name: '返回 Bot 列表', exact: true }).click();
  await page.waitForFunction(() => !document.querySelector('.bot-evidence'));
  assert.equal(await page.evaluate(() => window.__b10ObserverTargets.size), 0);
  for (const resolve of pendingEvidence.values()) resolve();
  await poll(() => ['logs', 'diagnose'].every(action => report.aborted.some(row => row.path.endsWith(`/${action}`) && row.error.includes('ABORTED'))), 'leaving did not abort log and diagnosis requests', 5000);
  ok('fixture: leaving while logs and diagnosis are pending aborts both requests and releases the chart observer');
  await page.goto(`${base}/bots?bot=fixture`); await settled(page);
  expire = true;
  await page.getByRole('button', { name: '查询证据', exact: true }).click();
  await page.getByLabel('访问凭据', { exact: true }).waitFor();
  assert.equal(await page.locator('.bot-evidence').count(), 0);
  ok('fixture: 401 clears detail evidence and returns to login');
  await isolated.close();
  await new Promise(resolve => fixtureServer.close(resolve)); fixtureServer = undefined;
}
async function realChecks() {
  temporary = await fs.mkdtemp(path.join(os.tmpdir(), 'b10-bots-'));
  const config = path.join(temporary, 'config'), files = path.join(temporary, 'files'), data = path.join(temporary, 'data');
  await Promise.all([fs.mkdir(config), fs.mkdir(path.join(files, 'logs'), { recursive: true }), fs.mkdir(data), fs.mkdir(path.join(temporary, 'audit'))]);
  const ownedBinary = path.join(temporary, 'bot-vm-ops');
  await fs.copyFile(process.env.BOT_VM_BOTS_BINARY || path.join(root, 'target/debug/bot-vm-ops'), ownedBinary); await fs.chmod(ownedBinary, 0o755);
  report.binary_sha256 = createHash('sha256').update(await fs.readFile(ownedBinary)).digest('hex');
  const mockBinary = path.join(temporary, 'b10-mock');
  execFileSync('cc', ['-x', 'c', '-o', mockBinary, '-'], { input: '#include <unistd.h>\nint main(void) { for (;;) pause(); }\n', cwd: temporary });
  const startMock = () => spawn(mockBinary, [], { cwd: files, stdio: 'ignore' });
  mock = startMock();
  await fs.writeFile(path.join(config, 'bots.json'), JSON.stringify({ bots: [{ id: 'temporary', name: 'B10 临时模拟 Bot', adapter_kind: 'generic', working_dir: '', log_root: 'logs', match_conditions: { process_name: 'b10-mock' }, capabilities }] }));
  const logTime = Date.now() - 60_000;
  await fs.writeFile(path.join(files, 'logs/large.log'), Array.from({ length: 40_000 }, (_, i) => `${logTime} real-large-line-${i} ${'x'.repeat(150)}\n`).join('') + 'without timestamp\n');
  service = spawn(ownedBinary, ['serve', '--bind', '127.0.0.1:0', '--config-dir', config, '--data-dir', data, '--log-dir', path.join(temporary, 'audit'), '--file-root', files], { cwd: temporary, env: { ...process.env, XDG_CONFIG_HOME: config, XDG_DATA_HOME: data }, stdio: ['ignore', 'ignore', 'pipe'] });
  let serviceLog = '';
  service.stderr.on('data', chunk => { serviceLog += chunk.toString(); });
  await poll(() => {
    if (service.exitCode !== null) throw new Error(`temporary service exited ${service.exitCode}: ${serviceLog}`);
    return /listening on (http:\/\/[^\s]+)/.test(serviceLog);
  }, 'temporary service failed to listen', 15_000);
  const base = serviceLog.match(/listening on (http:\/\/[^\s]+)/)[1];
  assert.equal(await (await fetch(base)).text(), await fs.readFile(path.join(root, 'web/dist/index.html'), 'utf8'));
  const token = (await fs.readFile(path.join(config, 'token'), 'utf8')).trim();
  const api = async suffix => {
    const response = await fetch(`${base}/api/bots${suffix}`, { headers: { Authorization: `Bearer ${token}` } });
    assert.equal(response.status, 200); return (await response.json()).data;
  };
  await poll(async () => {
    report.association_probe = (await api('?page=1&per_page=50')).bots[0]?.runtime;
    if (mock.exitCode !== null || mock.signalCode !== null) throw new Error(`temporary mock exited: ${mock.exitCode}, ${mock.signalCode}`);
    return report.association_probe?.generation?.pid === mock.pid;
  }, 'temporary mock was not associated', 20_000);
  report.real_service = { pid: service.pid, mock_pid_before: mock.pid, isolated_data: true };
  const desktop = await context({ viewport: { width: 1440, height: 1000 } });
  const page = await desktop.newPage();
  await page.goto(`${base}/bots?bot=temporary`);
  await page.getByLabel('访问凭据', { exact: true }).fill(token);
  await page.getByRole('button', { name: '进入监控面板', exact: true }).click(); await settled(page);
  await page.getByLabel('Bot 日志相对路径').fill('large.log');
  for (let i = 0; i < 2; i++) {
    await page.getByRole('button', { name: '读取日志', exact: true }).click(); await logged(page);
    assert.equal(await page.locator('.evidence-logs li').count(), 200);
    assert.match(await page.locator('.evidence-logs').innerText(), /real-large-line-39999/);
  }
  assert.match(await page.locator('.bot-evidence').innerText(), /日志已截断/);
  assert.match(await page.locator('.bot-evidence').innerText(), /1 条无可识别时间戳/);
  assert.equal(await page.evaluate(() => document.documentElement.scrollWidth), 1440);
  await screenshot(page, 'real-desktop-before-restart.png');
  ok('real temporary service: authenticated detail, persisted samples and actual >6MiB log bounded to 200 lines / 64KiB on repeated reads');
  await stop(mock); mock = startMock();
  await poll(async () => {
    const end = Date.now();
    const result = await api(`/temporary/history?from=${end - 300_000}&to=${end}&limit=1000`);
    return result.events.some(row => row.event.kind === 'process_restarted' && row.event.generation?.pid === mock.pid);
  }, 'temporary restart event did not persist', 75_000);
  report.real_service.mock_pid_after = mock.pid;
  await page.getByRole('button', { name: '查询证据', exact: true }).click(); await settled(page);
  assert.match(await page.locator('.evidence-events').innerText(), new RegExp(`进程重启.*PID ${mock.pid}`));
  assert.match((await page.locator('[aria-label="诊断证据"]').allTextContents()).join('\n'), /进程重启/);
  await screenshot(page, 'real-desktop-after-restart.png');
  ok('real temporary service: mock process restart is persisted and shown by event timeline and server diagnosis in the same window');
  const mobile = await context({ ...devices['Pixel 7'], viewport: { width: 390, height: 844 } });
  const phone = await mobile.newPage();
  await phone.goto(`${base}/bots?bot=temporary`);
  await phone.getByLabel('访问凭据', { exact: true }).fill(token);
  await phone.getByRole('button', { name: '进入监控面板', exact: true }).tap(); await settled(phone);
  await phone.getByLabel('Bot 证据时间范围').selectOption('60');
  await phone.getByRole('button', { name: '查询证据', exact: true }).tap(); await settled(phone);
  await phone.getByLabel('Bot 日志相对路径').fill('large.log');
  await phone.getByRole('button', { name: '读取日志', exact: true }).tap(); await logged(phone);
  assert.equal(await phone.locator('.evidence-logs li').count(), 200);
  assert.equal(await phone.evaluate(() => document.documentElement.scrollWidth), 390);
  assert.match(await phone.locator('.evidence-events').innerText(), /进程重启/);
  await screenshot(phone, 'real-mobile-390.png');
  await phone.getByRole('link', { name: '返回 Bot 列表', exact: true }).tap();
  await phone.waitForFunction(() => !document.querySelector('.bot-evidence'));
  assert.equal(await phone.evaluate(() => window.__b10ObserverTargets.size), 0);
  ok('real temporary service: Pixel 7 touch emulation, one-hour filter, bounded logs, restart timeline, 390px width and return-to-list cleanup');
  await mobile.close(); await desktop.close();
  await stop(service); service = undefined; await stop(mock); mock = undefined;
  await fs.writeFile(path.join(output, 'temporary-service.log'), serviceLog);
}
(async () => {
  await fs.mkdir(output, { recursive: true });
  for (const file of sourcePaths) report.source_sha256[file] = createHash('sha256').update(await fs.readFile(path.join(root, file))).digest('hex');
  try {
    browser = await chromium.launch({ headless: true, ...(process.env.BOT_VM_BROWSER_CHANNEL ? { channel: process.env.BOT_VM_BROWSER_CHANNEL } : {}) });
    await fixtureChecks(); await realChecks();
    assert.deepEqual(report.errors, []);
    for (const file of sourcePaths) assert.equal(createHash('sha256').update(await fs.readFile(path.join(root, file))).digest('hex'), report.source_sha256[file], `source changed during browser check: ${file}`);
    report.outcome = 'pass';
  } catch (error) { report.failure = error.stack; console.error(error); process.exitCode = 1; }
  finally {
    await browser?.close();
    if (fixtureServer) await new Promise(resolve => fixtureServer.close(resolve));
    await stop(service); await stop(mock);
    if (temporary) await fs.rm(temporary, { recursive: true, force: true });
    report.finished_at = new Date().toISOString(); report.cleanup = { temporary_removed: true, browser_closed: true, owned_processes_stopped: true };
    await fs.writeFile(path.join(output, 'report.json'), JSON.stringify(report, null, 2) + '\n');
    console.log(`Report: ${path.join(output, 'report.json')}`);
  }
})();
