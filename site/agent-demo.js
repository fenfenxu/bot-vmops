/* Local Agent conversation demo. Fake data only. No network. */
(function () {
  var STORAGE_KEY = "bot-vm-ops.locale";
  var step = 0;

  var scenes = [
    {
      id: "metrics",
      prompt: { "zh-CN": "现在 CPU、内存和磁盘怎么样？", en: "How are CPU, memory, and disk looking right now?" },
      turns: [
        { role: "user", text: { "zh-CN": "现在 CPU、内存和磁盘怎么样？", en: "How are CPU, memory, and disk looking right now?" } },
        { role: "tool", text: { "zh-CN": "先确认服务可用，再读当前指标。", en: "Check that the service is ready, then read current metrics." }, cmd: "bot-vm-ops health --json\nbot-vm-ops system current --json" },
        { role: "agent", text: { "zh-CN": "服务是 ready（v0.3.8）。这台演示主机 CPU 约 22.7%，内存用了大约 4.6 / 7.6 GiB，根磁盘还剩约 18.4 GiB。数字都是演示数据。", en: "The service is ready (v0.3.8). On this demo host CPU is about 22.7%, memory is about 4.6 / 7.6 GiB used, and the root disk has about 18.4 GiB free. These numbers are demo data." } }
      ]
    },
    {
      id: "files",
      prompt: { "zh-CN": "列出家目录里的文件，再预览 notes/todo.md。", en: "List the files in my home directory, then preview notes/todo.md." },
      turns: [
        { role: "user", text: { "zh-CN": "列出家目录里的文件，再预览 notes/todo.md。", en: "List the files in my home directory, then preview notes/todo.md." } },
        { role: "tool", text: { "zh-CN": "在授权根目录里列目录并读取文本。", en: "List the authorized root and read the text file." }, cmd: "bot-vm-ops files list --json\nbot-vm-ops files read notes/todo.md --json" },
        { role: "agent", text: { "zh-CN": "授权根目录 /home/demo 里有 notes、logs、review-packs 和 README.txt。notes/todo.md 写着：晚间任务后看 CPU，并把 sprint 目录做成审阅包。", en: "The authorized root /home/demo contains notes, logs, review-packs, and README.txt. notes/todo.md says to check CPU after the evening job and share the sprint folder as a review pack." } }
      ]
    },
    {
      id: "review",
      prompt: { "zh-CN": "把 review-packs/sprint-notes 做成一个 24 小时有效的分享链接。", en: "Make a 24-hour share link for review-packs/sprint-notes." },
      turns: [
        { role: "user", text: { "zh-CN": "把 review-packs/sprint-notes 做成一个 24 小时有效的分享链接。", en: "Make a 24-hour share link for review-packs/sprint-notes." } },
        { role: "tool", text: { "zh-CN": "CLI 没有审阅包子命令。先确认目录，再走本机管理接口，不打印 token。", en: "The CLI has no review-pack subcommand. Confirm the folder, then call the local admin API without printing the token." }, cmd: "bot-vm-ops files list review-packs --json\nPOST /api/admin/packs\nPOST /api/admin/packs/pack-demo-01/preview  {\"ttl_hours\":24}" },
        { role: "agent", text: { "zh-CN": "审阅包已登记，24 小时后过期。演示链接是 https://ops.example.com/review/packs/pack-demo-01/demo-capability/ 。对方打开即可预览，不需要控制台 token。这是示例源站，不是真实部署。", en: "The review pack is registered and expires in 24 hours. The demo link is https://ops.example.com/review/packs/pack-demo-01/demo-capability/ . The other person can preview it without the console token. This is an example origin, not a real deployment." } }
      ]
    },
    {
      id: "bots",
      prompt: { "zh-CN": "列出这台机器上登记的 Bot，并看看 worker-a 最近的日志。", en: "List the bots registered on this machine, and show recent logs for worker-a." },
      turns: [
        { role: "user", text: { "zh-CN": "列出这台机器上登记的 Bot，并看看 worker-a 最近的日志。", en: "List the bots registered on this machine, and show recent logs for worker-a." } },
        { role: "tool", text: { "zh-CN": "读取 Bot 列表和有界日志尾部。", en: "Read the bot list and a bounded log tail." }, cmd: "bot-vm-ops bots list --json\nbot-vm-ops bots logs worker-a --path app.log --tail-lines 200 --json" },
        { role: "agent", text: { "zh-CN": "登记了 3 个 Bot：worker-a、worker-b 在跑，scout-c 当前不可用。worker-a 最近日志显示它接了 demo-17，写了 notes/todo.md，然后空闲。", en: "Three bots are registered: worker-a and worker-b are running, scout-c is currently unavailable. Recent worker-a logs show it accepted demo-17, wrote notes/todo.md, then went idle." } }
      ]
    }
  ];

  var ui = {
    "zh-CN": { you: "你", agent: "Agent", tool: "Agent 调用", nextHint: "点左侧问题，或按「下一步」把这段对话走完。", done: "四段典型用法都演示完了。可以重来，或去 CLI / 控制台演示继续看。" },
    en: { you: "You", agent: "Agent", tool: "Agent call", nextHint: "Click a question on the left, or press Next to walk through the conversation.", done: "All four typical flows are done. Reset, or continue in the CLI / console demo." }
  };

  function locale() {
    try {
      var stored = localStorage.getItem(STORAGE_KEY);
      if (stored === "zh-CN" || stored === "en") return stored;
    } catch (_) {}
    return (navigator.language || "en").toLowerCase().indexOf("zh") === 0 ? "zh-CN" : "en";
  }
  function loc(map) { return map[locale()] || map.en; }
  function t(key) { return (ui[locale()] || ui.en)[key]; }

  function renderPrompts() {
    var root = document.getElementById("agent-prompts");
    if (!root) return;
    root.innerHTML = scenes.map(function (scene, index) {
      return '<button type="button" class="agent-prompt' + (index === step ? " is-active" : "") + '" data-scene="' + index + '">' + loc(scene.prompt) + "</button>";
    }).join("");
    root.querySelectorAll("[data-scene]").forEach(function (btn) {
      btn.addEventListener("click", function () {
        step = Number(btn.getAttribute("data-scene"));
        renderThread(false);
        renderPrompts();
      });
    });
  }

  function bubble(turn) {
    var role = turn.role;
    var label = role === "user" ? t("you") : role === "tool" ? t("tool") : t("agent");
    var html = '<article class="agent-bubble ' + role + '"><strong>' + label + "</strong><p>" + loc(turn.text) + "</p>";
    if (turn.cmd) html += "<pre>" + turn.cmd + "</pre>";
    html += "</article>";
    return html;
  }

  function renderThread(fullScene) {
    var root = document.getElementById("agent-thread");
    if (!root) return;
    if (step >= scenes.length) {
      root.innerHTML = '<p class="agent-done">' + t("done") + "</p>";
      return;
    }
    var scene = scenes[step];
    var visible = fullScene ? scene.turns.length : Math.min(scene.turns.length, 1);
    if (fullScene) {
      root.innerHTML = scene.turns.map(bubble).join("");
    } else {
      root.innerHTML = '<p class="agent-hint">' + t("nextHint") + "</p>" + bubble(scene.turns[0]);
    }
    root.scrollTop = root.scrollHeight;
    root.setAttribute("data-visible", String(visible));
  }

  function advance() {
    var root = document.getElementById("agent-thread");
    if (!root || step >= scenes.length) return;
    var scene = scenes[step];
    var shown = root.querySelectorAll(".agent-bubble").length;
    if (shown < scene.turns.length) {
      root.innerHTML = scene.turns.slice(0, shown + 1).map(bubble).join("");
      return;
    }
    step += 1;
    renderPrompts();
    renderThread(false);
  }

  function boot() {
    step = 0;
    renderPrompts();
    renderThread(false);
    var next = document.getElementById("agent-next");
    var reset = document.getElementById("agent-reset");
    if (next) next.addEventListener("click", advance);
    if (reset) reset.addEventListener("click", function () {
      step = 0;
      renderPrompts();
      renderThread(false);
    });
  }

  document.addEventListener("DOMContentLoaded", boot);
  document.addEventListener("bot-vm-ops:locale", function () {
    renderPrompts();
    renderThread(true);
  });
  window.addEventListener("storage", function (ev) {
    if (ev.key === STORAGE_KEY) {
      renderPrompts();
      renderThread(true);
    }
  });
})();
