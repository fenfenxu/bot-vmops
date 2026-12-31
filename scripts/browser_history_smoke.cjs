const fs = require('node:fs/promises');
const path = require('node:path');
const os = require('node:os');
const net = require('node:net');
const { spawn } = require('node:child_process');
const assert = require('node:assert/strict');

function listen(port) {
  return new Promise((resolve, reject) => {
    const server = net.createServer();
    server.once('error', reject);
    server.listen(port, '127.0.0.1', () => server.close(error => error ? reject(error) : resolve()));
  });
}

async function freePort() {
  return new Promise((resolve, reject) => {
    const server = net.createServer();
    server.once('error', reject);
    server.listen(0, '127.0.0.1', () => {
      const { port } = server.address();
      server.close(error => error ? reject(error) : resolve(port));
    });
  });
}

function waitForOutput(child, matcher, timeoutMs, logs) {
  return new Promise((resolve, reject) => {
    let output = '';
    const timer = setTimeout(() => reject(new Error(`Timed out waiting for ${matcher}`)), timeoutMs);
    const onData = chunk => {
      const text = chunk.toString();
      logs.push(text);
      output += text;
      const match = output.match(matcher);
      if (match) { clearTimeout(timer); resolve(match[1]); }
    };
    child.stdout?.on('data', onData);
    child.stderr?.on('data', onData);
    child.once('error', error => { clearTimeout(timer); reject(error); });
    child.once('exit', code => {
      clearTimeout(timer);
      reject(new Error(`Process exited before ready (${code}): ${output}`));
    });
  });
}

async function stop(child) {
  if (!child || child.exitCode !== null || child.signalCode !== null) return;
  child.kill('SIGTERM');
  await Promise.race([
    new Promise(resolve => child.once('exit', resolve)),
    new Promise(resolve => setTimeout(resolve, 3000))
  ]);
  if (child.exitCode === null && child.signalCode === null) child.kill('SIGKILL');
}

async function main() {
  const root = path.resolve(__dirname, '..');
  const webRoot = path.join(root, 'web');
  const webRequire = require('node:module').createRequire(path.join(webRoot, 'package.json'));
  const forceLocale = async (target) => { await target.addInitScript(() => { localStorage.setItem('bot-vm-ops.locale', 'zh-CN'); }); };
const { chromium } = webRequire(process.env.BOT_VM_PLAYWRIGHT_MODULE || 'playwright');
  const binary = process.env.BOT_VM_BINARY || path.join(root, 'target', 'release', 'bot-vm-ops');
  await fs.access(binary);

  const stamp = new Date().toISOString().replaceAll(':', '-');
  const output = path.join(root, '.artifacts', 'task-loop', 'H09', `browser-${stamp}`);
  await fs.mkdir(output, { recursive: true });
  const temporary = await fs.mkdtemp(path.join(os.tmpdir(), 'bot-vm-ops-history-'));
  const tokenFile = path.join(temporary, 'token');
  const fileRoot = path.join(temporary, 'files');
  const dataDir = path.join(temporary, 'data');
  const logDir = path.join(temporary, 'logs');
  let webPort, webOrigin;
  const serviceLogs = [], viteLogs = [];
  const report = { outcome: 'fail', platform: process.platform, service_binary: binary, checks: [], screenshots: [], history_requests: [], history_responses: [] };
  let service, vite, browser, page;
  const consoleErrors = [], pageErrors = [];

  try {
    await Promise.all([fs.mkdir(fileRoot), fs.mkdir(dataDir), fs.mkdir(logDir)]);
    await listen(9876);
    webPort = await freePort();
    webOrigin = `http://127.0.0.1:${webPort}`;
    service = spawn(binary, ['serve', '--bind', '127.0.0.1:9876', '--web-origin', webOrigin,
      '--token-file', tokenFile, '--file-root', fileRoot, '--data-dir', dataDir, '--log-dir', logDir,
      '--history-db', path.join(dataDir, 'history.sqlite')], { cwd: temporary, stdio: ['ignore', 'ignore', 'pipe'] });
    const serviceReady = waitForOutput(service, /listening on (http:\/\/[^\s]+)/, 15_000, serviceLogs);
    const base = await serviceReady;
    report.service_url = base;

    const viteEntry = path.join(webRoot, 'node_modules', 'vite', 'bin', 'vite.js');
    vite = spawn(process.execPath, [viteEntry, '--host', '127.0.0.1', '--port', String(webPort), '--strictPort', '--configLoader', 'runner'],
      { cwd: webRoot, stdio: ['ignore', 'pipe', 'pipe'] });
    await waitForOutput(vite, /Local:\s+(http:\/\/[^\s]+)/, 15_000, viteLogs);

    const healthDeadline = Date.now() + 20_000;
    let health;
    do {
      const response = await fetch(new URL('/api/health', base));
      health = (await response.json()).data;
      if (health.status === 'ready') break;
      assert.equal(health.status, 'warming_up', 'temporary collector must not become unavailable');
      await new Promise(resolve => setTimeout(resolve, 250));
    } while (Date.now() < healthDeadline);
    assert.equal(health.status, 'ready', 'temporary collector must become ready');
    report.checks.push('temporary isolated service, database, token, and file root start successfully');

    browser = await chromium.launch({ headless: true, ...(process.env.BOT_VM_BROWSER_CHANNEL ? { channel: process.env.BOT_VM_BROWSER_CHANNEL } : {}) });
    page = await browser.newPage({ viewport: { width: 1440, height: 1100 } });
    await forceLocale(page);
    page.on('pageerror', error => pageErrors.push(error.message));
    page.on('console', message => { if (message.type() === 'error') consoleErrors.push(message.text()); });
    page.on('request', request => {
      const url = new URL(request.url());
      if (url.pathname === '/api/history') report.history_requests.push({ method: request.method(), url: `${url.pathname}${url.search}` });
    });
    page.on('response', response => {
      const url = new URL(response.url());
      if (url.pathname === '/api/history') report.history_responses.push({ status: response.status(), url: `${url.pathname}${url.search}` });
      if ((url.pathname === '/api/history' || url.pathname === '/api/processes') && response.status() >= 400) {
        consoleErrors.push(`${response.status()} ${url.pathname}${url.search}`);
      }
    });
    const login = await page.request.post(`${webOrigin}/api/session`, {
      headers: { Origin: webOrigin },
      data: { token: (await fs.readFile(tokenFile, 'utf8')).trim() }
    });
    assert.equal(login.status(), 200, 'temporary browser session should authenticate');
    await page.goto(webOrigin, { waitUntil: 'networkidle' });
    await page.getByRole('heading', { name: '实时总览', exact: true }).waitFor();
    const initialHistoryResponse = page.waitForResponse(response => response.url().includes('/api/history?') && new URL(response.url()).searchParams.get('object') === 'system');
    await page.getByRole('button', { name: '历史监控', exact: true }).click();
    await page.getByRole('heading', { name: '历史监控', exact: true }).waitFor();
    await page.getByLabel('历史对象').waitFor();
    await initialHistoryResponse;
    await page.waitForFunction(() => document.querySelector('.chart-panel') || document.querySelector('.history-empty'), null, { timeout: 20_000 });
    assert(report.history_requests.some(item => new URL(`http://127.0.0.1${item.url}`).searchParams.get('object') === 'system'), 'system history should query through the shared object endpoint');
    await page.screenshot({ path: path.join(output, 'history-desktop.png'), fullPage: true });
    report.screenshots.push('history-desktop.png');

    const beforeNetwork = report.history_requests.length;
    const networkResponse = page.waitForResponse(response => response.url().includes('/api/history?') && new URL(response.url()).searchParams.get('object') === 'network' && response.status() === 200);
    await page.getByLabel('历史对象').selectOption('network');
    await networkResponse;
    const resolutionResponse = page.waitForResponse(response => response.url().includes('/api/history?') && new URL(response.url()).searchParams.get('object') === 'network' && new URL(response.url()).searchParams.get('resolution') === '1m' && response.status() === 200);
    await page.getByLabel('历史分辨率').selectOption('1m');
    await resolutionResponse;
    assert(report.history_requests.slice(beforeNetwork).some(item => {
      const query = new URL(`http://127.0.0.1${item.url}`).searchParams;
      return query.get('object') === 'network' && query.get('resolution') === '1m';
    }), 'network resolution selection must update the query');
    const networkSelect = page.getByLabel('历史网卡');
    if (await networkSelect.count()) {
      const ids = await networkSelect.locator('option').evaluateAll(options => options.map(option => option.value).filter(Boolean));
      if (ids.length) {
        const selectedId = ids.at(-1);
        if (ids.length > 1) {
          const deviceResponse = page.waitForResponse(response => response.url().includes('/api/history?') && new URL(response.url()).searchParams.get('object') === 'network' && new URL(response.url()).searchParams.get('device_id') === selectedId && response.status() === 200);
          await networkSelect.selectOption(selectedId);
          await deviceResponse;
        }
        assert(report.history_requests.some(item => {
          const query = new URL(`http://127.0.0.1${item.url}`).searchParams;
          return query.get('object') === 'network' && query.get('device_id') === selectedId;
        }), 'network device identity must be sent to the history API');
      }
    }

    const sixHourResponse = page.waitForResponse(response => {
      if (!response.url().includes('/api/history?') || response.status() !== 200) return false;
      const query = new URL(response.url()).searchParams;
      return query.get('object') === 'network' && query.get('resolution') === '1m'
        && Number(query.get('to')) - Number(query.get('from')) === 6 * 3_600_000;
    });
    await page.getByRole('button', { name: '6 小时', exact: true }).click();
    await sixHourResponse;

    const diskResponse = page.waitForResponse(response => response.url().includes('/api/history?') && new URL(response.url()).searchParams.get('object') === 'disk' && response.status() === 200);
    await page.getByLabel('历史对象').selectOption('disk');
    await diskResponse;
    assert(report.history_requests.some(item => new URL(`http://127.0.0.1${item.url}`).searchParams.get('object') === 'disk'), 'disk object filter should reach the service');

    const processResponse = page.waitForResponse(response => response.url().includes('/api/history?') && new URL(response.url()).searchParams.get('object') === 'process' && response.status() === 200);
    await page.getByLabel('历史对象').selectOption('process');
    await processResponse;
    await page.getByLabel('历史进程').waitFor();
    await page.waitForFunction(() => [...document.querySelectorAll('[aria-label="历史进程"] option')].some(option => option.value), null, { timeout: 10_000 });
    await page.waitForFunction(() => {
      const select = document.querySelector('[aria-label="历史分辨率"]');
      return select?.value === '30s';
    });
    assert(report.history_requests.some(item => {
      const query = new URL(`http://127.0.0.1${item.url}`).searchParams;
      return query.get('object') === 'process' && query.get('resolution') === '30s' && query.has('pid') && query.has('start_time_unix_seconds');
    }), 'process query must use the fixed resolution and PID plus process start time');

    const refreshResponse = page.waitForResponse(response => response.url().includes('/api/history?') && new URL(response.url()).searchParams.get('object') === 'process' && response.status() === 200);
    await page.getByRole('button', { name: '刷新历史' }).click();
    await refreshResponse;
    await page.waitForFunction(() => document.querySelectorAll('.chart-panel').length === 2 || document.querySelector('.history-empty'), null, { timeout: 30_000 });
    assert.equal(await page.locator('.chart-panel').count(), 2, 'selected process identity should render CPU and RSS history');
    report.process_chart_count = await page.locator('.chart-panel').count();
    await page.setViewportSize({ width: 390, height: 844 });
    await page.waitForTimeout(250);
    const mobileScrollWidth = await page.evaluate(() => document.documentElement.scrollWidth);
    report.mobile_viewport = { width: 390, document_scroll_width: mobileScrollWidth };
    assert(mobileScrollWidth <= 390, 'history controls and charts must fit a 390px viewport');
    await page.screenshot({ path: path.join(output, 'history-mobile-390.png'), fullPage: true });
    report.screenshots.push('history-mobile-390.png');

    await page.getByRole('button', { name: '实时总览', exact: true }).click();
    const afterUnmount = report.history_requests.length;
    await page.waitForTimeout(10_500);
    assert.equal(report.history_requests.length, afterUnmount, 'history refresh interval must stop after leaving the page');
    report.requests_after_unmount = report.history_requests.length - afterUnmount;
    assert.deepEqual(pageErrors, [], 'browser page must not report uncaught errors');
    assert.deepEqual(consoleErrors, [], 'browser console and API responses must not report errors');
    report.page_errors = pageErrors;
    report.console_errors = consoleErrors;
    report.checks.push('system, network, disk, and process objects; device, time-range, and resolution filters; process PID/start-time identity; manual refresh');
    report.checks.push('selected process renders CPU and RSS charts; desktop and 390px screenshots; no horizontal overflow, console errors, failed history/process requests, or post-unmount polling');
    report.outcome = 'pass';
  } catch (error) {
    report.error = error instanceof Error ? `${error.message}\n${error.stack}` : String(error);
    report.console_errors = consoleErrors;
    report.page_errors = pageErrors;
    if (page) {
      report.page_text = await page.locator('body').innerText().catch(() => '');
      await page.screenshot({ path: path.join(output, 'failure.png'), fullPage: true }).catch(() => {});
      report.screenshots.push('failure.png');
    }
    throw error;
  } finally {
    await browser?.close().catch(() => {});
    await Promise.all([stop(vite), stop(service)]);
    report.service_logs = serviceLogs;
    report.vite_logs = viteLogs;
    await fs.writeFile(path.join(output, 'report.json'), `${JSON.stringify(report, null, 2)}\n`);
    await fs.rm(temporary, { recursive: true, force: true });
    console.log(`Browser history smoke report: ${path.relative(root, path.join(output, 'report.json'))} (${report.outcome})`);
  }
}

main().catch(error => {
  console.error(error);
  process.exitCode = 1;
});
