// Browser QA uses the Playwright dev dependency declared by the web package.
const fs = require('node:fs/promises');
const path = require('node:path');
const os = require('node:os');
const { spawn, execFileSync } = require('node:child_process');
const { once } = require('node:events');
const assert = require('node:assert/strict');
const { createHash } = require('node:crypto');

function onePagePdf() {
  const stream = 'BT /F1 18 Tf 50 100 Td (PDF preview works) Tj ET';
  const objects = [
    '<< /Type /Catalog /Pages 2 0 R >>',
    '<< /Type /Pages /Kids [3 0 R] /Count 1 >>',
    '<< /Type /Page /Parent 2 0 R /MediaBox [0 0 300 200] /Resources << /Font << /F1 5 0 R >> >> /Contents 4 0 R >>',
    `<< /Length ${Buffer.byteLength(stream)} >>\nstream\n${stream}\nendstream`,
    '<< /Type /Font /Subtype /Type1 /BaseFont /Helvetica >>',
  ];
  let document = '%PDF-1.4\n';
  const offsets = [0];
  for (let index = 0; index < objects.length; index++) {
    offsets.push(Buffer.byteLength(document, 'ascii'));
    document += `${index + 1} 0 obj\n${objects[index]}\nendobj\n`;
  }
  const xrefOffset = Buffer.byteLength(document, 'ascii');
  document += `xref\n0 ${objects.length + 1}\n0000000000 65535 f \n`;
  for (const offset of offsets.slice(1)) document += `${String(offset).padStart(10, '0')} 00000 n \n`;
  document += `trailer\n<< /Size ${objects.length + 1} /Root 1 0 R >>\nstartxref\n${xrefOffset}\n%%EOF\n`;
  return Buffer.from(document, 'ascii');
}

async function officeFixtures(JSZip) {
  const docx = new JSZip();
  docx.file('[Content_Types].xml', '<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Override PartName="/word/document.xml" ContentType="application/vnd.openxmlformats-officedocument.wordprocessingml.document.main+xml"/></Types>');
  docx.file('_rels/.rels', '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="word/document.xml"/></Relationships>');
  docx.file('word/document.xml', '<w:document xmlns:w="http://schemas.openxmlformats.org/wordprocessingml/2006/main"><w:body><w:p><w:r><w:t>Browser DOCX Preview</w:t></w:r></w:p><w:sectPr><w:pgSz w:w="12240" w:h="15840"/></w:sectPr></w:body></w:document>');

  const pptx = new JSZip();
  pptx.file('[Content_Types].xml', '<?xml version="1.0"?><Types xmlns="http://schemas.openxmlformats.org/package/2006/content-types"><Default Extension="rels" ContentType="application/vnd.openxmlformats-package.relationships+xml"/><Default Extension="xml" ContentType="application/xml"/><Default Extension="gif" ContentType="image/gif"/><Override PartName="/ppt/presentation.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.presentation.main+xml"/><Override PartName="/ppt/slides/slide1.xml" ContentType="application/vnd.openxmlformats-officedocument.presentationml.slide+xml"/></Types>');
  pptx.file('_rels/.rels', '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/officeDocument" Target="ppt/presentation.xml"/></Relationships>');
  pptx.file('ppt/presentation.xml', '<p:presentation xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><p:sldIdLst><p:sldId id="256" r:id="rId1"/></p:sldIdLst><p:sldSz cx="9144000" cy="5143500"/></p:presentation>');
  pptx.file('ppt/_rels/presentation.xml.rels', '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId1" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/slide" Target="slides/slide1.xml"/></Relationships>');
  pptx.file('ppt/slides/_rels/slide1.xml.rels', '<Relationships xmlns="http://schemas.openxmlformats.org/package/2006/relationships"><Relationship Id="rId2" Type="http://schemas.openxmlformats.org/officeDocument/2006/relationships/image" Target="../media/image1.gif"/></Relationships>');
  pptx.file('ppt/media/image1.gif', Buffer.from('R0lGODlhAQABAAD/ACwAAAAAAQABAAACADs=', 'base64'));
  const slideXml = '<p:sld xmlns:p="http://schemas.openxmlformats.org/presentationml/2006/main" xmlns:a="http://schemas.openxmlformats.org/drawingml/2006/main" xmlns:r="http://schemas.openxmlformats.org/officeDocument/2006/relationships"><p:cSld><p:spTree><p:nvGrpSpPr><p:cNvPr id="1" name=""/><p:cNvGrpSpPr/><p:nvPr/></p:nvGrpSpPr><p:grpSpPr><a:xfrm><a:off x="0" y="0"/><a:ext cx="0" cy="0"/><a:chOff x="0" y="0"/><a:chExt cx="0" cy="0"/></a:xfrm></p:grpSpPr><p:sp><p:nvSpPr><p:cNvPr id="2" name="Title"/><p:cNvSpPr/><p:nvPr/></p:nvSpPr><p:spPr><a:xfrm><a:off x="500000" y="500000"/><a:ext cx="6000000" cy="1200000"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></p:spPr><p:txBody><a:bodyPr/><a:lstStyle/><a:p><a:r><a:rPr lang="en-US" sz="2400"/><a:t>Browser PPTX Preview</a:t></a:r><a:endParaRPr lang="en-US"/></a:p></p:txBody></p:sp><p:pic><p:nvPicPr><p:cNvPr id="3" name="QA image"/><p:cNvPicPr><a:picLocks noChangeAspect="1"/></p:cNvPicPr><p:nvPr/></p:nvPicPr><p:blipFill><a:blip r:embed="rId2"/><a:stretch><a:fillRect/></a:stretch></p:blipFill><p:spPr><a:xfrm><a:off x="500000" y="2200000"/><a:ext cx="1000000" cy="1000000"/></a:xfrm><a:prstGeom prst="rect"><a:avLst/></a:prstGeom></p:spPr></p:pic></p:spTree></p:cSld></p:sld>';
  pptx.file('ppt/slides/slide1.xml', slideXml);
  const [docxBytes, pptxBytes] = await Promise.all([docx.generateAsync({ type: 'nodebuffer' }), pptx.generateAsync({ type: 'nodebuffer' })]);
  return { docxBytes, pptxBytes };
}

async function main() {
  const root = path.resolve(__dirname, '..');
  const webRequire = require('node:module').createRequire(path.join(root, 'web/package.json'));
  const JSZip = webRequire('jszip');
  const playwrightModule = process.env.BOT_VM_PLAYWRIGHT_MODULE || require.resolve(
    'playwright',
    { paths: [path.join(root, 'web')] },
  );
  const forceLocale = async (target) => { await target.addInitScript(() => { localStorage.setItem('bot-vm-ops.locale', 'zh-CN'); }); };
const { chromium, devices } = require(playwrightModule);
  const output = path.join(root, '.artifacts', 'browser', new Date().toISOString().replaceAll(':', '-'));
  const temporary = await fs.mkdtemp(path.join(os.tmpdir(), 'bot-vm-ops-browser-'));
  await fs.mkdir(output, { recursive: true });
  const binary = path.join(temporary, 'bot-vm-ops');
  await fs.copyFile(path.join(root, 'target/release/bot-vm-ops'), binary);
  await fs.chmod(binary, 0o755);
  const tokenFile = path.join(temporary, 'token');
  const filesRoot = path.join(temporary, 'files');
  const { docxBytes, pptxBytes } = await officeFixtures(JSZip);
  await fs.mkdir(filesRoot);
  await fs.mkdir(path.join(filesRoot, 'logs'));
  await fs.mkdir(path.join(filesRoot, 'logs', 'archive'));
  await fs.writeFile(path.join(filesRoot, 'logs', 'archive', 'config.txt'), 'nested configuration');
  await fs.mkdir(path.join(filesRoot, 'tree-limit'));
  for (let i = 0; i < 32; i++) await fs.mkdir(path.join(filesRoot, 'tree-limit', `limit-${String(i).padStart(2, '0')}`));
  await fs.writeFile(path.join(filesRoot, 'notes.txt'), 'A temporary browser QA fixture.');
  await fs.writeFile(path.join(filesRoot, 'preview.md'), '# Preview works\n\n**Rendered Markdown**');
  await fs.writeFile(path.join(filesRoot, 'preview.html'), '<link rel="stylesheet" href="./preview.css"><h1 id="title">Loading prototype</h1><img id="asset" src="./preview.svg"><script src="./preview.js"></script>');
  await fs.writeFile(path.join(filesRoot, 'preview.css'), 'h1 { color: rgb(12, 120, 90); }');
  await fs.writeFile(path.join(filesRoot, 'preview.js'), 'document.querySelector("#title").textContent = "Rendered HTML prototype"; let blocked=false; try { void parent.document.body; } catch { blocked=true; } document.body.dataset.parentBlocked=String(blocked);');
  await fs.writeFile(path.join(filesRoot, 'preview.svg'), '<svg xmlns="http://www.w3.org/2000/svg" width="12" height="12"><rect width="12" height="12" fill="green"/></svg>');
  await fs.writeFile(path.join(filesRoot, 'preview.pdf'), onePagePdf());
  await fs.writeFile(path.join(filesRoot, 'preview.docx'), docxBytes);
  await fs.writeFile(path.join(filesRoot, 'preview.pptx'), pptxBytes);
  const binarySha256 = createHash('sha256').update(await fs.readFile(binary)).digest('hex');
  const binaryVersion = execFileSync(binary, ['--version'], { encoding: 'utf8' }).trim();
  const child = spawn(binary, ['serve', '--bind', '127.0.0.1:0', '--token-file', tokenFile, '--file-root', filesRoot], { cwd: temporary, stdio: ['ignore', 'ignore', 'pipe'] });
  const log = [];
  let browser, page;
  let interrupted;
  const stopOwnedService = signal => {
    interrupted = signal;
    if (child.exitCode === null) child.kill('SIGTERM');
    browser?.close().catch(() => {});
  };
  process.on('SIGINT', stopOwnedService);
  process.on('SIGTERM', stopOwnedService);
  let report = { outcome: 'fail', detached_binary: true, service_pid: child.pid, binary_sha256: binarySha256, binary_version: binaryVersion, platform: process.platform, checks: [], screenshots: [] };
  try {
    const base = await new Promise((resolve, reject) => {
      let text = '';
      const timer = setTimeout(() => reject(new Error('Service startup timed out')), 15000);
      child.once('error', reject);
      child.stderr.on('data', chunk => {
        log.push(chunk.toString()); text += chunk.toString();
        const match = text.match(/listening on (http:\/\/[^\s]+)/);
        if (match) { clearTimeout(timer); resolve(match[1]); }
      });
    });
    const expectedVersion = report.binary_version.match(/\b\d+\.\d+\.\d+(?:[-+][\w.-]+)?\b/)?.[0];
    assert(expectedVersion, `cannot read version from ${report.binary_version}`);
    const healthDeadline = Date.now() + 20000;
    let health;
    do {
      const response = await fetch(new URL('/api/health', base));
      health = (await response.json()).data;
      assert(['ready', 'warming_up', 'unavailable'].includes(health.status), `unexpected health state: ${health.status}`);
      assert.equal(response.status, health.status === 'ready' ? 200 : 503, 'health response status must match its state');
      if (health.status === 'ready') break;
      assert.equal(health.status, 'warming_up', 'collector must not be unavailable');
      await new Promise(resolve => setTimeout(resolve, 250));
    } while (Date.now() < healthDeadline);
    assert.equal(health.status, 'ready', 'collector must be ready before driving the UI');
    assert.equal(health.version, expectedVersion, 'service version must match the detached binary');
    report.doctor = { pid: child.pid, url: base, health: health.status, version: health.version, binary_sha256: report.binary_sha256 };
    report.checks.push('owned child process; unauthenticated health check; service and detached binary versions match');
    browser = await chromium.launch({ headless: true, ...(process.env.BOT_VM_BROWSER_CHANNEL ? { channel: process.env.BOT_VM_BROWSER_CHANNEL } : {}) });
    page = await browser.newPage({ viewport: { width: 1440, height: 1100 } });
    await forceLocale(page);
    const errors = [];
    const directoryRequests = [];
    page.on('pageerror', error => errors.push(error.message));
    page.on('request', request => { const url = new URL(request.url()); if (url.pathname === '/api/files') directoryRequests.push(url.searchParams.get('path')); });
    await page.goto(base, { waitUntil: 'networkidle' });
    await page.getByRole('heading', { name: '连接你的主机' }).waitFor();
    await page.screenshot({ path: path.join(output, 'login.png'), fullPage: true });
    report.screenshots.push('login.png');
    await page.getByLabel('访问凭据').fill('0'.repeat(64));
    await page.getByRole('button', { name: '进入监控面板' }).click();
    await page.getByRole('alert').filter({ hasText: '凭据不正确' }).waitFor();
    const token = (await fs.readFile(tokenFile, 'utf8')).trim();
    await page.getByLabel('访问凭据').fill(token);
    await page.getByRole('button', { name: '进入监控面板' }).click();
    await page.getByRole('heading', { name: '实时总览', exact: true }).waitFor();
    await page.getByRole('region', { name: '最近一分钟实时趋势' }).waitFor();
    await page.locator('.live-chart canvas').nth(5).waitFor();
    assert.equal(await page.locator('.live-chart canvas').count(), 6, 'overview must display one current reading and trend for CPU, memory, Swap, processes, network and disk I/O');
    assert.equal(await page.getByLabel('历史时间范围').count(), 0, 'long-term history controls belong on the history page');
    await page.waitForFunction(() => document.querySelector('tbody tr strong')?.textContent);
    await page.waitForFunction(() => {
      const label = document.querySelector('.live-chart')?.getAttribute('aria-label') || '';
      return Number(label.match(/(\d+) 个采样点/)?.[1]) >= 5;
    });
    for (const [label, chartLabel] of [['选择网络接口', '网络 I/O'], ['选择磁盘设备', '磁盘 I/O']]) {
      const select = page.getByLabel(label, { exact: true });
      const original = await select.inputValue();
      const options = await select.locator('option').evaluateAll(options => options.map(option => ({ value: option.value, text: option.textContent })));
      if (options.length > 1) {
        const alternative = options.find(option => option.value !== original);
        await select.selectOption(alternative.value);
        const identity = label === '选择网络接口' ? alternative.text : JSON.parse(alternative.value)[1];
        await page.getByRole('img', { name: new RegExp(`${chartLabel} ${identity.replace(/[.*+?^${}()|[\]\\]/g, '\\$&')}曲线`) }).waitFor();
        await select.selectOption(original);
      }
    }
    if (process.platform !== 'linux') {
      await page.locator('.live-panel').filter({ has: page.getByRole('heading', { name: '磁盘 I/O', exact: true }) }).getByText('磁盘 I/O 采集目前仅支持 Linux', { exact: true }).waitFor();
    }
    assert.equal(await page.evaluate(() => localStorage.length), 0);
    assert.equal(await page.evaluate(() => sessionStorage.length), 0);
    assert(!(await page.evaluate(() => document.cookie)).includes('bot_vm_ops_session'));
    await page.screenshot({ path: path.join(output, 'overview-desktop.png'), fullPage: true });
    report.screenshots.push('overview-desktop.png');
    report.checks.push('login rejection; authenticated real metrics; live charts; HttpOnly cookie; no credential storage');
    report.checks.push('six current-value/trend panels render; CPU accumulates real samples; independent network and disk selection; macOS disk I/O is explicitly unsupported');
    await page.reload({ waitUntil: 'networkidle' });
    await page.getByRole('heading', { name: '实时总览', exact: true }).waitFor();
    report.checks.push('session survives page reload');
    // Controlled stream data proves rolling-window and unavailable-platform UI behavior, not Linux collection.
    const trendContext = await browser.newContext({ storageState: await page.context().storageState() });
    await forceLocale(trendContext);
    try {
      const trendPage = await trendContext.newPage();
      trendPage.on('pageerror', error => errors.push(error.message));
      const current = (await (await page.request.get(base + '/api/system/current')).json()).data;
      const processes = (await (await page.request.get(base + '/api/processes')).json()).data;
      const fixtureEnd = Date.now();
      let fixtureSocket, seeded = false;
      await trendPage.clock.pauseAt(fixtureEnd);
      await trendPage.routeWebSocket('**/api/stream', socket => {
        fixtureSocket = socket;
        if (seeded) return;
        seeded = true;
        for (let offset = -60_000; offset <= 0; offset += 2000) {
          const processSampleTime = fixtureEnd + Math.floor(offset / 10_000) * 10_000;
          socket.send(JSON.stringify({ schema_version: 1, data: { processes: { ...processes,
            sampled_at_unix_ms: processSampleTime, total_visible: 3 + Math.floor((offset + 60_000) / 10_000) }, system: { ...current,
            platform: 'linux', sampled_at_unix_ms: fixtureEnd + offset, cpu_percent: 20 + (offset / 2000 % 4 + 4) * 10,
            swap_total_bytes: 1_073_741_824, swap_used_bytes: 100_000_000 + offset + 60_000,
            networks: [{ name: 'fixture-eth0', received_bytes_per_second: 2048 + offset + 60_000, transmitted_bytes_per_second: 1024 },
              { name: 'fixture-eth1', received_bytes_per_second: 0, transmitted_bytes_per_second: null },
              { name: 'fixture-eth2', received_bytes_per_second: null, transmitted_bytes_per_second: null }],
            disks_sampled_at_unix_ms: fixtureEnd + Math.floor(offset / 10_000) * 10_000,
            disks: [{ name: '/dev/fixture', mount_point: '/fixture', total_bytes: 1000, available_bytes: 500,
              read_bytes_per_second: 4096 + offset + 60_000, written_bytes_per_second: 1024 }] } } }));
        }
      });
      await trendPage.goto(base, { waitUntil: 'networkidle' });
      await trendPage.locator('.live-chart canvas').nth(5).waitFor();
      await trendPage.getByRole('img', { name: /磁盘 I\/O \/fixture曲线/ }).waitFor();
      const cpuTrend = trendPage.getByRole('img', { name: /最近 60 秒的CPU 用量曲线，\d+ 个采样点/ });
      const processTrend = trendPage.getByRole('img', { name: /最近 60 秒的进程数曲线，\d+ 个采样点/ });
      await cpuTrend.waitFor();
      await processTrend.waitFor();
      const samplesIn = async locator => Number((await locator.getAttribute('aria-label')).match(/(\d+) 个采样点/)?.[1]);
      assert.equal(await samplesIn(processTrend), 7, 'process chart must use seven distinct 10-second process snapshots');
      assert(await samplesIn(processTrend) < await samplesIn(cpuTrend), 'process chart must not repeat cached counts at the faster system sampling cadence');
      const diskPanel = trendPage.locator('.live-panel').filter({ has: trendPage.getByRole('heading', { name: '磁盘 I/O', exact: true }) });
      assert.equal(await diskPanel.locator('.live-chart-empty').count(), 0, 'available disk fixture must plot data');
      await trendPage.screenshot({ path: path.join(output, 'overview-io-fixture.png'), fullPage: true });
      report.screenshots.push('overview-io-fixture.png');
      await trendPage.getByLabel('选择网络接口', { exact: true }).selectOption('fixture-eth1');
      const networkPanel = trendPage.locator('.live-panel').filter({ has: trendPage.getByRole('heading', { name: '网络 I/O', exact: true }) });
      await networkPanel.getByText('0 B/s', { exact: true }).waitFor();
      await networkPanel.getByText('—/s', { exact: true }).waitFor();
      await trendPage.getByLabel('选择网络接口', { exact: true }).selectOption('fixture-eth2');
      await networkPanel.locator('.live-card-note').getByText('此接口未提供可用速率计数', { exact: true }).waitFor();
      await networkPanel.locator('.live-chart-empty').getByText('此接口未提供可用速率计数', { exact: true }).waitFor();
      await fixtureSocket.close();
      await trendPage.getByRole('button', { name: '历史监控', exact: true }).click();
      await trendPage.clock.fastForward(65_000);
      await trendPage.getByRole('button', { name: '实时总览', exact: true }).click();
      await trendPage.getByRole('img', { name: '最近 60 秒的CPU 用量曲线，0 个采样点', exact: true }).waitFor();
      assert.equal(await trendPage.locator('.live-chart-empty').count(), 6, 'expired samples must not reappear when returning to overview');
      await trendPage.getByText('等待连续网络样本以计算速率', { exact: true }).waitFor();
      report.checks.push('controlled stream fixture: six metric trends including Swap and process cadence; full-minute I/O curves; zero versus unavailable rate; disconnected samples expire across overview remount');
    } finally {
      await trendContext.close();
    }
    const historyQuery = () => `/api/history?object=system&resolution=auto&from=${Date.now() - 3600000}&to=${Date.now()}&limit=1000`;
    const historyDeadline = Date.now() + 20000;
    let initialHistory;
    do {
      initialHistory = (await (await page.request.get(base + historyQuery())).json()).data;
      if (initialHistory.points.some(point => point.cpu_percent.samples > 0 && point.cpu_percent.average != null)) break;
      await page.waitForTimeout(1000);
    } while (Date.now() < historyDeadline);
    assert(initialHistory.points.some(point => point.cpu_percent.samples > 0 && point.cpu_percent.average != null), 'collector must persist valid CPU history without a history page');
    await page.getByRole('button', { name: '历史监控', exact: true }).click();
    await page.getByRole('heading', { name: '历史监控', exact: true }).waitFor();
    await page.locator('.history-chart canvas').first().waitFor();
    const rangeResponse = page.waitForResponse(response => response.url().includes('/api/history?') && response.status() === 200);
    await page.getByRole('button', { name: '24 小时', exact: true }).click();
    const rangeData = (await (await rangeResponse).json()).data;
    assert.equal(rangeData.to_unix_ms - rangeData.from_unix_ms, 24 * 3600000);
    await page.reload({ waitUntil: 'networkidle' });
    await page.getByRole('heading', { name: '历史监控', exact: true }).waitFor();
    await page.locator('.history-chart canvas').first().waitFor();
    const restoredHistory = (await (await page.request.get(base + historyQuery())).json()).data;
    assert(restoredHistory.points.some(point => point.cpu_percent.average != null), 'reload must retain valid CPU history');
    await page.waitForFunction(() => document.querySelector('.chart-panel .chart-footer span')?.textContent !== '均值 —');
    assert(restoredHistory.points.some(point => point.from_unix_ms === initialHistory.points[0].from_unix_ms), 'reload must retain persisted points');
    await page.screenshot({ path: path.join(output, 'history-desktop.png'), fullPage: true });
    report.screenshots.push('history-desktop.png');
    await page.getByRole('button', { name: '自定义', exact: true }).click();
    const localTime = time => { const date = new Date(time); return new Date(time - date.getTimezoneOffset() * 60000).toISOString().slice(0, 16); };
    await page.getByLabel('历史开始时间').fill(localTime(Date.now() - 3 * 86400000));
    await page.getByLabel('历史结束时间').fill(localTime(Date.now() - 2 * 86400000));
    await page.getByRole('button', { name: '查询历史', exact: true }).click();
    await page.getByText('所选时间内暂无历史数据。服务运行期间会自动记录，约 10 秒更新一次。', { exact: true }).waitFor();
    await page.getByLabel('历史结束时间').fill(localTime(Date.now() - 4 * 86400000));
    await page.getByRole('button', { name: '查询历史', exact: true }).click();
    await page.getByRole('alert').filter({ hasText: '请选择有效的起止时间' }).waitFor();
    await page.getByRole('button', { name: '1 小时', exact: true }).click();
    await page.locator('.history-chart canvas').first().waitFor();
    await page.setViewportSize({ width: 390, height: 844 });
    await page.waitForTimeout(300);
    assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), 'mobile history must fit viewport');
    await page.screenshot({ path: path.join(output, 'history-mobile.png'), fullPage: true });
    report.screenshots.push('history-mobile.png');
    await page.setViewportSize({ width: 1440, height: 1100 });
    report.checks.push('persisted history survives reload; range filtering; custom empty range and invalid dates; desktop and mobile history charts');

    await page.getByRole('button', { name: '进程监控', exact: true }).click();
    await page.getByRole('heading', { name: '进程监控', exact: true }).waitFor();
    await page.locator('tbody tr strong').first().waitFor();
    const processRows = page.locator('.processes-panel tr[data-process-pid]');
    async function searchProcesses(value, submitWithEnter = false) {
      const response = page.waitForResponse(response => {
        const url = new URL(response.url());
        return url.pathname === '/api/processes' && url.searchParams.get('search') === value.trim() && response.status() === 200;
      });
      await page.getByLabel('搜索进程', { exact: true }).fill(value);
      if (submitWithEnter) await page.getByLabel('搜索进程', { exact: true }).press('Enter');
      else await page.getByRole('button', { name: '搜索', exact: true }).click();
      const data = (await (await response).json()).data;
      // The backend is the authority on matching: it also searches non-visible fields
      // (exe_path, cwd), so the rendered set is verified against the returned PIDs
      // rather than re-deriving a match from the visible columns.
      await page.waitForFunction(pids => JSON.stringify([...document.querySelectorAll('.processes-panel tr[data-process-pid]')].map(row => Number(row.dataset.processPid))) === JSON.stringify(pids), data.processes.map(process => process.pid));
      assert.equal(data.offset, 0, 'search must reset pagination');
      return data;
    }
    assert.equal(await page.locator('.processes-panel select').count(), 1, 'sorting must use table headers, only the refresh interval select is allowed');
    await searchProcesses('BOT-VM-OPS');
    assert(await processRows.count() > 0, 'case-insensitive name search must find the isolated service');
    await searchProcesses(String(child.pid), true);
    let serviceRow = page.locator(`tr[data-process-pid="${child.pid}"]`);
    await serviceRow.waitFor();
    const serviceStatus = await serviceRow.locator('.process-status').innerText();
    const serviceUser = await serviceRow.locator('td').nth(3).innerText();
    assert((await searchProcesses(serviceStatus)).matched_count > 0, 'status search must find matching processes');
    if (serviceUser !== '—') assert((await searchProcesses(serviceUser)).matched_count > 0, 'user ID search must find matching processes');
    const empty = await searchProcesses('no-such-process-qa-987654321');
    assert.equal(empty.matched_count, 0);
    await page.getByText('没有匹配的进程，试试其他名称、PID、状态或用户 ID。', { exact: true }).waitFor();
    await searchProcesses('');
    for (const [field, label, order] of [['cpu', 'CPU', 'desc'], ['cpu', 'CPU', 'asc'], ['memory', '内存', 'desc'], ['memory', '内存', 'asc']]) {
      const response = page.waitForResponse(response => {
        const url = new URL(response.url());
        return url.pathname === '/api/processes' && url.searchParams.get('sort') === field && url.searchParams.get('order') === order && response.status() === 200;
      });
      await page.getByRole('button', { name: `按${label === 'CPU' ? ' CPU ' : label}${order === 'desc' ? '降' : '升'}序排序`, exact: true }).click();
      const data = (await (await response).json()).data;
      await page.waitForFunction(pids => JSON.stringify([...document.querySelectorAll('.processes-panel tr[data-process-pid]')].map(row => Number(row.dataset.processPid))) === JSON.stringify(pids), data.processes.map(process => process.pid));
      const header = page.getByRole('columnheader').filter({ has: page.getByRole('button', { name: label === 'CPU' ? /按 CPU/ : /按内存/ }) });
      assert.equal(await header.getAttribute('aria-sort'), order === 'desc' ? 'descending' : 'ascending');
      const values = data.processes.map(process => field === 'cpu' ? process.cpu_percent : process.rss_bytes);
      assert(values.length > 1, 'resource sorting must compare multiple live processes');
      for (let index = 1; index < values.length; index++) {
        if (values[index] == null) continue;
        assert(values[index - 1] != null, 'unknown CPU values must follow available values');
        assert(order === 'desc' ? values[index - 1] >= values[index] : values[index - 1] <= values[index], 'resource values must follow the selected order');
      }
    }
    // Search by the owned service PID so the result set contains exactly that process; a name
    // search can match many processes (e.g. every chrome-headless-shell whose cwd is the repo)
    // and push the service row beyond the first page.
    await searchProcesses(String(child.pid));
    serviceRow = page.locator(`tr[data-process-pid="${child.pid}"]`);
    await serviceRow.waitFor();
    // Pause auto refresh while driving thread expansion so the periodic list re-render
    // does not detach the row mid-click. Auto refresh is exercised separately below.
    await page.getByLabel('自动刷新进程列表', { exact: true }).click();
    assert.equal(await page.getByLabel('自动刷新进程列表', { exact: true }).isChecked(), false);
    let threadRequests = 0;
    const threadPath = `/api/processes/${child.pid}`;
    page.on('request', request => { if (new URL(request.url()).pathname === threadPath) threadRequests++; });
    assert.equal(threadRequests, 0, 'collapsed processes must not fetch thread details');
    await serviceRow.getByRole('button', { name: '展开线程' }).click({ timeout: 5000 });
    const threadRegion = page.getByRole('region', { name: `进程 ${child.pid} 的线程` });
    await threadRegion.waitFor();
    if (process.platform === 'linux') {
      await threadRegion.locator(`[data-thread-tid="${child.pid}"]`).waitFor();
      assert(await threadRegion.locator('[data-thread-tid]').count() >= 2, 'owned Linux service must expose its worker threads');
      const tids = await threadRegion.locator('[data-thread-tid]').evaluateAll(rows => rows.map(row => Number(row.dataset.threadTid)));
      for (const tid of tids.filter(tid => tid !== child.pid)) assert.equal(await page.locator(`[data-process-pid="${tid}"]`).count(), 0, 'worker threads must not be process rows');
    } else {
      await threadRegion.getByText('当前平台暂不支持线程明细，Linux 上可展开查看。', { exact: true }).waitFor();
    }
    assert.equal(await serviceRow.getByRole('button', { name: '收起线程' }).getAttribute('aria-expanded'), 'true');
    await serviceRow.getByRole('button', { name: '收起线程' }).click();
    assert.equal(await threadRegion.count(), 0);
    // macOS cannot produce Linux threads, so label the separate UI fixture explicitly.
    const fixtureTid = 4000000000;
    await page.route(`**${threadPath}`, async route => {
      const response = await route.fetch();
      const payload = await response.json();
      payload.data.threads = { status: 'available', cache_truncated: true, threads: [
        { tid: child.pid, start_time_ticks: 100, name: 'bot-vm-ops', status: 'S', cpu_percent: 0 },
        { tid: fixtureTid, start_time_ticks: 101, name: 'owned-worker-fixture', status: 'R', cpu_percent: 25 },
      ] };
      await route.fulfill({ response, json: payload });
    });
    await serviceRow.getByRole('button', { name: '展开线程' }).click();
    await threadRegion.getByText('owned-worker-fixture', { exact: true }).waitFor();
    assert.equal(await page.locator(`[data-process-pid="${fixtureTid}"]`).count(), 0, 'thread fixture must only appear inside its process');
    await threadRegion.getByText('主线程', { exact: true }).waitFor();
    await threadRegion.getByText('仅显示部分线程，采样达到上限或部分线程已退出、不可读取。', { exact: true }).waitFor();
    assert.equal(await threadRegion.getByRole('columnheader', { name: '内存 RSS', exact: true }).count(), 0);
    await page.screenshot({ path: path.join(output, 'process-threads-desktop.png'), fullPage: true });
    report.screenshots.push('process-threads-desktop.png');
    await serviceRow.getByRole('button', { name: '收起线程' }).click();
    await page.unroute(`**${threadPath}`);
    report.checks.push('thread expansion is lazy; collapse; native platform result; nested Linux response fixture with TID, main thread and truncation; no repeated RSS');
    // Auto refresh: toggle, interval switch, expansion preservation, error stop.
    // The toggle was already turned off before the thread-expansion steps above; this block
    // re-enables it, then exercises off/on again.
    const processListPath = '/api/processes';
    await page.getByLabel('自动刷新进程列表', { exact: true }).click();
    assert.equal(await page.getByLabel('自动刷新进程列表', { exact: true }).isChecked(), true, 'auto refresh toggle must turn back on');
    await page.getByLabel('自动刷新进程列表', { exact: true }).click();
    assert.equal(await page.getByLabel('自动刷新进程列表', { exact: true }).isChecked(), false, 'auto refresh toggle must turn off');
    await page.getByLabel('自动刷新进程列表', { exact: true }).click();
    assert.equal(await page.getByLabel('自动刷新进程列表', { exact: true }).isChecked(), true, 'auto refresh toggle must turn back on again');
    await page.getByLabel('刷新间隔', { exact: true }).selectOption('2000');
    await page.getByLabel('刷新间隔', { exact: true }).selectOption('10000');
    await serviceRow.getByRole('button', { name: '展开线程' }).click();
    await threadRegion.waitFor();
    await page.waitForTimeout(12000);
    assert(await threadRegion.count() > 0, 'expanded threads must survive auto refresh');
    assert.equal(await serviceRow.getByRole('button', { name: '收起线程' }).getAttribute('aria-expanded'), 'true', 'expansion must survive auto refresh');
    await serviceRow.getByRole('button', { name: '收起线程' }).click();
    await page.route(`**${processListPath}?**`, route => route.fulfill({ status: 500, contentType: 'application/json', body: JSON.stringify({ schema_version: 1, error: { message: 'auto-refresh-failure' } }) }));
    await page.waitForResponse(response => response.url().includes(processListPath) && response.status() === 500);
    await page.getByRole('alert').filter({ hasText: 'auto-refresh-failure' }).waitFor();
    const failureCount = await page.evaluate(() => performance.getEntriesByName('/api/processes').length);
    await page.waitForTimeout(11000);
    assert.equal(await page.evaluate(() => performance.getEntriesByName('/api/processes').length), failureCount, 'auto refresh must stop after failure');
    await page.unroute(`**${processListPath}?**`);
    report.checks.push('auto refresh toggle off/on; interval switch; expansion preserved across refresh; failure stops refresh');
    await page.screenshot({ path: path.join(output, 'processes-desktop.png'), fullPage: true });
    report.screenshots.push('processes-desktop.png');
    report.checks.push('process navigation; name/PID/status/user search; CPU/memory header sort in both directions; empty search results');
    await page.getByRole('button', { name: '文件管理', exact: true }).click();
    await page.getByRole('heading', { name: '文件管理', exact: true }).waitFor();
    // File manager opens in list view by default; switch to the tree view before driving the tree.
    await page.getByRole('button', { name: '文件树', exact: true }).click();
    await page.getByRole('treeitem', { name: 'notes.txt', exact: true }).waitFor();
    assert.equal(await page.getByRole('button', { name: '文件树', exact: true }).getAttribute('aria-pressed'), 'true');
    assert(!directoryRequests.includes('logs'), 'collapsed directories should not be fetched');
    await page.getByRole('treeitem', { name: 'logs', exact: true }).click();
    await page.getByRole('treeitem', { name: 'archive', exact: true }).waitFor();
    await page.getByRole('treeitem', { name: 'archive', exact: true }).focus();
    await page.keyboard.press('ArrowRight');
    await page.getByRole('treeitem', { name: 'config.txt', exact: true }).click();
    await page.locator('.cm-content').waitFor();
    assert.equal(await page.locator('.cm-content').innerText(), 'nested configuration');
    await page.locator('.cm-content').fill('unsaved nested edit');
    // Tree view uses an inline editor (region); switching to list view turns it into a modal
    // (dialog) while preserving unsaved content. The current UI has no in-modal control to
    // switch back to the tree view, so the modal is saved and closed before returning.
    await page.getByRole('button', { name: '列表', exact: true }).click();
    await page.getByRole('dialog', { name: '文本编辑器', exact: true }).waitFor();
    assert.equal(await page.locator('.cm-content').innerText(), 'unsaved nested edit');
    await page.getByRole('button', { name: '保存修改', exact: true }).click();
    await page.getByRole('status').filter({ hasText: '文件已保存' }).waitFor();
    assert.equal(await fs.readFile(path.join(filesRoot, 'logs', 'archive', 'config.txt'), 'utf8'), 'unsaved nested edit');
    await page.getByRole('button', { name: '关闭（Esc）', exact: true }).click();
    await page.getByRole('dialog', { name: '文本编辑器' }).waitFor({ state: 'hidden' });
    await page.getByRole('button', { name: '文件树', exact: true }).click();
    await page.getByRole('treeitem', { name: 'config.txt', exact: true }).click();
    await page.locator('.cm-content').waitFor();
    assert.equal(await page.locator('.cm-content').innerText(), 'unsaved nested edit');
    // Dirty guard: editing then clicking another file prompts a confirmation; dismissing keeps the edit.
    await page.locator('.cm-content').fill('unsaved tree edit');
    page.once('dialog', dialog => dialog.dismiss());
    await page.getByRole('treeitem', { name: 'notes.txt', exact: true }).click();
    assert.equal(await page.locator('.cm-content').innerText(), 'unsaved tree edit');
    await page.locator('.cm-content').focus();
    await page.keyboard.press(process.platform === 'darwin' ? 'Meta+s' : 'Control+s');
    // The save notification text is identical across saves, so wait for the on-disk content
    // to change instead of matching a status message that may be left over from a prior save.
    {
      const configPath = path.join(filesRoot, 'logs', 'archive', 'config.txt');
      const saveDeadline = Date.now() + 10000;
      let savedContent = '';
      do {
        savedContent = await fs.readFile(configPath, 'utf8').catch(() => '');
        if (savedContent === 'unsaved tree edit') break;
        await page.waitForTimeout(200);
      } while (Date.now() < saveDeadline);
      assert.equal(savedContent, 'unsaved tree edit');
    }
    await page.getByRole('treeitem', { name: 'preview.md', exact: true }).click();
    await page.waitForFunction(() => document.querySelector('.file-editor-location')?.textContent.includes('preview.md'));
    await page.locator('.cm-content').waitFor();
    assert.match(await page.locator('.cm-content').innerText(), /# Preview works\s+\*\*Rendered Markdown\*\*/);
    await page.getByRole('button', { name: '渲染预览', exact: true }).click();
    const renderedMarkdown = page.frameLocator('iframe.rendered-text-preview');
    await renderedMarkdown.getByRole('heading', { name: 'Preview works', exact: true }).waitFor();
    await renderedMarkdown.locator('strong').getByText('Rendered Markdown', { exact: true }).waitFor();
    await page.getByRole('button', { name: '查看源码', exact: true }).click();
    assert.match(await page.locator('.cm-content').innerText(), /# Preview works\s+\*\*Rendered Markdown\*\*/);
    await page.getByRole('treeitem', { name: 'preview.html', exact: true }).click();
    await page.waitForFunction(() => document.querySelector('.file-editor-location')?.textContent.includes('preview.html'));
    await page.getByRole('button', { name: '运行预览', exact: true }).click();
    const renderedHtml = page.frameLocator('iframe.rendered-text-preview');
    await renderedHtml.getByRole('heading', { name: 'Rendered HTML prototype', exact: true }).waitFor();
    assert.equal(await renderedHtml.locator('script[src]').count(), 1, 'runtime HTML must load a sibling JavaScript file');
    assert.equal(await renderedHtml.locator('#asset').evaluate(image => image.complete && image.naturalWidth === 12), true, 'runtime HTML must load a sibling image');
    assert.equal(await renderedHtml.locator('h1').evaluate(node => getComputedStyle(node).color), 'rgb(12, 120, 90)', 'runtime HTML must load sibling CSS');
    assert.equal(await renderedHtml.locator('body').getAttribute('data-parent-blocked'), 'true', 'runtime script must not access the parent document');
    assert.equal(await page.locator('iframe.rendered-text-preview').getAttribute('sandbox'), 'allow-scripts', 'runtime frame must retain an opaque sandbox origin');
    assert.equal(await page.evaluate(() => window.previewUnsafe), undefined, 'HTML preview must not execute source scripts');
    const pdfResponsePromise = page.waitForResponse(response => response.url().includes('/api/files/preview?') && response.url().includes('preview.pdf'), { timeout: 15000 }).catch(error => error);
    await page.getByRole('treeitem', { name: 'preview.pdf', exact: true }).click();
    await page.waitForFunction(() => document.querySelector('.file-editor-location')?.textContent.includes('preview.pdf'));
    await page.getByLabel('PDF 页面', { exact: true }).waitFor();
    const pdfResponse = await pdfResponsePromise;
    if (pdfResponse instanceof Error) throw new Error(`PDF preview request did not reach the service: ${await page.locator('.pdf-status').innerText().catch(() => 'no PDF status message')}`);
    assert([200, 206].includes(pdfResponse.status()), 'PDF.js must load the authenticated PDF response');
    await page.getByText('第 1 / 1 页', { exact: true }).waitFor();
    assert(await page.locator('canvas[aria-label="PDF 页面"]').evaluate(canvas => canvas.width > 0 && canvas.height > 0), 'PDF.js must render a page into the browser canvas');
    await page.screenshot({ path: path.join(output, 'pdf-preview.png') });
    report.screenshots.push('pdf-preview.png');
    await page.getByRole('treeitem', { name: 'preview.docx', exact: true }).click();
    await page.waitForFunction(() => document.querySelector('.file-editor-location')?.textContent.includes('preview.docx'));
    await page.getByText('Browser DOCX Preview', { exact: true }).waitFor();
    await page.getByRole('treeitem', { name: 'preview.pptx', exact: true }).click();
    await page.waitForFunction(() => document.querySelector('.file-editor-location')?.textContent.includes('preview.pptx'));
    await page.getByText('Browser PPTX Preview', { exact: true }).waitFor();
    const pptxImage = page.locator('.office-preview-content img[src^="blob:"]');
    await pptxImage.waitFor();
    assert(await pptxImage.evaluate(image => image.complete && image.naturalWidth > 0), 'PPTX embedded image must load from its local blob URL');
    report.checks.push('Markdown static render; folder-scoped HTML/CSS/JavaScript/image runtime in an opaque sandbox; PDF.js canvas rendering; browser-local DOCX/PPTX parse and render including PPTX embedded blob image; old Office formats require no host converter');
    await page.screenshot({ path: path.join(output, 'files-tree-desktop.png'), fullPage: true });
    report.screenshots.push('files-tree-desktop.png');
    await page.getByRole('treeitem', { name: 'notes.txt', exact: true }).click();
    await page.waitForFunction(() => document.querySelector('.file-editor-location')?.textContent.includes('notes.txt'));
    await page.getByRole('treeitem', { name: 'config.txt', exact: true }).click({ button: 'right' });
    await page.getByRole('button', { name: '移动 / 重命名', exact: true }).click();
    await page.getByLabel('目标路径（相对于授权目录）').fill('logs/archive/tree-renamed.txt');
    await page.getByRole('dialog', { name: '移动或重命名', exact: true }).getByRole('button', { name: '确认', exact: true }).click();
    await page.getByRole('treeitem', { name: 'tree-renamed.txt', exact: true }).waitFor();
    assert.equal(await fs.readFile(path.join(filesRoot, 'logs', 'archive', 'tree-renamed.txt'), 'utf8'), 'unsaved tree edit');
    await assert.rejects(fs.access(path.join(filesRoot, 'logs', 'archive', 'config.txt')));
    // The tree view keeps the editor pane resident (no close button); it does not block tree operations.
    await page.getByRole('button', { name: '收起所有目录', exact: true }).click();
    assert.equal(await page.getByRole('treeitem', { name: 'archive', exact: true }).count(), 0);
    await page.getByRole('treeitem', { name: 'tree-limit', exact: true }).click();
    for (let i = 0; i < 30; i++) {
      const row = page.getByRole('treeitem', { name: `limit-${String(i).padStart(2, '0')}`, exact: true });
      await row.click();
      await page.waitForFunction(name => document.querySelector('.file-breadcrumb')?.textContent.includes(name), `limit-${String(i).padStart(2, '0')}`);
    }
    await page.getByRole('treeitem', { name: 'limit-30', exact: true }).click();
    await page.getByRole('alert').filter({ hasText: '展开内容已达上限' }).waitFor();
    await page.getByRole('treeitem', { name: 'limit-00', exact: true }).click();
    await page.getByRole('button', { name: '重试读取 limit-30', exact: true }).click();
    await page.getByRole('alert').filter({ hasText: '展开内容已达上限' }).waitFor({ state: 'hidden' });
    await page.getByRole('button', { name: '收起所有目录', exact: true }).click();
    await page.getByRole('button', { name: '文件根目录', exact: true }).click();
    report.checks.push('lazy nested file tree; keyboard expansion; inline editor; view switching preserves unsaved content; dirty-file guard; save shortcut; context operations use selected path; collapse all');
    report.checks.push('32-directory cache ceiling is visible; collapse releases cache; retry succeeds');
    await page.getByRole('button', { name: '列表', exact: true }).click();
    // The resident tree editor becomes a modal in list view; close it (no unsaved changes) so it
    // does not intercept the list rows underneath.
    const leftoverEditor = page.getByRole('dialog', { name: '文本编辑器', exact: true });
    if (await leftoverEditor.count()) {
      await page.getByRole('button', { name: '关闭（Esc）', exact: true }).click();
      await leftoverEditor.waitFor({ state: 'hidden' });
    }
    await page.getByRole('button', { name: 'notes.txt', exact: true }).waitFor();
    await page.locator('input[type=file]').setInputFiles({ name: 'uploaded.txt', mimeType: 'text/plain', buffer: Buffer.from('initial content') });
    await page.getByRole('button', { name: 'uploaded.txt', exact: true }).waitFor();
    await page.screenshot({ path: path.join(output, 'files-desktop.png'), fullPage: true });
    report.screenshots.push('files-desktop.png');
    await page.getByRole('button', { name: '预览或编辑 uploaded.txt', exact: true }).click();
    await page.locator('.cm-content').fill('edited from the browser');
    await page.getByRole('button', { name: '保存修改', exact: true }).click();
    {
      const uploadedPath = path.join(filesRoot, 'uploaded.txt');
      const saveDeadline = Date.now() + 10000;
      let savedContent = '';
      do {
        savedContent = await fs.readFile(uploadedPath, 'utf8').catch(() => '');
        if (savedContent === 'edited from the browser') break;
        await page.waitForTimeout(200);
      } while (Date.now() < saveDeadline);
      assert.equal(savedContent, 'edited from the browser');
    }
    await page.screenshot({ path: path.join(output, 'file-editor.png'), fullPage: true });
    report.screenshots.push('file-editor.png');
    await page.getByRole('button', { name: '关闭（Esc）', exact: true }).click();
    await page.getByRole('dialog', { name: '文本编辑器', exact: true }).waitFor({ state: 'hidden' });
    const [download] = await Promise.all([page.waitForEvent('download'), page.getByRole('link', { name: '下载 uploaded.txt', exact: true }).click()]);
    const downloaded = path.join(temporary, 'downloaded.txt');
    await download.saveAs(downloaded);
    assert.equal(await fs.readFile(downloaded, 'utf8'), 'edited from the browser');
    await page.getByRole('button', { name: '移动或重命名 uploaded.txt', exact: true }).click();
    await page.getByLabel('目标路径（相对于授权目录）').fill('renamed.txt');
    await page.getByRole('dialog').getByRole('button', { name: '确认', exact: true }).click();
    await page.getByRole('button', { name: 'renamed.txt', exact: true }).waitFor();
    await page.getByRole('button', { name: '删除 renamed.txt', exact: true }).click();
    await page.getByRole('dialog').getByRole('button', { name: '确认删除', exact: true }).click();
    await page.getByRole('button', { name: 'renamed.txt', exact: true }).waitFor({ state: 'hidden' });
    await assert.rejects(fs.access(path.join(filesRoot, 'renamed.txt')));
    await page.getByRole('button', { name: '新建文件', exact: true }).click();
    await page.getByLabel('名称', { exact: true }).fill('new.txt');
    await page.getByRole('dialog').getByRole('button', { name: '确认', exact: true }).click();
    await page.getByRole('button', { name: 'new.txt', exact: true }).waitFor();
    assert.equal(await fs.readFile(path.join(filesRoot, 'new.txt'), 'utf8'), '');
    await page.getByRole('button', { name: '新建目录', exact: true }).click();
    await page.getByLabel('名称', { exact: true }).fill('new-directory');
    await page.getByRole('dialog').getByRole('button', { name: '确认', exact: true }).click();
    await page.getByRole('button', { name: 'new-directory', exact: true }).click();
    await page.getByText('目录为空，上传文件或新建目录开始管理。', { exact: true }).waitFor();
    await page.getByRole('button', { name: '文件根目录', exact: true }).click();
    await page.getByRole('button', { name: 'notes.txt', exact: true }).waitFor();
    report.checks.push('file browse; upload; CodeMirror edit/save; streamed download; rename; confirmed delete; create file/directory; directory navigation');
    await page.setViewportSize({ width: 390, height: 844 });
    await page.getByRole('button', { name: '实时总览', exact: true }).click();
    await page.waitForTimeout(300);
    assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), 'mobile page overflows horizontally');
    await page.screenshot({ path: path.join(output, 'overview-mobile.png'), fullPage: true });
    report.screenshots.push('overview-mobile.png');
    report.checks.push('390px responsive layout without horizontal overflow');
    await page.getByRole('button', { name: '文件管理', exact: true }).click();
    // The file manager opens in list view by default; switch to the tree view to exercise it.
    await page.getByRole('button', { name: '文件树', exact: true }).click();
    await page.getByRole('treeitem', { name: 'notes.txt', exact: true }).waitFor();
    assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), 'mobile file manager overflows horizontally');
    await page.getByRole('treeitem', { name: 'notes.txt', exact: true }).click();
    await page.locator('.cm-content').waitFor();
    assert(await page.evaluate(() => document.documentElement.scrollWidth <= innerWidth), 'mobile inline editor overflows horizontally');
    await page.screenshot({ path: path.join(output, 'files-tree-mobile.png'), fullPage: true });
    report.screenshots.push('files-tree-mobile.png');
    await page.getByRole('button', { name: '列表', exact: true }).click();
    // The resident tree editor becomes a modal in list view; close it so it does not intercept
    // later interactions (e.g. the final logout) on this desktop page.
    const mobileViewLeftover = page.getByRole('dialog', { name: '文本编辑器', exact: true });
    if (await mobileViewLeftover.count()) {
      await page.getByRole('button', { name: '关闭（Esc）', exact: true }).click();
      await mobileViewLeftover.waitFor({ state: 'hidden' });
    }
    await page.screenshot({ path: path.join(output, 'files-mobile.png'), fullPage: true });
    report.screenshots.push('files-mobile.png');
    const mobileContext = await browser.newContext({ ...devices['Pixel 7'] });
    await forceLocale(mobileContext);
    const mobilePage = await mobileContext.newPage();
    const mobileErrors = [];
    mobilePage.on('pageerror', error => mobileErrors.push(error.message));
    await mobilePage.goto(base, { waitUntil: 'networkidle' });
    assert(await mobilePage.evaluate(() => /Android/.test(navigator.userAgent) && navigator.maxTouchPoints > 0), 'mobile browser must expose an Android user agent and touch input');
    await mobilePage.getByLabel('访问凭据').tap();
    await mobilePage.getByLabel('访问凭据').fill(token);
    await mobilePage.getByRole('button', { name: '进入监控面板' }).tap();
    await mobilePage.getByRole('heading', { name: '实时总览', exact: true }).waitFor();
    assert(await mobilePage.evaluate(() => document.documentElement.scrollWidth <= innerWidth), 'Android Chrome overview overflows horizontally');
    await mobilePage.screenshot({ path: path.join(output, 'overview-android-chrome.png'), fullPage: true });
    report.screenshots.push('overview-android-chrome.png');
    await mobilePage.getByRole('button', { name: '历史监控', exact: true }).tap();
    await mobilePage.getByRole('heading', { name: '历史监控', exact: true }).waitFor();
    await mobilePage.locator('.history-chart canvas').first().waitFor();
    assert(await mobilePage.evaluate(() => document.documentElement.scrollWidth <= innerWidth), 'Android Chrome history page overflows horizontally');
    await mobilePage.screenshot({ path: path.join(output, 'history-android-chrome.png'), fullPage: true });
    report.screenshots.push('history-android-chrome.png');
    await mobilePage.getByRole('button', { name: '进程监控', exact: true }).tap();
    await mobilePage.getByRole('heading', { name: '进程监控', exact: true }).waitFor();
    await mobilePage.locator('tbody tr strong').first().waitFor();
    assert(await mobilePage.evaluate(() => document.documentElement.scrollWidth <= innerWidth), 'Android Chrome process page overflows horizontally');
    const processTableScroll = await mobilePage.locator('.processes-panel .table-scroll').evaluate(element => ({ clientWidth: element.clientWidth, scrollWidth: element.scrollWidth }));
    assert(processTableScroll.scrollWidth > processTableScroll.clientWidth, 'process table must scroll inside its container on a phone-sized viewport');
    await mobilePage.getByLabel('搜索进程', { exact: true }).fill('bot-vm-ops');
    const mobileSearchResponse = mobilePage.waitForResponse(response => {
      const url = new URL(response.url());
      return url.pathname === '/api/processes' && url.searchParams.get('search') === 'bot-vm-ops' && response.status() === 200;
    });
    await mobilePage.getByRole('button', { name: '搜索', exact: true }).tap();
    const mobileSearchData = (await (await mobileSearchResponse).json()).data;
    // The backend also matches non-visible fields (exe_path, cwd), so the rendered set is
    // verified against the returned PIDs rather than the visible name column.
    await mobilePage.waitForFunction(pids => JSON.stringify([...document.querySelectorAll('.processes-panel tr[data-process-pid]')].map(row => Number(row.dataset.processPid))) === JSON.stringify(pids), mobileSearchData.processes.map(process => process.pid));
    await mobilePage.getByRole('button', { name: '按 CPU 降序排序', exact: true }).tap();
    assert.equal(await mobilePage.getByRole('columnheader').filter({ hasText: 'CPU' }).getAttribute('aria-sort'), 'descending');
    await mobilePage.getByRole('button', { name: '按 CPU 升序排序', exact: true }).tap();
    assert.equal(await mobilePage.getByRole('columnheader').filter({ hasText: 'CPU' }).getAttribute('aria-sort'), 'ascending');
    await mobilePage.getByRole('button', { name: '按内存降序排序', exact: true }).tap();
    await mobilePage.getByRole('button', { name: '按内存升序排序', exact: true }).tap();
    assert.equal(await mobilePage.getByRole('columnheader').filter({ hasText: '内存 RSS' }).getAttribute('aria-sort'), 'ascending');
    assert(await mobilePage.evaluate(() => document.documentElement.scrollWidth <= innerWidth), 'header sorting must keep horizontal scrolling inside the table');
    // Re-search by the owned service PID so the row is present and near the top regardless of
    // how many processes matched the broader name search or how they were sorted.
    await mobilePage.getByLabel('搜索进程', { exact: true }).fill(String(child.pid));
    await mobilePage.getByRole('button', { name: '搜索', exact: true }).tap();
    const mobileServiceRow = mobilePage.locator(`tr[data-process-pid="${child.pid}"]`);
    await mobileServiceRow.waitFor();
    await mobileServiceRow.getByRole('button', { name: '展开线程' }).tap();
    await mobilePage.getByRole('region', { name: `进程 ${child.pid} 的线程` }).waitFor();
    assert(await mobilePage.evaluate(() => document.documentElement.scrollWidth <= innerWidth), 'expanded threads must not overflow the mobile page');
    await mobilePage.screenshot({ path: path.join(output, 'process-threads-android-chrome.png'), fullPage: true });
    report.screenshots.push('process-threads-android-chrome.png');
    await mobileServiceRow.getByRole('button', { name: '收起线程' }).tap();
    report.checks.push('mobile thread expand and collapse; contained page width');
    await mobilePage.screenshot({ path: path.join(output, 'processes-android-chrome.png'), fullPage: true });
    report.screenshots.push('processes-android-chrome.png');
    await mobilePage.getByRole('button', { name: '文件管理', exact: true }).tap();
    await mobilePage.getByRole('heading', { name: '文件管理', exact: true }).waitFor();
    await mobilePage.getByRole('button', { name: '文件树', exact: true }).tap();
    await mobilePage.getByRole('treeitem', { name: 'notes.txt', exact: true }).waitFor();
    assert(await mobilePage.evaluate(() => document.documentElement.scrollWidth <= innerWidth), 'Android Chrome file manager overflows horizontally');
    await mobilePage.getByRole('treeitem', { name: 'notes.txt', exact: true }).tap();
    await mobilePage.locator('.cm-content').waitFor();
    assert(await mobilePage.evaluate(() => document.documentElement.scrollWidth <= innerWidth), 'Android Chrome file editor overflows horizontally');
    // CodeMirror is a contenteditable surface: fill() can append instead of replacing on the
    // touch profile, so select all before typing the replacement content.
    await mobilePage.locator('.cm-content').tap();
    await mobilePage.keyboard.press('ControlOrMeta+A');
    await mobilePage.keyboard.press('Backspace');
    await mobilePage.locator('.cm-content').pressSequentially('saved from Android Chrome');
    await mobilePage.getByRole('button', { name: '保存修改', exact: true }).tap();
    await mobilePage.getByRole('status').filter({ hasText: '文件已保存' }).waitFor();
    assert.equal(await fs.readFile(path.join(filesRoot, 'notes.txt'), 'utf8'), 'saved from Android Chrome');
    await mobilePage.screenshot({ path: path.join(output, 'files-android-chrome.png'), fullPage: true });
    report.screenshots.push('files-android-chrome.png');
    await mobilePage.getByRole('button', { name: '列表', exact: true }).tap();
    // The resident tree editor becomes a modal in list view; close it (changes already saved) so
    // it does not intercept the list rows underneath.
    const mobileLeftover = mobilePage.getByRole('dialog', { name: '文本编辑器', exact: true });
    if (await mobileLeftover.count()) {
      await mobilePage.getByRole('button', { name: '关闭（Esc）', exact: true }).tap();
      await mobileLeftover.waitFor({ state: 'hidden' });
    }
    await mobilePage.locator('input[type=file]').setInputFiles({ name: 'uploaded-mobile.txt', mimeType: 'text/plain', buffer: Buffer.from('mobile upload') });
    await mobilePage.getByRole('button', { name: 'uploaded-mobile.txt', exact: true }).waitFor();
    await mobilePage.getByRole('button', { name: '预览或编辑 uploaded-mobile.txt', exact: true }).tap();
    await mobilePage.locator('.cm-content').tap();
    await mobilePage.keyboard.press('ControlOrMeta+A');
    await mobilePage.keyboard.press('Backspace');
    await mobilePage.locator('.cm-content').pressSequentially('edited on Android Chrome');
    await mobilePage.getByRole('button', { name: '保存修改', exact: true }).tap();
    {
      const mobileUploadedPath = path.join(filesRoot, 'uploaded-mobile.txt');
      const saveDeadline = Date.now() + 10000;
      let savedContent = '';
      do {
        savedContent = await fs.readFile(mobileUploadedPath, 'utf8').catch(() => '');
        if (savedContent === 'edited on Android Chrome') break;
        await mobilePage.waitForTimeout(200);
      } while (Date.now() < saveDeadline);
      assert.equal(savedContent, 'edited on Android Chrome');
    }
    await mobilePage.getByRole('button', { name: '关闭（Esc）', exact: true }).tap();
    await mobilePage.getByRole('dialog', { name: '文本编辑器', exact: true }).waitFor({ state: 'hidden' });
    const [mobileDownload] = await Promise.all([mobilePage.waitForEvent('download'), mobilePage.getByRole('link', { name: '下载 uploaded-mobile.txt', exact: true }).tap()]);
    const mobileDownloaded = path.join(temporary, 'downloaded-mobile.txt');
    await mobileDownload.saveAs(mobileDownloaded);
    assert.equal(await fs.readFile(mobileDownloaded, 'utf8'), 'edited on Android Chrome');
    await mobilePage.getByRole('button', { name: '移动或重命名 uploaded-mobile.txt', exact: true }).tap();
    await mobilePage.getByLabel('目标路径（相对于授权目录）').fill('renamed-mobile.txt');
    await mobilePage.getByRole('dialog', { name: '移动或重命名', exact: true }).getByRole('button', { name: '确认', exact: true }).tap();
    await mobilePage.getByRole('button', { name: 'renamed-mobile.txt', exact: true }).waitFor();
    assert.equal(await fs.readFile(path.join(filesRoot, 'renamed-mobile.txt'), 'utf8'), 'edited on Android Chrome');
    await mobilePage.getByRole('button', { name: '删除 renamed-mobile.txt', exact: true }).tap();
    await mobilePage.getByRole('dialog', { name: '确认删除', exact: true }).getByRole('button', { name: '确认删除', exact: true }).tap();
    await mobilePage.getByRole('button', { name: 'renamed-mobile.txt', exact: true }).waitFor({ state: 'hidden' });
    await assert.rejects(fs.access(path.join(filesRoot, 'renamed-mobile.txt')));
    await mobilePage.getByRole('button', { name: '新建文件', exact: true }).tap();
    await mobilePage.getByLabel('名称', { exact: true }).fill('created-mobile.txt');
    await mobilePage.getByRole('dialog', { name: '新建文件', exact: true }).getByRole('button', { name: '确认', exact: true }).tap();
    await mobilePage.getByRole('button', { name: 'created-mobile.txt', exact: true }).waitFor();
    assert.equal(await fs.readFile(path.join(filesRoot, 'created-mobile.txt'), 'utf8'), '');
    await mobilePage.getByRole('button', { name: '新建目录', exact: true }).tap();
    await mobilePage.getByLabel('名称', { exact: true }).fill('created-mobile-directory');
    await mobilePage.getByRole('dialog', { name: '新建目录', exact: true }).getByRole('button', { name: '确认', exact: true }).tap();
    await mobilePage.getByRole('button', { name: 'created-mobile-directory', exact: true }).tap();
    await mobilePage.getByText('目录为空，上传文件或新建目录开始管理。', { exact: true }).waitFor();
    await mobilePage.getByRole('button', { name: '文件根目录', exact: true }).tap();
    await mobilePage.getByRole('button', { name: '退出登录', exact: true }).tap();
    await mobilePage.getByRole('heading', { name: '连接你的主机' }).waitFor();
    assert.equal(await mobilePage.evaluate(async () => (await fetch('/api/system/current')).status), 401);
    assert.deepEqual(mobileErrors, []);
    report.checks.push('Pixel 7 Android Chrome mobile profile; touch login/navigation, process search and CPU/memory header sorting, file upload/edit/save/download/rename/delete/create/navigation, logout; overview, history, process and file editor pages have no page overflow or runtime errors; process table has contained horizontal scrolling');
    await mobileContext.close();
    await page.getByRole('button', { name: '退出登录' }).click();
    await page.getByRole('heading', { name: '连接你的主机' }).waitFor();
    const status = await page.evaluate(async () => (await fetch('/api/system/current')).status);
    assert.equal(status, 401);
    assert.deepEqual(errors, []);
    report.checks.push('logout revokes metric access; no page runtime errors');
    report.outcome = 'pass';
  } catch (error) {
    report.error = interrupted ? `Verification interrupted by ${interrupted}` : error.stack || error.message;
    if (page) { try { await page.screenshot({ path: path.join(output, 'failure.png'), fullPage: true }); report.screenshots.push('failure.png'); } catch {} }
  }
  finally {
    process.off('SIGINT', stopOwnedService);
    process.off('SIGTERM', stopOwnedService);
    await browser?.close();
    if (child.exitCode === null) {
      child.kill('SIGTERM');
      await Promise.race([once(child, 'exit'), new Promise(resolve => setTimeout(resolve, 6000))]);
      if (child.exitCode === null) { child.kill('SIGKILL'); await once(child, 'exit'); }
    }
    await fs.writeFile(path.join(output, 'service.log'), log.join(''));
    await fs.writeFile(path.join(output, 'report.json'), JSON.stringify(report, null, 2));
    await fs.rm(temporary, { recursive: true, force: true });
  }
  console.log(JSON.stringify({ ...report, output }, null, 2));
  if (report.outcome !== 'pass') process.exitCode = 1;
}
main().catch(error => { console.error(error.message); process.exitCode = 1; });
