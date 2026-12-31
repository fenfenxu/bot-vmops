# 分发与发布维护

用户安装、升级和卸载见 [docs/user/install.md](../user/install.md) 与 [docs/user/upgrade.md](../user/upgrade.md)。下文保留维护者需要的打包、发布和验收说明。

面向 Grok Bot、Muse、Dot 内部的 Linux 环境，采用两条安装入口：npm 包和用户目录二进制安装脚本。默认不要求 sudo、Docker、Rust 编译器或 systemd。是否允许下载、执行、常驻、读取系统数据及开放端口，需要在实际平台逐项验证；目前没有三家平台的实测兼容结论。

## 当前完成度

- `scripts/install.sh`：Linux x86_64 / aarch64 选择、HTTPS 下载或离线安装、SHA-256 校验、同文件系统原子替换；只安装程序，不启动服务、不改 shell 配置、不删除数据。
- `packaging/npm/`：npm 启动入口。发布时用两个固定版本的可选平台包携带原生程序，不使用 postinstall 下载或编译。安装允许禁用 lifecycle scripts；仍需启用 optional dependencies。
- `scripts/prepare_release.py`：用两个已有 Linux 静态二进制生成发布文件和 npm 包目录；支持自定义 npm scope，检查 ELF 架构和动态解释器，输出校验清单。
- `skills/bot-vm-ops/`：可分发的 Bot VM Ops CLI Agent Skill。可通过 skills CLI 按名称安装；具体使用边界见 [Skill 文档](../../skills/bot-vm-ops/SKILL.md)。
- `tests/test_distribution.py`：离线安装、升级保护、损坏校验、架构选择、npm 打包安装卸载、启动参数/退出码/信号行为。

仓库已接入 GitHub Actions 双架构构建、npm 发布与 GitHub Release；项目仓库为 [fenfenxu/bot-vm-ops](https://github.com/fenfenxu/bot-vm-ops)。`v0.2.0` GitHub Release 已发布，含 Linux x86_64 / aarch64 二进制、安装器和 SHA-256 清单；三个 npm 包也已发布，双架构真实 registry 安装验收通过。npm 首发时遇到的 E404/E403 已解决。Grok Bot、Muse、Dot 三家虚拟机兼容性仍未实测。源码 npm 模板保持 `private: true` 以阻止误发布；正式流水线通过 `--npm-public` 生成三个 `private: false` 的发布包，包名为 `@chufa/bot-vm-ops` 及同 scope 的两个平台包。`web/package.json` 是构建工程，不作为 npm 应用分发。

## GitHub 自动构建与发布

检查和 Linux 构建在 GitHub 托管 runner 上执行：x86_64 用 `ubuntu-latest`，aarch64 用 `ubuntu-24.04-arm`。推送前在本机运行 `make doctor` 和 `make verify-app` 仍然有用。

- `.github/workflows/check.yml`：`pull_request`、`workflow_dispatch`，以及 push 到 `main`。这三种情况都会先做 x86_64 musl `cargo check`，再调用共享 Linux 构建，保留两个架构的二进制供开发者下载。没有单独的发布分支；其他分支的 push 不触发 CI，需要开 PR 或手动运行。同一分支的 push、PR 和手动运行共用并发组 `ci-${{ github.workflow }}-${{ github.head_ref || github.ref_name }}`，`cancel-in-progress: true`，排队里只留最新一次。`.github/workflows/linux.yml` 不单独设置 concurrency，避免发布调用它时取消正在进行的标签构建。
- `.github/workflows/linux.yml`：x86_64 与 aarch64 两个矩阵条目使用同一组 runner 标签，并排队执行。x86_64 运行 `make verify-app`、`make build` 和原生 musl 构建；`scripts/smoke_distribution.py` 校验 ELF，离线安装，并在临时目录做短时服务检查。aarch64 在这台 x86_64 机器上交叉编译 `aarch64-unknown-linux-musl`，随后用 `--elf-only` 检查静态 ELF。
- `.github/workflows/release.yml`：标签 `v*` 必须与 `Cargo.toml` 版本一致。并发组是 `release-${{ github.ref }}`，`cancel-in-progress: false`：不同标签互不取消，同标签的重试也不中断正在进行的发布。构建复用上面的流程，生成 assets 和三个 npm tarball。npm Trusted Publishing 仍使用 `id-token: write`。x86_64 上验收本地 npm 包；默认发布 npm 时，还要等 registry integrity 匹配并在这台 runner 上从公开 registry 安装成功，之后才公开 GitHub Release。aarch64 npm 包随发布产物一起上传，本工作流不执行它。把 `NPM_PUBLISH_ENABLED` 设为 `false` 时跳过 npm 上传和 registry 安装检查，通过 x86_64 本地包验收后可只发布 GitHub Release。失败不公开 GitHub Release；已发布的 npm 版本不能覆盖，重试时仅跳过 integrity 一致的包。

runner 用户需要一次性准备编译器。[`scripts/ensure_linux_cc.sh`](../../scripts/ensure_linux_cc.sh) 在工具已存在时直接跳过：

- 主机 C 编译器：`cc` 或 `gcc`（Debian/Ubuntu 包 `build-essential`）。`make verify-app` 和 `make build` 会编译主机目标。
- x86_64 musl：`musl-gcc` 或 `x86_64-linux-musl-gcc`。有免密 sudo 时，脚本执行 `sudo apt-get install --yes musl-tools`。
- aarch64 musl：`aarch64-linux-musl-gcc`。`musl-tools` 不包含这个交叉编译器。可放在 `PATH`，或解压到 `$HOME/.local/aarch64-linux-musl-cross/`。脚本发现缓存目录后把它加入后续步骤的 `PATH`。
- 没有免密 sudo 时，脚本跳过 apt 并写明原因。主机 C 编译器仍缺失则失败。musl 编译器仍缺失时，从 `https://musl.cc` 下载对应的 `*-linux-musl-cross` 工具链到 `$HOME/.local`，这个下载不使用 sudo。
- `rustup` 或发布用的 `gh` 不在 `PATH` 时，[`scripts/ensure_rustup.sh`](../../scripts/ensure_rustup.sh) 和 [`scripts/ensure_gh.sh`](../../scripts/ensure_gh.sh) 安装到 runner 用户目录，不使用 sudo。

三个 npm 包已经完成首次发布。后续标签默认发布 npm 包；只有明确需要 GitHub Release 与免 npm 安装器、并跳过 registry 发布时，才把 GitHub 变量 `NPM_PUBLISH_ENABLED` 设为 `false`。可用已授权的 `NPM_TOKEN` Secret 发布，或在三个 npm 包的发布设置中配置 Trusted Publisher（GitHub 用户 `fenfenxu`、仓库 `bot-vm-ops`、workflow `release.yml`）后通过 OIDC 发布。确认 trusted publishing 实际成功后可删除 `NPM_TOKEN`；保留 Secret 时需在到期前轮换。仓库变量 `NPM_PACKAGE_NAME` 可覆盖包名，修改前确认新 scope 所有权。[npm Trusted Publisher 文档](https://docs.npmjs.com/trusted-publishers/)。

维护者提交并推送完整代码后，通过与 `Cargo.toml` 版本一致的新标签发布。发布前运行预检脚本确认版本一致、工作区干净、上游已同步、`make verify-app` 通过；安装了 musl 工具链时还会额外执行 Linux target 的 `cargo check`，提前暴露 `cfg(target_os = "linux")` 代码在本机不可见的编译错误：

```sh
make pre-release VERSION=X.Y.Z
git tag vX.Y.Z
git push origin main vX.Y.Z
```

后续版本先更新 `Cargo.toml` 和对应 `Cargo.lock` 中的应用版本。仅支持稳定版本标签，不支持预发布版本。上传期间先创建草稿，附件全部成功上传后自动公开；失败运行可重试并补齐未公开的草稿。已公开的 Release 不会覆盖，后续变更使用新版本标签。Actions artifact 用于开发下载，普通用户从 Release assets 安装。

普通用户从 GitHub Release 下载 `install.sh`、`SHA256SUMS` 和对应架构二进制，再执行安装。完整命令见 [README](../../README.md)。换版本时使用新的空下载目录，或明确选择 `--tag vX.Y.Z`，避免混用旧文件。匿名安装器不接收 GitHub 认证 token；工作流不会更改仓库可见性。

CI 跑在 GitHub 托管 runner 上。一次通过只证明这次实际执行的 x86_64 测试、短测和 aarch64 静态 ELF，不证明 ARM 实机运行、24 小时稳定性或 Grok Bot 常驻机制。检查工作流不访问 npm 公开 registry；发布工作流在启用 npm 发布时，会在 x86_64 托管 runner 上做 registry 安装。报告位于 `.artifacts/verify/`、`.artifacts/monitor/` 和 `.artifacts/distribution/`，无论成功失败都保留 evidence artifact。2026-10-15 的 [首次双架构 CI](https://github.com/fenfenxu/bot-vm-ops/actions/runs/38723945634) 使用的是当时的 GitHub 托管原生 runner，记录的是那一次运行。

## 用户安装流程

可用一条命令安装二进制和 Codex 用户级 Skill：

```sh
set -eu
install_dir="$(mktemp -d)"
trap 'rm -rf "$install_dir"' EXIT
curl --fail --show-error --location --proto '=https' --proto-redir '=https' \
  https://github.com/fenfenxu/bot-vm-ops/releases/latest/download/install.sh \
  -o "$install_dir/install.sh" && \
sh "$install_dir/install.sh" --bin-dir "$HOME/.local/bin" && \
npx skills add fenfenxu/bot-vm-ops --skill bot-vm-ops --agent codex --global --yes
```

该流程需要 Linux x86_64 或 aarch64、curl、Node.js/npm 和公开的 GitHub 仓库。只安装 Skill 时运行 `npx skills add fenfenxu/bot-vm-ops --skill bot-vm-ops --agent codex --global --yes`。skills CLI 按 GitHub 仓库中的 `skills/` 目录发现技能；安装程序本身不负责启动 Bot VM Ops 服务。启动、探活与安全约束见 Skill 内的 **Setup** 节；产品站 For Agent Prompt 也是「装 CLI → 装 Skill → 按 Setup 启用」。

默认公开包名是 `@chufa/bot-vm-ops`；当前已发布版本为 `0.2.0`，固定版本安装时应选择 registry 中实际存在的版本。

有 npm 时，使用明确版本及可写的用户目录：

```sh
npm install -g --prefix "$HOME/.local" --include=optional --ignore-scripts @chufa/bot-vm-ops@0.2.0
"$HOME/.local/bin/bot-vm-ops" --help
```

Grok Bot 的 `/workspace` 可用于长期文件，但平台回灌可能清除 `node_modules`。如果项目位于 `/workspace/bot-vm-ops`，运行仓库提供的 `install-bin.sh`，它会把 npm 平台包里的原生程序复制到 `/workspace/bot-vm-ops/bin/bot-vm-ops`；用 `run.sh` 从该持久路径启动：

```sh
cd /workspace/bot-vm-ops
./install-bin.sh                 # 可选：./install-bin.sh 0.2.0 固定到已发布版本
mkdir -p data
./run.sh --token-file /workspace/bot-vm-ops/data/token --file-root /workspace
```

恢复后若 `npm/node_modules` 不存在，重跑 `install-bin.sh` 即可。更新该渠道也通过此脚本重装二进制，随后按平台机制重启服务。普通全局 npm 安装的 `update` 命令仍适用于其原始 npm/bin 入口。

npm 入口需要 Node 18+，根据 Linux x64 / arm64 安装对应平台包。启动时 Node 只定位可执行文件，随后退出，shell 用 `exec` 启动原生程序，不留下 Node 常驻进程。安装到相同目录的 npm 入口是软链接，直接二进制安装器会拒绝覆盖它；切换渠道前应先卸载旧入口，或选不同目录。

没有 npm 时，下载**真实发布页同一版本**的 `install.sh`，检查后执行：

```sh
sh ./install.sh --bin-dir "$HOME/.local/bin"
"$HOME/.local/bin/bot-vm-ops" --help
```

发布生成的脚本已固定版本和下载根地址。源码中的脚本没有默认发布地址，需显式传 `--version` 和 `--base-url`。脚本只允许 HTTPS 下载及 HTTPS 重定向；下载 SHA256SUMS 与对应二进制，验证通过后替换现有程序。HTTPS 与可信发布地址负责来源信任，SHA-256 检查下载一致性，不等同于独立签名验证。

离线安装：从可信的同一发布版本下载目标架构程序和 SHA256SUMS，然后运行：

```sh
sh scripts/install.sh --version 0.2.0 --asset-dir /absolute/path/to/assets \
  --bin-dir /absolute/path/to/user-bin
```

升级：npm 安装使用 `bot-vm-ops update --check` 只读检查，`bot-vm-ops update` 安装最新稳定版本；`--version X.Y.Z` 安装明确版本（含显式回退），`--json` 返回机器可读结果。更新根据当前安装位置恢复原来的全局 prefix，不会误装到默认系统目录；可选依赖保持开启，lifecycle scripts 禁用。不指定版本时不会降级。更新命令不启动采集器、不需要服务凭据、不删除应用数据，也不自动重启运行中的服务。更新结束后重启服务，再检查 `--version` 和 `health --json`。也可以使用相同 prefix 的 `npm install -g ... @latest`。独立二进制渠道使用新 Release 的安装脚本，CLI 会提示对应渠道。

Web 界面侧边栏版本号旁提供「检查更新」按钮，调用 `GET /api/update/check` 返回当前版本、registry 最新版本及可复制的更新说明文本。用户复制后发送给 Bot 执行升级，Web 服务本身不执行更新。

卸载：npm 使用相同 prefix 执行 `npm uninstall -g --prefix "$HOME/.local" @chufa/bot-vm-ops`；二进制渠道仅删除安装目录中的 `bot-vm-ops` 文件。操作前先按应用和平台支持的方式停止服务。数据和凭据应始终置于 npm prefix 之外。

## 虚拟机运行契约

安装和常驻分开处理。基础能力是普通用户运行 `serve`；只有环境支持时才使用用户级 systemd 或平台的进程管理机制。`nohup` 不能保证跨任务、平台回收或重建后继续运行，安装成功也不能证明后台服务可以长期存活。

应用已提供只读的 `doctor --json`，返回 schema/version、检查结果、证据和恢复建议。检查架构、默认配置/数据/日志目录、`/proc` 与 `/sys` 可读性、默认端口和 systemd socket。检查结果区分 available、unavailable 和 unsupported；Linux 行为仍需原生验收，详见[工程验证](engineering.md)。

应用需支持显式指定配置、数据和日志目录，默认遵循 XDG 用户目录，允许改到平台的持久工作区。二进制可以重装，配置和历史库应独立保留；目录是否持久由平台保证并需验证。Grok Bot 官方文档说明 `/workspace` 用于长期文件，手动安装的软件应视为可替换：[Use the computer and apps](https://docs.x.ai/grok-bot/computer-and-apps)。Muse 和 Dot 的对应目录及恢复行为仍需实测，不套用这个路径。

对 Agent 提供一个公开安装说明链接，写明平台/架构、明确版本、两种安装入口、验证步骤和错误恢复。用户可以直接让 Agent 按链接安装；此方式不要求先成为各平台官方插件。

## 准备一次发布

先按 [工程验证](engineering.md) 完成应用和前端构建、资源脱离源码验证，以及两种 Linux 架构的真实运行验证。当前打包器接收已构建的静态 Linux ELF；推荐 musl 目标，但工具链、原生依赖和实际链接状态仍需验证。ELF 格式检查不能证明程序可运行或完全没有其他运行依赖。

```sh
python3 scripts/prepare_release.py \
  --version 0.1.0 \
  --package-name @YOUR_SCOPE/bot-vm-ops \
  --base-url https://github.com/YOUR_OWNER/YOUR_REPO/releases/download \
  --linux-x86_64 /absolute/path/to/x86_64/bot-vm-ops \
  --linux-aarch64 /absolute/path/to/aarch64/bot-vm-ops \
  --output .artifacts/releases/0.1.0
```

输出：

```text
0.1.0/
  assets/
    bot-vm-ops-v0.1.0-linux-x86_64
    bot-vm-ops-v0.1.0-linux-aarch64
    install.sh
    SHA256SUMS
  npm/
    bot-vm-ops/
    bot-vm-ops-linux-x64/
    bot-vm-ops-linux-arm64/
  release.json
```

`release.json` 如实标记尚未发布、打包器尚未验证 Linux 运行。打包器不上传产物、不执行 npm publish，也不自动生成通过验收的声明。

本项目源码采用 [Apache-2.0](../../LICENSE)，版权主体为刘旭。`v0.2.0` 的 npm 包和依赖声明在许可证决定前生成，metadata 记录 `UNLICENSED`；本次之后准备的 npm 包会写入 `Apache-2.0`，不会重写已发布版本。公开发布使用 `--npm-public --repository https://github.com/fenfenxu/bot-vm-ops --notices <生成的依赖声明>`；包中包含 Rust、前端和 Rust 标准库依赖许可声明，仅包含启动器、更新器与原生程序，不上传 Rust/Vue 源码。`collect_notices.py` 从锁定依赖和本地缓存收集声明，缺失时失败。`npm_release.py` 检查 tarball 文件白名单和 integrity，只有显式 `--publish` 才上传。GitHub Release 使用 `vX.Y.Z` 标签。

## 验证

```sh
python3 -B -m unittest discover -s tests -p test_distribution.py -v
make verify
```

测试只访问临时目录、使用离线 npm 缓存，不访问 registry。模拟 Linux 架构及平台元数据的测试运行在 Mac 上；npm smoke test 的 `--force` 仅用于允许测试宿主安装 Linux 元数据包，**不是用户安装建议**。测试 shell payload 与 ELF 格式 fixture 都不是产品二进制，不能据此宣布 Linux 或三家平台兼容。

发布验收应在 Linux x86_64、ARM64 分别完成 npm 和免 npm 安装，检查版本、CLI、前台服务、实际可用的后台运行机制、升级重启、持久数据和卸载保留，并在 Grok Bot、Muse、Dot 上分别记录允许/禁止/未验证的能力。

npm 的平台过滤、bin 与 optionalDependencies 按 [package.json 官方契约](https://docs.npmjs.com/cli/v11/configuring-npm/package-json/)组织。
