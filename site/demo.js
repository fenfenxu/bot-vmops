/* Local-only Bot VM Ops console demo. Fake data; no network calls. */
(function () {
  var STORAGE_KEY = "bot-vm-ops.locale";
  var SESSION_KEY = "bot-vm-ops.demo.session";
  var embed = /(?:\?|&)embed=1(?:&|$)/.test(location.search);
  if (embed) document.body.classList.add("embed");

  var messages = {
    "zh-CN": {
      brandSub: "Linux 运维面板",
      loginTitle: "先看一眼",
      loginTitle2: "再决定装不装。",
      loginLede: "这是控制台演示。点进入即可浏览监控、文件、审阅包和 Bot。",
      loginCard: "打开演示控制台",
      loginHint: "无需 token。所有数字、路径和日志都是假数据。",
      enter: "进入演示",
      workspace: "工作空间",
      host: "当前主机",
      overview: "实时总览",
      history: "历史监控",
      processes: "进程监控",
      files: "文件管理",
      review: "审阅包",
      bots: "Bot 概览",
      audit: "操作审计",
      logout: "退出演示",
      live: "实时连接 · 演示",
      overviewDesc: "查看当前用量与最近一分钟的资源变化。",
      historyDesc: "回看一段时间的用量和峰值。演示曲线由本地生成。",
      processesDesc: "找出占用资源的进程。可搜索、按 CPU 或内存排序。",
      filesDesc: "浏览授权目录。演示里可以打开文件夹并预览文本。",
      reviewDesc: "登记本机目录，生成带有效期的演示链接，并可撤销。",
      botsDesc: "查看已登记 Bot 的状态、资源和日志。",
      auditDesc: "登录和文件操作记录。演示日志不含真实凭据。",
      cpu: "CPU",
      memory: "内存",
      swap: "Swap",
      netIn: "网络入",
      diskRead: "磁盘读",
      procs: "进程数",
      lastMin: "最近 1 分钟",
      diskSpace: "磁盘空间",
      memRank: "内存占用靠前的进程",
      allProcesses: "全部进程",
      process: "进程",
      status: "状态",
      searchProc: "搜索进程名或 PID",
      search: "搜索",
      range1h: "1 小时",
      range6h: "6 小时",
      range24h: "24 小时",
      range7d: "7 天",
      name: "名称",
      size: "大小",
      modified: "修改时间",
      preview: "预览",
      up: "上级",
      root: "授权根目录",
      title: "标题",
      creator: "创建者",
      path: "目录",
      register: "登记审阅包",
      detail: "详情",
      mint: "申请预览",
      revoke: "撤销",
      open: "打开预览",
      visits: "访问",
      filesCount: "文件",
      expires: "到期",
      created: "创建",
      active: "有效",
      revoked: "已撤销",
      minted: "演示链接（不会离开本页）",
      previewPack: "审阅预览",
      close: "关闭",
      running: "运行中",
      unavailable: "不可用",
      viewDetail: "查看详情",
      backList: "返回列表",
      logs: "最近日志",
      sampled: "采样时间",
      action: "动作",
      detail: "详情",
      uptime: "已运行",
      noMatch: "没有匹配项",
      demoHost: "demo-linux / x86_64",
      note: "演示会话只存在当前浏览器。刷新后监控曲线会重新生成。"
    },
    en: {
      brandSub: "Linux ops panel",
      loginTitle: "Look around",
      loginTitle2: "before you install.",
      loginLede: "This is a console demo. Enter to click through monitoring, files, review packs, and bots.",
      loginCard: "Open the demo console",
      loginHint: "No token required. Every number, path, and log line is fake.",
      enter: "Enter demo",
      workspace: "Workspace",
      host: "This host",
      overview: "Live overview",
      history: "History",
      processes: "Processes",
      files: "Files",
      review: "Review packs",
      bots: "Bots",
      audit: "Audit",
      logout: "Leave demo",
      live: "Live · demo",
      overviewDesc: "Current usage and resource changes over the last minute.",
      historyDesc: "Look back at usage and peaks. Demo curves are generated locally.",
      processesDesc: "Find what is using resources. Search and sort by CPU or memory.",
      filesDesc: "Browse the authorized folder. Open directories and preview text.",
      reviewDesc: "Register a local folder, mint a demo link with a lifetime, and revoke it.",
      botsDesc: "Inspect registered bot state, resources, and logs.",
      auditDesc: "Login and file-operation records. Demo logs contain no real credentials.",
      cpu: "CPU",
      memory: "Memory",
      swap: "Swap",
      netIn: "Net in",
      diskRead: "Disk read",
      procs: "Processes",
      lastMin: "Last 1 min",
      diskSpace: "Disk space",
      memRank: "Top processes by memory",
      allProcesses: "All processes",
      process: "Process",
      status: "Status",
      searchProc: "Search name or PID",
      search: "Search",
      range1h: "1 hour",
      range6h: "6 hours",
      range24h: "24 hours",
      range7d: "7 days",
      name: "Name",
      size: "Size",
      modified: "Modified",
      preview: "Preview",
      up: "Up",
      root: "Authorized root",
      title: "Title",
      creator: "Creator",
      path: "Folder",
      register: "Register pack",
      detail: "Details",
      mint: "Mint preview",
      revoke: "Revoke",
      open: "Open preview",
      visits: "Visits",
      filesCount: "Files",
      expires: "Expires",
      created: "Created",
      active: "Active",
      revoked: "Revoked",
      minted: "Demo link (stays on this page)",
      previewPack: "Review preview",
      close: "Close",
      running: "Running",
      unavailable: "Unavailable",
      viewDetail: "View detail",
      backList: "Back to list",
      logs: "Recent logs",
      sampled: "Sampled",
      action: "Action",
      detail: "Detail",
      uptime: "Uptime",
      noMatch: "No matches",
      demoHost: "demo-linux / x86_64",
      note: "The demo session stays in this browser. Reloading regenerates the metric curves."
    }
  };

  var processes = [
    { pid: 812, name: "bot-vm-ops", status: "sleep", cpu: 2.4, rss: 48600000, hint: "serve" },
    { pid: 1402, name: "python3", status: "run", cpu: 11.8, rss: 182000000, hint: "worker.py" },
    { pid: 1550, name: "node", status: "sleep", cpu: 4.1, rss: 126000000, hint: "agent-runtime" },
    { pid: 901, name: "nginx", status: "sleep", cpu: 0.3, rss: 18400000, hint: "local preview" },
    { pid: 1888, name: "redis-server", status: "sleep", cpu: 0.8, rss: 34200000, hint: "cache" },
    { pid: 2011, name: "cloudflared", status: "sleep", cpu: 0.6, rss: 27600000, hint: "tunnel" },
    { pid: 77, name: "sshd", status: "sleep", cpu: 0.1, rss: 8200000, hint: "sshd" },
    { pid: 2330, name: "bash", status: "sleep", cpu: 0.0, rss: 4100000, hint: "login shell" }
  ];

  var files = {
    "": [
      { name: "notes", kind: "dir" },
      { name: "logs", kind: "dir" },
      { name: "review-packs", kind: "dir" },
      { name: "README.txt", kind: "file", size: 186, mtime: "2026-12-28 09:12", content: "Demo workspace for Bot VM Ops.\nThese files are fake and stay in the browser.\n" }
    ],
    notes: [
      { name: "todo.md", kind: "file", size: 142, mtime: "2026-12-30 18:04", content: "# Todo\n\n- Check CPU after the evening job\n- Share the sprint folder as a review pack\n- Ask the agent for the last hour of memory\n" },
      { name: "handoff.md", kind: "file", size: 98, mtime: "2026-12-31 11:20", content: "# Handoff\n\nWorker-a is healthy.\nReview pack expires in 24 hours.\n" }
    ],
    logs: [
      { name: "app.log", kind: "file", size: 220, mtime: "2027-01-02 05:10", content: "05:08:11 info  worker-a heartbeat ok\n05:09:02 info  job queue depth=2\n05:10:44 warn  disk /data at 71%\n" }
    ],
    "review-packs": [
      { name: "sprint-notes", kind: "dir" }
    ],
    "review-packs/sprint-notes": [
      { name: "summary.md", kind: "file", size: 120, mtime: "2027-01-01 16:40", content: "# Sprint notes\n\nDemo review pack contents.\nNo real project files are included.\n" },
      { name: "chart.txt", kind: "file", size: 64, mtime: "2027-01-01 16:41", content: "cpu_avg=23.4\nmem_avg=61\n" }
    ]
  };

  var packs = [
    { id: "pack-demo-01", title: "Sprint notes", creator: "demo-operator", path: "/home/demo/review-packs/sprint-notes", created: "2027-01-01 16:42", expires: "2027-01-08 16:42", status: "active", visits: 4, files: ["summary.md", "chart.txt"] },
    { id: "pack-demo-02", title: "Log excerpt", creator: "demo-operator", path: "/home/demo/logs", created: "2026-12-29 10:00", expires: "2026-12-30 10:00", status: "revoked", visits: 1, files: ["app.log"] }
  ];

  var bots = [
    { id: "worker-a", name: "Worker A", state: "running", cpu: 8.6, rss: "182 MB", logs: "05:10:01 info  accepted task demo-17\n05:10:08 info  wrote notes/todo.md\n05:10:19 info  idle" },
    { id: "worker-b", name: "Worker B", state: "running", cpu: 3.2, rss: "126 MB", logs: "05:09:44 info  heartbeat\n05:10:12 info  queue empty" },
    { id: "scout-c", name: "Scout C", state: "unavailable", cpu: null, rss: "—", logs: "04:58:11 warn  process not found\n04:58:11 info  last exit code 0" }
  ];

  var audit = [
    { time: "05:11:02", action: "login", detail: "demo session opened" },
    { time: "05:11:18", action: "files.list", detail: "notes/" },
    { time: "05:11:26", action: "review.mint", detail: "pack-demo-01 · 24h" },
    { time: "05:11:40", action: "bots.logs", detail: "worker-a · app.log" }
  ];

  var state = {
    entered: embed || sessionStorage.getItem(SESSION_KEY) === "1",
    tab: "overview",
    botId: null,
    procQuery: "",
    procSort: "memory",
    historyRange: "1h",
    filePath: "",
    preview: null,
    expandedPack: null,
    minted: null,
    reviewPreview: null,
    samples: [],
    tick: 0
  };

  function locale() {
    try {
      var stored = localStorage.getItem(STORAGE_KEY);
      if (stored === "zh-CN" || stored === "en") return stored;
    } catch (_) {}
    var nav = (navigator.language || "en").toLowerCase();
    return nav.indexOf("zh") === 0 ? "zh-CN" : "en";
  }

  function t(key) {
    var bag = messages[locale()] || messages.en;
    return bag[key] || messages.en[key] || key;
  }

  function bytes(n) {
    if (n >= 1073741824) return (n / 1073741824).toFixed(1) + " GB";
    if (n >= 1048576) return (n / 1048576).toFixed(1) + " MB";
    if (n >= 1024) return (n / 1024).toFixed(1) + " KB";
    return n + " B";
  }

  function nowLabel() {
    var d = new Date();
    return d.toTimeString().slice(0, 8);
  }

  function seedSamples() {
    var samples = [];
    var t0 = Date.now() - 60 * 1000;
    for (var i = 0; i < 30; i++) {
      samples.push(sampleAt(t0 + i * 2000, i));
    }
    state.samples = samples;
  }

  function sampleAt(time, i) {
    var wave = Math.sin(i / 3.2);
    return {
      time: time,
      cpu: Math.max(6, Math.min(78, 22 + wave * 9 + (i % 5))),
      mem: Math.max(40, Math.min(82, 60 + Math.sin(i / 7) * 4)),
      swap: 8 + (i % 3),
      net: 0.6 + Math.abs(Math.cos(i / 4)) * 1.1,
      disk: 1.2 + Math.abs(Math.sin(i / 5)) * 2.4,
      procs: 186 + (i % 4)
    };
  }

  function spark(values, color) {
    var w = 320, h = 92;
    var min = Math.min.apply(null, values);
    var max = Math.max.apply(null, values);
    var span = Math.max(1, max - min);
    var pts = values.map(function (v, i) {
      var x = (i / Math.max(1, values.length - 1)) * w;
      var y = h - 8 - ((v - min) / span) * (h - 16);
      return x.toFixed(1) + "," + y.toFixed(1);
    }).join(" ");
    var fill = "0," + h + " " + pts + " " + w + "," + h;
    return '<svg class="spark" viewBox="0 0 ' + w + " " + h + '" preserveAspectRatio="none" aria-hidden="true">' +
      '<polyline fill="' + color + '22" stroke="none" points="' + fill + '"></polyline>' +
      '<polyline fill="none" stroke="' + color + '" stroke-width="2.2" points="' + pts + '"></polyline></svg>';
  }

  function historySeries(range) {
    var n = range === "7d" ? 28 : range === "24h" ? 24 : range === "6h" ? 18 : 16;
    var cpu = [], mem = [];
    for (var i = 0; i < n; i++) {
      cpu.push(18 + Math.sin(i / 2.4) * 10 + (range === "7d" ? 6 : 0));
      mem.push(55 + Math.cos(i / 3.1) * 6);
    }
    return { cpu: cpu, mem: mem };
  }

  function current() {
    return state.samples[state.samples.length - 1] || sampleAt(Date.now(), state.tick);
  }

  function escapeHtml(value) {
    return String(value).replace(/[&<>"']/g, function (ch) {
      return ({ "&": "&amp;", "<": "&lt;", ">": "&gt;", '"': "&quot;", "'": "&#39;" })[ch];
    });
  }

  function renderLogin() {
    return '<div class="login-shell">' +
      '<div class="login-brand"><span class="brand-icon">▣</span><strong>Bot VM Ops</strong><span class="login-sub">' + t("brandSub") + "</span></div>" +
      '<main class="login-main"><section class="login-story"><div class="eyebrow">DEMO CONSOLE</div><h1>' + t("loginTitle") + "<br>" + t("loginTitle2") + "</h1><p>" + t("loginLede") + "</p></section>" +
      '<section class="login-card"><h2>' + t("loginCard") + "</h2><p>" + t("loginHint") + '</p><button class="primary-button" id="enter-demo" type="button">' + t("enter") + '</button><div class="credential-note">' + t("note") + "</div></section></main></div>";
  }

  function navButton(id, label) {
    var active = state.tab === id && !(id !== "bots" && state.tab === "bots");
    if (id === "bots") active = state.tab === "bots";
    else active = state.tab === id;
    return '<button type="button" data-tab="' + id + '" class="' + (active ? "active" : "") + '">' + label + "</button>";
  }

  function pageMeta() {
    var map = {
      overview: [t("overview"), t("overviewDesc")],
      history: [t("history"), t("historyDesc")],
      processes: [t("processes"), t("processesDesc")],
      files: [t("files"), t("filesDesc")],
      review: [t("review"), t("reviewDesc")],
      bots: [state.botId ? t("bots") : t("bots"), t("botsDesc")],
      audit: [t("audit"), t("auditDesc")]
    };
    return map[state.tab] || map.overview;
  }

  function renderOverview() {
    var s = current();
    var cpu = state.samples.map(function (x) { return x.cpu; });
    var mem = state.samples.map(function (x) { return x.mem; });
    var net = state.samples.map(function (x) { return x.net; });
    var disk = state.samples.map(function (x) { return x.disk; });
    var top = processes.slice().sort(function (a, b) { return b.rss - a.rss; }).slice(0, 6);
    return '<div class="live-card-grid" id="live-cards">' +
      card("cpu", t("cpu"), s.cpu.toFixed(1) + "%", t("lastMin"), spark(cpu, "#0f9485")) +
      card("mem", t("memory"), s.mem.toFixed(0) + "%", "RSS", spark(mem, "#438fc2")) +
      card("swap", t("swap"), s.swap.toFixed(0) + "%", t("lastMin"), spark(state.samples.map(function (x) { return x.swap; }), "#9280d3")) +
      card("net", t("netIn"), s.net.toFixed(2) + " MB/s", t("lastMin"), spark(net, "#0f9485")) +
      card("disk", t("diskRead"), s.disk.toFixed(2) + " MB/s", t("lastMin"), spark(disk, "#d5aa61")) +
      card("procs", t("procs"), String(s.procs), t("lastMin"), spark(state.samples.map(function (x) { return x.procs; }), "#438fc2")) +
      "</div>" +
      '<section class="panel" style="margin-bottom:16px"><div class="panel-heading"><h2>' + t("diskSpace") + '</h2><span class="panel-meta">2 mounts</span></div><div class="disk-list">' +
      diskRow("/", "18.4 GB", "40 GB", 54) + diskRow("/data", "71.2 GB", "100 GB", 71) +
      "</div></section>" +
      '<section class="panel"><div class="panel-heading"><h2>' + t("memRank") + '</h2><button class="text-button" type="button" data-tab="processes">' + t("allProcesses") + "</button></div>" +
      processTable(top, false) + "</section>";
  }

  function card(id, label, value, note, chart) {
    return '<section class="panel" data-live="' + id + '"><div class="panel-heading"><h2>' + label + '</h2><span class="panel-meta">' + note + '</span></div><div class="live-readings"><div class="live-reading"><strong>' + value + "</strong></div></div>" + chart + "</section>";
  }

  function diskRow(mount, used, total, pct) {
    return '<div class="disk-item"><div class="disk-title"><span>' + mount + "</span><small>" + used + " / " + total + '</small></div><div class="disk-track"><span style="width:' + pct + '%"></span></div></div>';
  }

  function processTable(rows, sortable) {
    var html = '<div class="table-scroll"><table><thead><tr><th>' + t("process") + "</th><th>PID</th><th>" + t("status") + '</th><th class="numeric">CPU</th><th class="numeric">' + t("memory") + "</th></tr></thead><tbody>";
    rows.forEach(function (p) {
      html += "<tr><td><strong>" + escapeHtml(p.name) + "</strong><div class=\"bot-id\">" + escapeHtml(p.hint) + "</div></td><td class=\"mono\">" + p.pid + "</td><td><span class=\"process-status\">" + p.status + "</span></td><td class=\"numeric mono\">" + p.cpu.toFixed(1) + "%</td><td class=\"numeric mono\">" + bytes(p.rss) + "</td></tr>";
    });
    if (!rows.length) html += '<tr><td colspan="5" class="empty-state">' + t("noMatch") + "</td></tr>";
    html += "</tbody></table></div>";
    return html;
  }

  function renderHistory() {
    var series = historySeries(state.historyRange);
    return '<section class="panel"><div class="history-toolbar"><div><h2>' + t("history") + "</h2></div><div class=\"history-ranges\">" +
      rangeBtn("1h", t("range1h")) + rangeBtn("6h", t("range6h")) + rangeBtn("24h", t("range24h")) + rangeBtn("7d", t("range7d")) +
      '</div></div><div class="charts-grid"><div><div class="panel-heading"><h2>' + t("cpu") + "</h2></div>" + spark(series.cpu, "#0f9485") +
      '</div><div><div class="panel-heading"><h2>' + t("memory") + "</h2></div>" + spark(series.mem, "#438fc2") + "</div></div></section>";
  }

  function rangeBtn(id, label) {
    return '<button type="button" data-range="' + id + '" aria-pressed="' + (state.historyRange === id ? "true" : "false") + '">' + label + "</button>";
  }

  function renderProcesses() {
    var q = state.procQuery.toLowerCase();
    var rows = processes.filter(function (p) {
      return !q || p.name.toLowerCase().indexOf(q) >= 0 || String(p.pid).indexOf(q) >= 0;
    }).sort(function (a, b) {
      return state.procSort === "cpu" ? b.cpu - a.cpu : b.rss - a.rss;
    });
    return '<section class="panel"><div class="process-toolbar"><label class="search-box"><input id="proc-search" value="' + escapeHtml(state.procQuery) + '" placeholder="' + t("searchProc") + '" /><button type="button" id="proc-search-btn">' + t("search") + '</button></label><div><button class="btn-sm" type="button" data-sort="cpu">CPU</button> <button class="btn-sm" type="button" data-sort="memory">' + t("memory") + "</button></div></div>" +
      processTable(rows, true) + "</section>";
  }

  function renderFiles() {
    var entries = files[state.filePath] || [];
    var crumbs = state.filePath ? state.filePath.split("/") : [];
    var html = '<section class="panel"><div class="file-toolbar"><div class="file-breadcrumb"><button type="button" data-path="">' + t("root") + "</button>";
    crumbs.forEach(function (part, i) {
      html += " / <button type=\"button\" data-path=\"" + crumbs.slice(0, i + 1).join("/") + "\">" + escapeHtml(part) + "</button>";
    });
    html += '</div><button class="btn-sm" type="button" id="file-up"' + (state.filePath ? "" : " disabled") + ">" + t("up") + "</button></div>";
    html += '<div class="table-scroll"><table><thead><tr><th>' + t("name") + "</th><th>" + t("size") + "</th><th>" + t("modified") + '</th><th class="numeric">' + t("preview") + "</th></tr></thead><tbody>";
    entries.forEach(function (entry) {
      var next = state.filePath ? state.filePath + "/" + entry.name : entry.name;
      html += "<tr><td>";
      if (entry.kind === "dir") html += '<button class="file-name" type="button" data-path="' + next + '"><strong>' + escapeHtml(entry.name) + "/</strong></button>";
      else html += '<button class="file-name" type="button" data-preview="' + next + '"><strong>' + escapeHtml(entry.name) + "</strong></button>";
      html += "</td><td class=\"mono\">" + (entry.kind === "dir" ? "—" : bytes(entry.size)) + "</td><td>" + (entry.mtime || "—") + "</td><td class=\"numeric\">";
      if (entry.kind === "file") html += '<button class="text-button" type="button" data-preview="' + next + '">' + t("preview") + "</button>";
      html += "</td></tr>";
    });
    html += "</tbody></table></div>";
    if (state.preview) {
      html += '<div class="file-preview" id="file-preview"><strong>' + escapeHtml(state.preview.path) + "</strong>\n\n" + escapeHtml(state.preview.content) + "</div>";
    }
    html += "</section>";
    return html;
  }

  function findFile(path) {
    var parts = path.split("/");
    var name = parts.pop();
    var dir = parts.join("/");
    var list = files[dir] || [];
    for (var i = 0; i < list.length; i++) if (list[i].name === name) return list[i];
    return null;
  }

  function renderReview() {
    var html = '<section class="panel"><div class="review-toolbar"><h2>' + t("review") + '</h2></div><form class="review-form" id="review-form"><input name="title" placeholder="' + t("title") + '" required /><input name="creator" placeholder="' + t("creator") + '" value="demo-operator" /><input name="path" placeholder="/home/demo/review-packs/sprint-notes" value="/home/demo/notes" /><button class="primary-button" type="submit" style="width:auto;padding:8px 14px">' + t("register") + "</button></form>";
    if (state.minted) html += '<div class="notice" id="minted-link">' + t("minted") + ": " + escapeHtml(state.minted) + "</div>";
    html += '<div class="table-scroll"><table><thead><tr><th>' + t("title") + "</th><th>ID</th><th>" + t("creator") + "</th><th>" + t("expires") + "</th><th>" + t("status") + '</th><th class="numeric">' + t("visits") + '</th><th></th></tr></thead><tbody>';
    packs.forEach(function (pack) {
      html += "<tr><td><strong>" + escapeHtml(pack.title) + "</strong></td><td class=\"mono\">" + pack.id + "</td><td>" + escapeHtml(pack.creator) + "</td><td>" + pack.expires + '</td><td><span class="review-status' + (pack.status === "revoked" ? " revoked" : "") + '">' + (pack.status === "revoked" ? t("revoked") : t("active")) + '</span></td><td class="numeric">' + pack.visits + '</td><td><div class="file-actions"><button class="btn-sm" type="button" data-pack="' + pack.id + '">' + t("detail") + '</button><button class="btn-sm" type="button" data-mint="' + pack.id + '"' + (pack.status === "revoked" ? " disabled" : "") + ">" + t("mint") + '</button><button class="btn-sm" type="button" data-open="' + pack.id + '"' + (pack.status === "revoked" ? " disabled" : "") + ">" + t("open") + '</button><button class="btn-sm btn-danger" type="button" data-revoke="' + pack.id + '"' + (pack.status === "revoked" ? " disabled" : "") + ">" + t("revoke") + "</button></div></td></tr>";
      if (state.expandedPack === pack.id) {
        html += '<tr><td colspan="7" class="review-detail">' + t("path") + ": " + escapeHtml(pack.path) + " · " + t("filesCount") + ": " + pack.files.join(", ") + " · " + t("created") + ": " + pack.created + "</td></tr>";
      }
    });
    html += "</tbody></table></div>";
    if (state.reviewPreview) {
      html += '<div class="file-preview" id="review-preview"><strong>' + t("previewPack") + " · " + escapeHtml(state.reviewPreview.title) + "</strong>\n\n" + escapeHtml(state.reviewPreview.body) + '\n\n<button class="btn-sm" type="button" id="close-review">' + t("close") + "</button></div>";
    }
    html += "</section>";
    return html;
  }

  function renderBots() {
    if (state.botId) {
      var bot = bots.filter(function (b) { return b.id === state.botId; })[0];
      if (!bot) return '<p class="empty-state">' + t("noMatch") + "</p>";
      return '<section class="panel bot-card"><div class="bot-toolbar"><button class="text-button" type="button" id="bot-back">' + t("backList") + "</button></div><div class=\"bot-card-heading\"><div><h3>" + escapeHtml(bot.name) + '</h3><p class="bot-id">' + bot.id + '</p></div><span class="bot-status' + (bot.state === "running" ? "" : " unavailable") + '">' + (bot.state === "running" ? t("running") : t("unavailable")) + '</span></div><dl class="bot-values"><div><dt>CPU</dt><dd>' + (bot.cpu == null ? t("unavailable") : bot.cpu.toFixed(1) + "%") + "</dd></div><div><dt>RSS</dt><dd>" + bot.rss + "</dd></div><div><dt>ID</dt><dd>" + bot.id + "</dd></div></dl><p>" + t("logs") + '</p><pre class="bot-log">' + escapeHtml(bot.logs) + "</pre></section>";
    }
    var html = '<div class="bot-toolbar"><h2>' + t("bots") + '</h2></div><div class="bot-grid">';
    bots.forEach(function (bot) {
      html += '<article class="panel bot-card"><div class="bot-card-heading"><div><h3>' + escapeHtml(bot.name) + '</h3><p class="bot-id">' + bot.id + '</p></div><span class="bot-status' + (bot.state === "running" ? "" : " unavailable") + '">' + (bot.state === "running" ? t("running") : t("unavailable")) + '</span></div><dl class="bot-values"><div><dt>CPU</dt><dd>' + (bot.cpu == null ? "—" : bot.cpu.toFixed(1) + "%") + "</dd></div><div><dt>RSS</dt><dd>" + bot.rss + '</dd></div></dl><button class="text-button" type="button" data-bot="' + bot.id + '">' + t("viewDetail") + "</button></article>";
    });
    html += "</div>";
    return html;
  }

  function renderAudit() {
    var html = '<section class="panel"><div class="audit-list"><table><thead><tr><th>' + t("sampled") + "</th><th>" + t("action") + "</th><th>" + t("detail") + "</th></tr></thead><tbody>";
    audit.forEach(function (row) {
      html += "<tr><td class=\"mono\">" + row.time + "</td><td>" + row.action + "</td><td>" + escapeHtml(row.detail) + "</td></tr>";
    });
    html += "</tbody></table></div></section>";
    return html;
  }

  function renderApp() {
    var meta = pageMeta();
    var body = state.tab === "history" ? renderHistory()
      : state.tab === "processes" ? renderProcesses()
      : state.tab === "files" ? renderFiles()
      : state.tab === "review" ? renderReview()
      : state.tab === "bots" ? renderBots()
      : state.tab === "audit" ? renderAudit()
      : renderOverview();
    return '<div class="app-shell"><aside class="sidebar"><div class="brand"><span class="brand-icon">▣</span><span>Bot VM Ops<small>' + t("brandSub") + '</small></span></div><div class="workspace"><div><strong>' + t("host") + "</strong><span>" + t("demoHost") + '</span></div><span class="tiny-dot"></span></div><div class="nav-label">' + t("workspace") + '</div><nav aria-label="demo">' +
      navButton("overview", t("overview")) + navButton("history", t("history")) + navButton("processes", t("processes")) + navButton("files", t("files")) + navButton("review", t("review")) + navButton("bots", t("bots")) + navButton("audit", t("audit")) +
      '</nav><div class="sidebar-bottom"><div>' + t("note") + '</div><button class="logout" type="button" id="leave-demo">' + t("logout") + '</button><div class="version">BOT VM OPS · DEMO</div></div></aside><div class="main-shell"><header class="topbar"><div class="breadcrumb">' + t("workspace") + " / <strong>" + meta[0] + '</strong></div><div class="status-pill"><span class="tiny-dot"></span>' + t("live") + '</div></header><main class="dashboard"><div class="page-title"><div><div class="eyebrow">HOST OBSERVABILITY</div><h1>' + meta[0] + "</h1><p>" + meta[1] + '</p></div><div class="host-meta"><span>' + t("demoHost") + "</span><small>" + t("uptime") + " 3d 4h · " + t("sampled") + " " + nowLabel() + "</small></div></div>" +
      body + '<footer class="dashboard-footer"><span>' + t("sampled") + " " + nowLabel() + "</span><span>demo-linux</span></footer></main></div></div>";
  }

  function render() {
    var root = document.getElementById("demo-root");
    if (!root) return;
    root.innerHTML = state.entered ? renderApp() : renderLogin();
    bind();
  }

  function bind() {
    var enter = document.getElementById("enter-demo");
    if (enter) enter.addEventListener("click", function () {
      state.entered = true;
      try { sessionStorage.setItem(SESSION_KEY, "1"); } catch (_) {}
      render();
    });
    var leave = document.getElementById("leave-demo");
    if (leave) leave.addEventListener("click", function () {
      state.entered = false;
      try { sessionStorage.removeItem(SESSION_KEY); } catch (_) {}
      render();
    });
    document.querySelectorAll("[data-tab]").forEach(function (btn) {
      btn.addEventListener("click", function () {
        state.tab = btn.getAttribute("data-tab");
        state.botId = null;
        render();
      });
    });
    document.querySelectorAll("[data-range]").forEach(function (btn) {
      btn.addEventListener("click", function () {
        state.historyRange = btn.getAttribute("data-range");
        render();
      });
    });
    document.querySelectorAll("[data-sort]").forEach(function (btn) {
      btn.addEventListener("click", function () {
        state.procSort = btn.getAttribute("data-sort");
        render();
      });
    });
    var searchBtn = document.getElementById("proc-search-btn");
    var searchInput = document.getElementById("proc-search");
    if (searchBtn && searchInput) {
      searchBtn.addEventListener("click", function () {
        state.procQuery = searchInput.value;
        render();
      });
      searchInput.addEventListener("keydown", function (ev) {
        if (ev.key === "Enter") {
          state.procQuery = searchInput.value;
          render();
        }
      });
    }
    document.querySelectorAll("[data-path]").forEach(function (btn) {
      btn.addEventListener("click", function () {
        state.filePath = btn.getAttribute("data-path") || "";
        state.preview = null;
        render();
      });
    });
    var up = document.getElementById("file-up");
    if (up) up.addEventListener("click", function () {
      var parts = state.filePath.split("/").filter(Boolean);
      parts.pop();
      state.filePath = parts.join("/");
      state.preview = null;
      render();
    });
    document.querySelectorAll("[data-preview]").forEach(function (btn) {
      btn.addEventListener("click", function () {
        var path = btn.getAttribute("data-preview");
        var file = findFile(path);
        if (file) state.preview = { path: path, content: file.content || "" };
        render();
      });
    });
    var form = document.getElementById("review-form");
    if (form) form.addEventListener("submit", function (ev) {
      ev.preventDefault();
      var title = form.title.value.trim() || "Untitled pack";
      var creator = form.creator.value.trim() || "demo-operator";
      var path = form.path.value.trim() || "/home/demo/notes";
      packs.unshift({
        id: "pack-demo-" + String(packs.length + 1).padStart(2, "0"),
        title: title,
        creator: creator,
        path: path,
        created: "2027-01-02 05:20",
        expires: "2027-01-09 05:20",
        status: "active",
        visits: 0,
        files: ["todo.md"]
      });
      render();
    });
    document.querySelectorAll("[data-pack]").forEach(function (btn) {
      btn.addEventListener("click", function () {
        var id = btn.getAttribute("data-pack");
        state.expandedPack = state.expandedPack === id ? null : id;
        render();
      });
    });
    document.querySelectorAll("[data-mint]").forEach(function (btn) {
      btn.addEventListener("click", function () {
        var id = btn.getAttribute("data-mint");
        state.minted = "demo://review/" + id + "?ttl=24h";
        render();
      });
    });
    document.querySelectorAll("[data-open]").forEach(function (btn) {
      btn.addEventListener("click", function () {
        var id = btn.getAttribute("data-open");
        var pack = packs.filter(function (p) { return p.id === id; })[0];
        if (!pack) return;
        pack.visits += 1;
        state.reviewPreview = { title: pack.title, body: pack.files.join("\n") + "\n\nDemo preview only. Files never leave this page." };
        render();
      });
    });
    document.querySelectorAll("[data-revoke]").forEach(function (btn) {
      btn.addEventListener("click", function () {
        var id = btn.getAttribute("data-revoke");
        packs.forEach(function (p) { if (p.id === id) p.status = "revoked"; });
        if (state.minted && state.minted.indexOf(id) >= 0) state.minted = null;
        render();
      });
    });
    var closeReview = document.getElementById("close-review");
    if (closeReview) closeReview.addEventListener("click", function () {
      state.reviewPreview = null;
      render();
    });
    document.querySelectorAll("[data-bot]").forEach(function (btn) {
      btn.addEventListener("click", function () {
        state.botId = btn.getAttribute("data-bot");
        render();
      });
    });
    var back = document.getElementById("bot-back");
    if (back) back.addEventListener("click", function () {
      state.botId = null;
      render();
    });
  }

  function setLive(id, value, values, color) {
    var panel = document.querySelector('[data-live="' + id + '"]');
    if (!panel) return;
    var strong = panel.querySelector("strong");
    if (strong) strong.textContent = value;
    var old = panel.querySelector("svg.spark");
    if (old) old.outerHTML = spark(values, color);
  }

  function tick() {
    if (!state.entered) return;
    state.tick += 1;
    state.samples.push(sampleAt(Date.now(), state.tick + 30));
    if (state.samples.length > 30) state.samples.shift();
    processes.forEach(function (p, i) {
      p.cpu = Math.max(0, p.cpu + Math.sin(state.tick / 2 + i) * 0.4);
    });
    if (state.tab !== "overview") return;
    var s = current();
    setLive("cpu", s.cpu.toFixed(1) + "%", state.samples.map(function (x) { return x.cpu; }), "#0f9485");
    setLive("mem", s.mem.toFixed(0) + "%", state.samples.map(function (x) { return x.mem; }), "#438fc2");
    setLive("swap", s.swap.toFixed(0) + "%", state.samples.map(function (x) { return x.swap; }), "#9280d3");
    setLive("net", s.net.toFixed(2) + " MB/s", state.samples.map(function (x) { return x.net; }), "#0f9485");
    setLive("disk", s.disk.toFixed(2) + " MB/s", state.samples.map(function (x) { return x.disk; }), "#d5aa61");
    setLive("procs", String(s.procs), state.samples.map(function (x) { return x.procs; }), "#438fc2");
  }

  seedSamples();
  document.addEventListener("DOMContentLoaded", function () {
    render();
    setInterval(tick, 2000);
  });
  document.addEventListener("bot-vm-ops:locale", function () { render(); });
  window.addEventListener("storage", function (ev) {
    if (ev.key === STORAGE_KEY) render();
  });
})();
