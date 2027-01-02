# Bot VM Ops

A small self-hosted ops console for your own Linux machine: live CPU, memory, disk, and process views, a file manager for directories you authorize, and time-limited review links for folders that stay on the machine. The service listens on loopback by default. Copy the prompt below to your AI agent and it will install and enable the tool.

中文说明：[README.md](README.md)

## Install with your agent

Copy this whole prompt to the agent you already use (Codex, Claude Code, Cursor, Grok Bot, and others):

```
Install and enable Bot VM Ops on this Linux machine. Run: npx --yes skills add fenfenxu/bot-vmops --skill bot-vm-ops --yes
Then open the installed bot-vm-ops Skill and follow its Setup exactly: if the bot-vm-ops binary is missing, run the Skill's own scripts/install.sh; then start the service, finish initial configuration, and run health checks. Report the result in one or two sentences. Never print the login token, and do not read the token file contents.
After Setup succeeds, ask whether I want to open the console from a phone or another computer. If yes, follow the Skill's Remote access section: explain the two Cloudflare paths — a temporary trycloudflare.com URL with no account, and a stable hostname after Cloudflare sign-in. Wait for my choice before doing it. Never ask me for a Cloudflare password. When the public URL works, send me the link and tell me I can log in, view monitoring, browse files, create a review pack, and list bots.
```

The Skill downloads the Linux binary, checks SHA-256, installs into your user directory, starts the service, and verifies health. You do not need sudo, and you do not need to install the CLI separately.

Published packages target **Linux x86_64 and ARM64**. The public repository [fenfenxu/bot-vmops](https://github.com/fenfenxu/bot-vmops) is available, and Release [v0.3.8](https://github.com/fenfenxu/bot-vmops/releases/tag/v0.3.8) is published. The prompt can fetch the Skill and binary from GitHub.

## Access from your phone or another computer

The service still listens only on this machine. To open the panel from a phone, a Cloudflare Tunnel forwards a public HTTPS URL to the local port. Two paths:

1. **Try it first, no Cloudflare account.** The agent can open a temporary `https://….trycloudflare.com` URL. The hostname stops working when the tunnel process stops. Anyone with the URL can see the login page; the console token still protects the panel.
2. **Keep a stable address.** Sign in with the Cloudflare CLI (`cf`). If you do not have an account, create one on the login page. The agent only gives you the link and one-time code; it never asks for your password. After sign-in, if a domain is already on that Cloudflare account, bind a hostname such as `ops.example.com`. Cloudflare does **not** provide a default browsable hostname for a named tunnel: `*.cfargotunnel.com` is not a URL you can open, and `*.workers.dev` is a Workers hostname, not a Tunnel default. Without a domain, keep the temporary URL or add a domain to Cloudflare first.

Details: [remote access](docs/user/remote-access.md).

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
- "Mint a review link on the public URL and send it to me."
- "Revoke that review link."

**Bot management**
- "List the bots registered on this machine."
- "Show recent logs for worker-a."

**Troubleshooting**
- "Run doctor and tell me what this machine is missing."
- "The service looks down. Check it and start it again."

**Remote access from a phone**
- "I want to open the panel from my phone."
- "Give me a temporary link first; I don't want to register Cloudflare yet."
- "I already have a domain on Cloudflare. Bind a stable hostname."
- "Open that link and confirm the login page loads."

## Prefer the web console?

Open `http://127.0.0.1:9876` in a browser on the same machine. If remote access is already set up, open the `https://` URL the agent gave you. The login token file is `$HOME/.config/bot-vm-ops/token` (mode 0600). Use the path only; do not paste the token into chat or logs.

After login you can watch live metrics, browse files, and manage review packs. Before you send a review link to someone else, make sure they can reach the same public origin.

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
