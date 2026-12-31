// Audits the public, redacted audit UI against a service rooted entirely in a temporary directory.
const fs = require('node:fs/promises');
const path = require('node:path');
const os = require('node:os');
const { spawn, execFileSync } = require('node:child_process');
const assert = require('node:assert/strict');

const delay = milliseconds => new Promise(resolve => setTimeout(resolve, milliseconds));

async function firstExisting(paths) {
  for (const candidate of paths) {
    try { await fs.access(candidate, fs.constants.X_OK); return candidate; }
    catch { /* Try the next local build output. */ }
  }
  throw new Error(`No runnable bot-vm-ops binary found. Checked: ${paths.join(', ')}`);
}

async function main() {
  const root = path.resolve(__dirname, '..');
  const binary = await firstExisting(process.env.BOT_VM_AUDIT_SMOKE_BINARY
    ? [path.resolve(process.env.BOT_VM_AUDIT_SMOKE_BINARY)]
    : [path.join(root, 'target/debug/bot-vm-ops'), path.join(root, 'target/release/bot-vm-ops')]);
  const webRequire = require('node:module').createRequire(path.join(root, 'web/package.json'));
  const forceLocale = async (target) => { await target.addInitScript(() => { localStorage.setItem('bot-vm-ops.locale', 'zh-CN'); }); };
const { chromium } = webRequire('playwright');
  const output = path.join(root, '.artifacts/task-loop/A03');
  const temporary = await fs.mkdtemp(path.join(os.tmpdir(), 'bot-vm-ops-audit-'));
  const home = path.join(temporary, 'home');
  const filesRoot = path.join(temporary, 'files');
  const dataRoot = path.join(temporary, 'data');
  const configRoot = path.join(temporary, 'config');
  const logRoot = path.join(temporary, 'logs');
  const tokenFile = path.join(temporary, 'credentials', 'token');
  const database = path.join(dataRoot, 'history.sqlite');
  const environment = {
    ...process.env,
    HOME: home,
    XDG_CONFIG_HOME: path.join(home, '.config'),
    XDG_DATA_HOME: path.join(home, '.local/share'),
    XDG_STATE_HOME: path.join(home, '.local/state'),
  };
  await Promise.all([home, filesRoot, dataRoot, configRoot, logRoot, path.dirname(tokenFile)].map(dir => fs.mkdir(dir, { recursive: true })));

  const child = spawn(binary, [
    'serve', '--bind', '127.0.0.1:0', '--token-file', tokenFile,
    '--history-db', database, '--file-root', filesRoot,
    '--data-dir', dataRoot, '--config-dir', configRoot, '--log-dir', logRoot,
  ], { cwd: temporary, env: environment, stdio: ['ignore', 'ignore', 'pipe'] });
  let browser;
  let page;
  let stderr = '';
  const auditResponses = [];
  let report = { outcome: 'fail', service_pid: child.pid, binary, checks: [], screenshots: [] };
  const outputFile = path.join(output, 'browser-audit-report.json');

  try {
    await fs.mkdir(output, { recursive: true });
    const base = await new Promise((resolve, reject) => {
      const timer = setTimeout(() => reject(new Error(`Service startup timed out. stderr: ${stderr}`)), 15_000);
      child.once('error', error => { clearTimeout(timer); reject(error); });
      child.once('exit', (code, signal) => {
        if (code !== null || signal) { clearTimeout(timer); reject(new Error(`Service exited before startup (code ${code}, signal ${signal}). stderr: ${stderr}`)); }
      });
      child.stderr.on('data', chunk => {
        stderr += chunk.toString();
        const match = stderr.match(/listening on (http:\/\/[^\s]+)/);
        if (match) { clearTimeout(timer); resolve(match[1]); }
      });
    });

    const readyBy = Date.now() + 15_000;
    let health;
    while (Date.now() < readyBy) {
      try {
        const response = await fetch(new URL('/api/health', base));
        health = (await response.json()).data;
        if (health.status === 'ready') break;
      } catch { /* Wait until the service accepts requests. */ }
      await delay(100);
    }
    assert.equal(health?.status, 'ready', 'temporary service should be ready');

    const privatePrefix = `private-audit-fixture-${process.pid}-${Date.now()}`;
    const privatePathSentinels = [
      `private-audit-source-dir-${process.pid}`,
      `private-audit-source-file-${process.pid}.txt`,
      `private-audit-destination-dir-${process.pid}`,
      `private-audit-destination-file-${process.pid}.txt`,
    ];
    const rawPathValues = {
      path: `/tmp/${privatePathSentinels[0]}/${privatePathSentinels[1]}`,
      destination: `/tmp/${privatePathSentinels[2]}/${privatePathSentinels[3]}`,
    };
    for (let index = 0; index <= 100; index++) {
      const name = `${privatePrefix}-${String(index).padStart(3, '0')}`;
      execFileSync(binary, ['files', 'mkdir', name, '--server', base, '--token-file', tokenFile, '--json'], {
        cwd: temporary, env: environment, stdio: ['ignore', 'pipe', 'pipe'], encoding: 'utf8',
      });
    }
    report.checks.push('101 directory operations created through the CLI inside a temporary authorized root');

    let delayFirstAudit = true;
    let failNextAudit = false;
    await fs.mkdir(output, { recursive: true });
    browser = await chromium.launch({ headless: true, ...(process.env.BOT_VM_BROWSER_CHANNEL ? { channel: process.env.BOT_VM_BROWSER_CHANNEL } : {}) });
    page = await browser.newPage({ viewport: { width: 1440, height: 1000 } });
    await forceLocale(page);
    page.on('pageerror', error => { report.page_error = error.message; });
    page.on('response', response => {
      if (new URL(response.url()).pathname === '/api/audit') auditResponses.push({ status: response.status(), url: response.url() });
    });
    await page.route('**/api/audit**', async route => {
      if (failNextAudit) {
        failNextAudit = false;
        await route.fulfill({ status: 503, contentType: 'application/json', body: JSON.stringify({ schema_version: 1, error: { code: 'fixture_unavailable', message: 'fixture audit unavailable' } }) });
        return;
      }
      if (delayFirstAudit) {
        delayFirstAudit = false;
        const response = await route.fetch();
        const payload = await response.json();
        if (response.ok && Array.isArray(payload.data?.items)) {
          payload.data.items = payload.data.items.map(item => ({ ...item, ...rawPathValues }));
        }
        await delay(900);
        try { await route.fulfill({ response, json: payload }); }
        catch { /* The browser may cancel the superseded request; the UI must still remain current. */ }
        return;
      }
      const response = await route.fetch();
      const payload = await response.json();
      if (response.ok && Array.isArray(payload.data?.items)) {
        payload.data.items = payload.data.items.map(item => ({ ...item, ...rawPathValues }));
      }
      await route.fulfill({ response, json: payload });
    });

    await page.goto(base, { waitUntil: 'networkidle' });
    await page.getByRole('heading', { name: '连接你的主机' }).waitFor();
    await page.getByLabel('访问凭据').fill((await fs.readFile(tokenFile, 'utf8')).trim());
    await page.getByRole('button', { name: '进入监控面板' }).click();
    await page.getByRole('button', { name: /操作审计/ }).click();
    await page.getByRole('heading', { name: '操作审计', exact: true }).waitFor();
    assert.equal(new URL(page.url()).searchParams.get('view'), 'audit', 'the audit view should survive a page reload at the SPA root');
    await page.getByRole('status').filter({ hasText: '正在加载审计记录' }).waitFor();

    await page.getByLabel('按操作筛选').selectOption('edit');
    await page.getByLabel('按结果筛选').selectOption('failure');
    await page.getByRole('button', { name: '查询', exact: true }).click();
    await page.getByText('此时间范围内没有符合条件的记录。').waitFor();
    await delay(1_000);
    assert.equal(await page.locator('.audit-table tbody tr').count(), 0, 'late response from the previous filter must not replace the active empty result');
    assert.equal(await page.getByText('此时间范围内没有符合条件的记录。').count(), 1);
    report.checks.push('superseded time/action/result filter response does not replace the newer empty result');

    await page.getByLabel('按操作筛选').selectOption('');
    await page.getByLabel('按结果筛选').selectOption('success');
    await page.getByRole('button', { name: '查询', exact: true }).click();
    await page.locator('.audit-table tbody tr').first().waitFor();
    assert.equal(await page.locator('.audit-table tbody tr').count(), 100, 'one screen of results is bounded to the requested page size');
    const firstPageText = await page.locator('.audit-table').innerText();
    assert.match(firstPageText, /创建目录/);
    assert.match(firstPageText, /成功/);
    assert(!firstPageText.includes(privatePrefix), 'the public list must not show the private path or folder name');
    assert(!firstPageText.includes('sequence'), 'the public list must not show storage sequence identifiers');
    const pathExposure = await page.locator('.audit-panel').evaluate(panel => {
      const titleText = [...panel.querySelectorAll('[title]')].map(element => element.getAttribute('title')).join('\n');
      const ariaText = [...panel.querySelectorAll('[aria-label]')].map(element => element.getAttribute('aria-label')).join('\n');
      return `${panel.innerText}\n${titleText}\n${ariaText}\n${panel.innerHTML}`;
    });
    for (const sentinel of privatePathSentinels) assert(!pathExposure.includes(sentinel), `raw path component leaked into the audit DOM: ${sentinel}`);
    assert.equal(await page.getByRole('cell', { name: '路径已隐藏' }).count(), 100, 'desktop accessible cell names should expose only the fixed redacted path summary');
    assert.equal(await page.locator('.audit-path').first().getAttribute('title'), '路径已隐藏');
    await page.getByRole('button', { name: '下一页审计记录' }).click();
    await page.getByText('第 2 页', { exact: false }).waitFor();
    assert.equal(await page.locator('.audit-table tbody tr').count(), 1, 'cursor pagination should fetch the remaining event without accumulating page one');
    await page.getByRole('button', { name: '上一页审计记录' }).click();
    await page.getByText('第 1 页', { exact: false }).waitFor();
    assert.equal(await page.locator('.audit-table tbody tr').count(), 100, 'returning to the previous page should replace, not append, results');
    report.checks.push('bounded 100-row cursor pagination replaces page contents on next and previous');

    await page.screenshot({ path: path.join(output, 'audit-desktop.png'), fullPage: true });
    report.screenshots.push('audit-desktop.png');
    await page.setViewportSize({ width: 390, height: 844 });
    await page.locator('.audit-cards').waitFor({ state: 'visible' });
    assert.equal(await page.locator('.audit-table-wrap').isVisible(), false, 'small screens should use readable event cards');
    assert.equal(await page.locator('.audit-cards .audit-card').count(), 100);
    assert.equal(await page.locator('.audit-cards .audit-path').count(), 100);
    for (const sentinel of privatePathSentinels) {
      assert(!(await page.locator('.audit-cards').innerText()).includes(sentinel), `mobile path summary exposed ${sentinel}`);
    }
    const mobileDimensions = await page.evaluate(() => ({ client: document.documentElement.clientWidth, scroll: document.documentElement.scrollWidth }));
    assert(mobileDimensions.scroll <= mobileDimensions.client + 1, `audit page should not overflow horizontally on mobile: ${JSON.stringify(mobileDimensions)}`);
    await page.screenshot({ path: path.join(output, 'audit-mobile.png'), fullPage: true });
    report.screenshots.push('audit-mobile.png');
    report.checks.push('390px mobile layout displays event cards, controls and pagination without horizontal overflow');
    report.checks.push('source and destination path directory/filename sentinels stay out of visible text, title, accessibility labels and rendered DOM');

    await page.reload({ waitUntil: 'networkidle' });
    await page.getByRole('heading', { name: '操作审计', exact: true }).waitFor();
    await page.locator('.audit-cards .audit-card').first().waitFor();
    report.checks.push('audit navigation remains selected after reloading the SPA root');

    failNextAudit = true;
    await page.getByLabel('按操作筛选').selectOption('edit');
    await page.getByRole('button', { name: '查询', exact: true }).click();
    await page.getByRole('alert').filter({ hasText: 'fixture audit unavailable' }).waitFor();
    await page.getByRole('button', { name: '重试' }).click();
    await page.getByText('此时间范围内没有符合条件的记录。').waitFor();
    report.checks.push('loading, failed request, retry and empty result states render');

    assert.equal(report.page_error, undefined, `browser reported an uncaught error: ${report.page_error}`);
    report.outcome = 'pass';
  } catch (error) {
    report.error = error instanceof Error ? error.message : String(error);
    report.audit_responses = auditResponses;
    report.failed_page_text = await page?.locator('body').innerText().catch(() => '') || '';
    await page?.screenshot({ path: path.join(output, 'audit-failure-debug.png'), fullPage: true }).catch(() => {});
    throw error;
  } finally {
    report.service_stderr = stderr.trim().split('\n').slice(-30);
    await fs.writeFile(outputFile, `${JSON.stringify(report, null, 2)}\n`);
    await browser?.close().catch(() => {});
    if (child.exitCode === null) child.kill('SIGTERM');
    await new Promise(resolve => {
      if (child.exitCode !== null) { resolve(); return; }
      const timer = setTimeout(() => { child.kill('SIGKILL'); resolve(); }, 3_000);
      child.once('exit', () => { clearTimeout(timer); resolve(); });
    });
    await fs.rm(temporary, { recursive: true, force: true });
  }
  process.stdout.write(`${JSON.stringify({ outcome: report.outcome, checks: report.checks, screenshots: report.screenshots, report: outputFile }, null, 2)}\n`);
}

main().catch(error => {
  process.stderr.write(`${error.stack || error}\n`);
  process.exitCode = 1;
});
