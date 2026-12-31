# Bot VM Ops

A small self-hosted ops console for your own Linux machine: live CPU, memory, disk, and process views, a file manager for directories you authorize, and time-limited review links for folders that stay on the machine. The service listens on loopback by default. Copy the prompt below to your AI agent and it will install and enable the tool.

中文说明：[README.md](README.md)

## Install with your agent

Copy this whole prompt to the agent you already use (Codex, Claude Code, Cursor, Grok Bot, and others):

```
Install and enable Bot VM Ops on this Linux machine. Run: npx --yes skills add fenfenxu/bot-vmops --skill bot-vm-ops --yes
Then open the installed bot-vm-ops Skill and follow its Setup exactly: if the bot-vm-ops binary is missing, run the Skill's own scripts/install.sh; then start the service, finish initial configuration, and run health checks. Report the result in one or two sentences. Never print the login token, and do not read the token file contents.
```

The Skill downloads the Linux binary, checks SHA-256, installs into your user directory, starts the service, and verifies health. You do not need sudo, and you do not need to install the CLI separately.

Published packages target **Linux x86_64 and ARM64**. The prompt can fetch the Skill and binary from GitHub only after the public repository `fenfenxu/bot-vmops` is available and a Release is published.

## Using it through your agent

After install, talk to the agent in ordinary sentences. For example:

**Monitoring**
- "How are CPU, memory, and disk looking right now?"
- "Show me CPU and memory over the last hour."

**Processes**
- "Which processes are using the most memory?"
- "What is PID 1234?"

**Files**
- "List the files in my home directory."
- "Preview notes/todo.md."
- "Find files I changed recently."

**Review packs**
- "Make a 24-hour share link for this folder."
- "Revoke that review link."

**Bot management**
- "List the bots registered on this machine."
- "Show recent logs for worker-a."

**Troubleshooting**
- "Run doctor and tell me what this machine is missing."
- "The service looks down. Check it and start it again."

**Remote access from a phone**
- "I want to open the panel from my phone." Details: [remote access](docs/user/remote-access.md).

## Prefer the web console?

Open `http://127.0.0.1:9876` in a browser on the same machine. The login token file is `$HOME/.config/bot-vm-ops/token` (mode 0600). Use the path only; do not paste the token into chat or logs.

## Manual install

If you prefer to type the commands yourself, use npm, the GitHub Release installer, or a source build. See [install](docs/user/install.md). Installers place the binary only; start with `bot-vm-ops server start --file-root "$HOME"`.

## Running inside Grok Bot

Use this section only when the project lives at `/workspace/bot-vm-ops`. On a normal Linux host, use the agent prompt above.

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
| [Install](docs/user/install.md) | Agent prompt, npm, Release installer, source |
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
