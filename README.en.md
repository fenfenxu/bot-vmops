# Bot VM Ops

A small self-hosted ops console for your own Linux machine: live CPU, memory, disk, and process views, a file manager for directories you authorize, and time-limited review links for folders that stay on the machine. The service listens on loopback by default.

中文说明：[README.md](README.md)

> Console screenshots are not in this repository yet. After install and login, open `http://127.0.0.1:9876` to see the live overview, file manager, and review packs.

## Who it is for

- You run bots or agents on a Linux host or VM and want host metrics, a working-directory browser, and shareable review links.
- You want a user-level install that runs as your normal account, without root.
- Remote access from a phone or another computer is optional: add SSH forwarding or a Cloudflare Tunnel yourself.

Published packages target **Linux x86_64 and ARM64**. macOS can build from source and is used for development checks. The npm packages and GitHub Release installer currently ship Linux binaries only.

## Install

Pick one path. Installers place the binary only; they do not start the service. Use the **latest** GitHub Release or npm version.

### npm (Node.js 18+)

```sh
npx --yes @chufa/bot-vm-ops --version
npm install -g --include=optional --ignore-scripts @chufa/bot-vm-ops
bot-vm-ops --version
```

User-level prefix:

```sh
npm install -g --prefix "$HOME/.local" --include=optional --ignore-scripts @chufa/bot-vm-ops
"$HOME/.local/bin/bot-vm-ops" --version
```

### GitHub Release installer (no Node, Rust, or Docker)

```sh
curl --fail --show-error --location --proto '=https' --proto-redir '=https' \
  https://github.com/fenfenxu/bot-vm-ops/releases/latest/download/install.sh \
  -o /tmp/bot-vm-ops-install.sh
sh /tmp/bot-vm-ops-install.sh
"$HOME/.local/bin/bot-vm-ops" --version
```

The installer selects the architecture, checks SHA-256, and installs to `$HOME/.local/bin` by default.

### From source

You need Rust (see `rust-toolchain.toml`), a C compiler, Python 3.11+, and Node.js 22 (see `web/.nvmrc`).

```sh
python3 scripts/verify.py deps
python3 scripts/verify.py build
./target/release/bot-vm-ops --version
```

More install options: [docs/user/install.md](docs/user/install.md). Grok Bot workspace installs are in the section below.

## Start in three steps

```sh
bot-vm-ops doctor --json
bot-vm-ops server start --file-root "$HOME"
bot-vm-ops health --json
```

1. Open `http://127.0.0.1:9876`.
2. Sign in with the token. The default file is `$HOME/.config/bot-vm-ops/token` (mode 0600). Do not paste the token into chat or logs.
3. After login you can use overview, processes, history, files, bots, and review packs.

Without systemd, `doctor` can still exit 1. That is not an install failure. For a foreground process use `bot-vm-ops serve --file-root "$HOME"`. See [getting started](docs/user/getting-started.md) (Chinese).

## Daily use

- Live metrics and history charts
- File browse, upload, download, text edit, and preview inside authorized roots
- Review packs: register a local directory and mint an expiring share link
- Bot list, logs, and diagnosis (requires `bots.json`)
- `bot-vm-ops doctor` for a local capability check

Guides: [daily use](docs/user/daily-use.md), [review packs](docs/user/review-packs.md), [configuration](docs/user/configuration.md).

## Running inside Grok Bot

Use this section only when the project lives at `/workspace/bot-vm-ops`. On a normal Linux host, use the install methods above.

```sh
cd /workspace/bot-vm-ops
./install-bin.sh
mkdir -p data
./run.sh --token-file /workspace/bot-vm-ops/data/token --file-root /workspace
```

`install-bin.sh` copies the native binary out of the npm tree into `bin/`, so a restore that drops `node_modules` does not remove the program. To update, rerun `./install-bin.sh` and restart the service with whatever the platform allows. Details: [docs/user/grok-bot.md](docs/user/grok-bot.md).

## Background, remote access, upgrades

- Background: `bot-vm-ops server start|stop|restart|status|log`. This does not start the service at boot. See [running as a service](docs/user/service.md).
- Remote: the process still binds loopback. Set `--web-origin` for a tunnel or reverse proxy. Review links use `--public-base` or `BOT_REVIEW_PUBLIC_BASE` when you set them. See [remote access](docs/user/remote-access.md).
- Upgrade, uninstall, and data locations: [docs/user/upgrade.md](docs/user/upgrade.md).

## Docs

| Doc | Contents |
| --- | --- |
| [Getting started](docs/user/getting-started.md) | First start, token, login |
| [Install](docs/user/install.md) | npm, Release installer, source |
| [Daily use](docs/user/daily-use.md) | Console, files, bots, history, doctor |
| [Review packs](docs/user/review-packs.md) | Register, preview links, revoke |
| [Run as a service](docs/user/service.md) | `server` commands, systemd, launchd, watchdog script |
| [Remote access](docs/user/remote-access.md) | Tunnel, Access, `--web-origin` |
| [Upgrade and uninstall](docs/user/upgrade.md) | Per-channel upgrade, downgrade, data cleanup |
| [Configuration](docs/user/configuration.md) | serve flags, environment, directories, `bots.json`, `roots.json` |
| [FAQ](docs/user/faq.md) | doctor exit code, port in use, history database lock, and more |
| [中文 README](README.md) | Chinese overview |

Developer notes live in [docs/dev/](docs/dev/engineering.md). How to contribute: [CONTRIBUTING.md](CONTRIBUTING.md). Security reports: [SECURITY.md](SECURITY.md).

Licensed under [Apache-2.0](LICENSE).
