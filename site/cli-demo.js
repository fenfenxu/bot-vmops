/* Local CLI demo. Fake JSON shaped like the real bot-vm-ops CLI. No network. */
(function () {
  var STORAGE_KEY = "bot-vm-ops.locale";
  var history = [];

  var commands = [
    { id: "health", cmd: "bot-vm-ops health --json", group: "health" },
    { id: "doctor", cmd: "bot-vm-ops doctor --json", group: "health" },
    { id: "system", cmd: "bot-vm-ops system current --json", group: "monitor" },
    { id: "processes", cmd: "bot-vm-ops processes list --sort memory --limit 20 --json", group: "monitor" },
    { id: "filesList", cmd: "bot-vm-ops files list --json", group: "files" },
    { id: "filesRead", cmd: "bot-vm-ops files read notes/todo.md --json", group: "files" },
    { id: "filesMkdir", cmd: "bot-vm-ops files mkdir review-packs/demo --json", group: "review" },
    { id: "reviewNote", cmd: "", group: "review", note: true },
    { id: "bots", cmd: "bot-vm-ops bots list --json", group: "bots" },
    { id: "botLogs", cmd: "bot-vm-ops bots logs worker-a --path app.log --tail-lines 200 --json", group: "bots" }
  ];

  var messages = {
    "zh-CN": {
      health: "健康检查",
      doctor: "环境检查",
      monitor: "监控 / 进程",
      files: "文件",
      review: "审阅包准备",
      bots: "Bot",
      reviewChip: "审阅包没有 CLI 子命令",
      welcome: "演示终端已就绪。点左侧命令，或输入真实 CLI。JSON 写到这里，对应真实产品的 stdout。",
      unknown: "演示里没有这条命令。请使用左侧列出的真实子命令。",
      reviewExplain: "真实 CLI 没有 review 子命令。Skill 会先运行 files mkdir，再调用本机 POST /api/admin/packs 与 POST /api/admin/packs/<pack_id>/preview。下面是演示用的接口 JSON，pack_url 使用示例源站，不含真实 token。",
      ran: "已运行"
    },
    en: {
      health: "Health",
      doctor: "Doctor",
      monitor: "Metrics / processes",
      files: "Files",
      review: "Review-pack prep",
      bots: "Bots",
      reviewChip: "No review CLI subcommand",
      welcome: "Demo terminal ready. Click a command on the left, or type a real CLI command. JSON appears here, matching the product stdout shape.",
      unknown: "This demo does not include that command. Use a real subcommand from the list.",
      reviewExplain: "The real CLI has no review subcommand. The Skill first runs files mkdir, then calls local POST /api/admin/packs and POST /api/admin/packs/<pack_id>/preview. Below is demo API JSON. pack_url uses an example origin and no real token.",
      ran: "Ran"
    }
  };

  function locale() {
    try {
      var stored = localStorage.getItem(STORAGE_KEY);
      if (stored === "zh-CN" || stored === "en") return stored;
    } catch (_) {}
    return (navigator.language || "en").toLowerCase().indexOf("zh") === 0 ? "zh-CN" : "en";
  }
  function t(key) {
    var bag = messages[locale()] || messages.en;
    return bag[key] || messages.en[key] || key;
  }
  function wrap(data) {
    return JSON.stringify({ schema_version: 1, data: data }, null, 2);
  }

  var outputs = {
    health: wrap({ status: "ready", version: "0.3.8", sampled_at_unix_ms: 1798867200000, sample_age_ms: 820 }),
    doctor: wrap({
      status: "available",
      version: "0.3.8",
      checked_at_unix_ms: 1798867200000,
      checks: [
        { id: "platform", status: "available", target: "linux/x86_64", evidence: "supported Linux architecture", recommendation: "" },
        { id: "service_port", status: "available", target: "127.0.0.1:9876", evidence: "loopback port is free or owned by this service", recommendation: "" }
      ]
    }),
    system: wrap({
      sampled_at_unix_ms: 1798867200000,
      platform: "linux",
      architecture: "x86_64",
      scope: "visible_os",
      uptime_seconds: 273600,
      cpu_count: 4,
      cpu_percent: 22.7,
      memory_total_bytes: 8160437862,
      memory_used_bytes: 4896262717,
      memory_available_bytes: 3264175145,
      swap_total_bytes: 2147483648,
      swap_used_bytes: 171798692,
      load_average: [0.42, 0.38, 0.31],
      disks_sampled_at_unix_ms: 1798867200000,
      disks: [
        { name: "demo-root", mount_point: "/", total_bytes: 42949672960, available_bytes: 19756849561, total_read_bytes: 120034, total_written_bytes: 88012, read_bytes_per_second: 1480000, written_bytes_per_second: 220000 }
      ],
      networks: [
        { name: "eth0", received_bytes: 90422112, transmitted_bytes: 44120990, received_bytes_per_second: 1048576, transmitted_bytes_per_second: 204800 }
      ]
    }),
    processes: wrap({
      sampled_at_unix_ms: 1798867200000,
      total_visible: 186,
      cached_count: 186,
      cache_truncated: false,
      matched_count: 3,
      offset: 0,
      limit: 20,
      sort: "memory",
      processes: [
        { pid: 1402, parent_pid: 1, start_time_unix_seconds: 1798600000, name: "python3", command_hint: "worker.py", status: "sleep", cpu_percent: 11.8, rss_bytes: 182000000, virtual_memory_bytes: 420000000, user_id: "1000" },
        { pid: 1550, parent_pid: 1, start_time_unix_seconds: 1798600100, name: "node", command_hint: "agent-runtime", status: "sleep", cpu_percent: 4.1, rss_bytes: 126000000, virtual_memory_bytes: 310000000, user_id: "1000" },
        { pid: 812, parent_pid: 1, start_time_unix_seconds: 1798590000, name: "bot-vm-ops", command_hint: "serve", status: "sleep", cpu_percent: 2.4, rss_bytes: 48600000, virtual_memory_bytes: 98000000, user_id: "1000" }
      ]
    }),
    filesList: wrap({
      root: "/home/demo",
      path: "",
      truncated: false,
      limit: 500,
      entries: [
        { name: "notes", kind: "directory", size_bytes: 0, modified_at_unix_ms: 1798675200000, blocked: false },
        { name: "logs", kind: "directory", size_bytes: 0, modified_at_unix_ms: 1798761600000, blocked: false },
        { name: "review-packs", kind: "directory", size_bytes: 0, modified_at_unix_ms: 1798848000000, blocked: false },
        { name: "README.txt", kind: "file", size_bytes: 186, modified_at_unix_ms: 1798416000000, blocked: false }
      ]
    }),
    filesRead: wrap({
      path: "notes/todo.md",
      content: "# Todo\n\n- Check CPU after the evening job\n- Share the sprint folder as a review pack\n",
      revision: "demo-revision-1"
    }),
    filesMkdir: wrap({ success: true }),
    bots: wrap({
      page: 1,
      per_page: 20,
      total: 3,
      total_pages: 1,
      bots: [
        { id: "worker-a", name: "Worker A", adapter_kind: "process", working_dir: "/home/demo", log_root: "/home/demo/logs", runtime: { cpu_percent: 8.6, rss_bytes: 190840832 } },
        { id: "worker-b", name: "Worker B", adapter_kind: "process", working_dir: "/home/demo", log_root: "/home/demo/logs", runtime: { cpu_percent: 3.2, rss_bytes: 132120576 } },
        { id: "scout-c", name: "Scout C", adapter_kind: "process", working_dir: "/home/demo", runtime: null }
      ]
    }),
    botLogs: wrap({
      lines: [
        { timestamp_unix_ms: 1798866601000, text: "05:10:01 info  accepted task demo-17" },
        { timestamp_unix_ms: 1798866608000, text: "05:10:08 info  wrote notes/todo.md" },
        { timestamp_unix_ms: 1798866619000, text: "05:10:19 info  idle" }
      ],
      returned_bytes: 96,
      scanned_bytes: 220,
      source_file_bytes: 220,
      truncated: false,
      rotated: false
    })
  };

  var reviewApi = JSON.stringify({
    register: {
      schema_version: 1,
      data: {
        pack_id: "pack-demo-01",
        title: "Sprint notes",
        creator: "demo-operator",
        created_at: "2027-01-01T16:42:00Z",
        expires_at: null,
        status: "pending",
        visits: 0,
        file_count: 2,
        pack_url: null,
        last_visit_at: null,
        files: [{ label: "summary.md" }, { label: "chart.txt" }]
      }
    },
    preview: {
      schema_version: 1,
      data: {
        pack_id: "pack-demo-01",
        title: "Sprint notes",
        creator: "demo-operator",
        created_at: "2027-01-01T16:42:00Z",
        expires_at: "2027-01-02T16:42:00Z",
        status: "active",
        visits: 0,
        file_count: 2,
        pack_url: "https://ops.example.com/review/packs/pack-demo-01/demo-capability/",
        last_visit_at: null,
        files: [{ label: "summary.md" }, { label: "chart.txt" }]
      }
    }
  }, null, 2);

  function normalize(value) {
    return String(value || "").trim().replace(/\s+/g, " ");
  }

  function findCommand(input) {
    var text = normalize(input);
    for (var i = 0; i < commands.length; i++) {
      if (commands[i].cmd && commands[i].cmd === text) return commands[i];
    }
    return null;
  }

  function renderOutput() {
    var el = document.getElementById("cli-output");
    if (!el) return;
    el.textContent = history.join("\n\n");
    el.scrollTop = el.scrollHeight;
  }

  function run(input) {
    var text = normalize(input);
    if (!text) return;
    var found = findCommand(text);
    if (!found) {
      history.push("$ " + text + "\n" + t("unknown"));
    } else {
      history.push("$ " + found.cmd + "\n" + outputs[found.id]);
    }
    renderOutput();
  }

  function showReview() {
    history.push("# " + t("reviewExplain") + "\n$ bot-vm-ops files mkdir review-packs/demo --json\n" + outputs.filesMkdir + "\n\n" + reviewApi);
    renderOutput();
  }

  function renderCommands() {
    var root = document.getElementById("cli-commands");
    if (!root) return;
    var html = "";
    var last = "";
    commands.forEach(function (item) {
      if (item.group !== last) {
        html += "<h2>" + t(item.group) + "</h2>";
        last = item.group;
      }
      if (item.note) {
        html += '<button type="button" class="cli-chip" data-review="1">' + t("reviewChip") + "</button>";
      } else {
        html += '<button type="button" class="cli-chip" data-cmd="' + item.cmd + '"><code>' + item.cmd + "</code></button>";
      }
    });
    root.innerHTML = html;
    root.querySelectorAll("[data-cmd]").forEach(function (btn) {
      btn.addEventListener("click", function () {
        var cmd = btn.getAttribute("data-cmd");
        var input = document.getElementById("cli-input");
        if (input) input.value = cmd;
        run(cmd);
      });
    });
    var reviewBtn = root.querySelector("[data-review]");
    if (reviewBtn) reviewBtn.addEventListener("click", showReview);
  }

  function boot() {
    history = [t("welcome")];
    renderCommands();
    renderOutput();
    var form = document.getElementById("cli-form");
    if (form) {
      form.addEventListener("submit", function (ev) {
        ev.preventDefault();
        var input = document.getElementById("cli-input");
        run(input ? input.value : "");
      });
    }
  }

  document.addEventListener("DOMContentLoaded", boot);
  document.addEventListener("bot-vm-ops:locale", function () {
    history = [t("welcome")];
    renderCommands();
    renderOutput();
  });
  window.addEventListener("storage", function (ev) {
    if (ev.key === STORAGE_KEY) {
      history = [t("welcome")];
      renderCommands();
      renderOutput();
    }
  });
})();
