# Changelog

## 0.3.8 - 2026-11-07

### Fixes

- Keep Review Pack playback usable when Media Chrome does not upgrade, and make download and fullscreen work on iPhone Safari. If the inlined library throws or `media-controller` / `media-play-button` do not upgrade, the viewer uses native `controls` (`playsinline` on video) plus the same download link. The fullscreen control calls `video.webkitEnterFullscreen()` when the Fullscreen API is unavailable, and falls back to it if `requestFullscreen` rejects. Download links request `?download=1` (`Content-Disposition: attachment`, `Content-Type: application/octet-stream`). Playback URLs stay inline with the media MIME, and Range behavior is unchanged. Desktop links also set the `download` attribute; iOS Safari omits it because that attribute can swallow the click.
- Serve single-range byte slices for local Review Pack files so the Style 3 viewer can play large MP4s. GET/HEAD without `Range` stays 200 and advertises `Accept-Ranges: bytes` (HEAD has no body). A valid single `Range` returns 206 with `Content-Range` and only that slice. Multi-range and unsatisfiable ranges return 416 with `Content-Range: bytes */size`. Playback responses keep their CSP, inline disposition, and media MIME. Hard links and the 512 MiB limit are unchanged.

### Changes

- Video preview shows Video.js seek buttons for 15 seconds centered above the progress bar on desktop and phone. Holding the picture plays at 2× and releasing restores the previous rate. Scrubbing the progress bar shows that timestamp in the stock thumbnail popup; local MP4s have no sprite sheet, so a second muted video seeks with Range and supplies one frame. Narrow audio keeps the stock ±10 second buttons visible above the progress bar.
- Play Review Pack and console audio and video with the Video.js 10.3.0 default skin (`video-skin` / `audio-skin`) instead of the custom control bar and Media Chrome. Stock controls cover play, progress, volume, fullscreen, and playback rate. Arrow keys seek 10 seconds; Shift+Arrow seeks 15 seconds. Chinese labels come from the Video.js `zh-CN` pack. MP3 cover art stays above the audio transport. A failed mount still falls back to native `controls`. The player script is inlined in the viewer; pack file CSP stays `script-src 'none'`.
- Disable the `bot-vm-ops mcp` product entry: the subcommand still parses but exits before opening stdio transport, and tells callers to use the JSON CLI or Agent Skill instead. MCP implementation code remains for a later remove-or-revive decision.
- Remove MCP from the public product site (`site/`) and README usage docs so marketing no longer presents MCP as a supported surface.

### Features

- Ship bilingual product-site changelog bodies from `CHANGELOG.md` (en) and `CHANGELOG.zh-CN.md` (zh-CN); `make site` requires matching version windows and `site/i18n.js` toggles them with the locale switch. Get-started / product leftovers (docs blurb, architecture diagram, Star CTA) are fully keyed.
- Extend console i18n to Audit, Bots, Review packs, FileManager dialogs/editor/roots, FileTree, previews, and charts.
- Add zh-CN / en localization for the product site (`site/i18n.js`, shared `bot-vm-ops.locale`) and the embedded Vue console (`vue-i18n`, language switch on login and sidebar). Browser smoke tests force zh-CN so Chinese role assertions stay stable.
- Expand the product-site get-started flow: For Agent (default) vs For Human paths, Cloudflare Tunnel domain-access guidance for reaching the local panel, and follow-on docs for Web, Skills, and CLI.
- Put a one-click copyable setup Prompt at the top of the For Agent get-started path so users can paste it into an Agent chat.
- Keep that Agent Prompt to three steps (install CLI, install Skill, run the Skill Setup flow) and add a Setup section to `skills/bot-vm-ops/SKILL.md` so service start and health checks live in the Skill instead of the pasteable Prompt.
- Add authenticated audio previews for MP3, M4A, AAC, WAV, OGG/OGA/Opus, and FLAC. Audio and video use the Video.js 10 default skin (play, progress, volume, playback rate, fullscreen) with Shift+Arrow 15-second seek on top of the stock 10-second keys; media reads retain signature checks and byte-range streaming.

## 0.3.7 - 2026-11-01

### Security

- Protect the service's own credentials and runtime files from every authorized root. The startup `--file-root` and all `roots.json` roots now share one deny list covering the token, history database, data/log/config directories and the installation directory, so a second root can no longer read `data/token`, `data/tunnel-token` or `run.sh`. Roots equal to or inside those runtime paths are ignored on startup and hot reload.
- Force `sandbox allow-scripts` and `Cross-Origin-Opener-Policy: same-origin` on HTML runtime previews, and keep SVG previews inert, so opening a preview URL directly no longer runs it with the panel's origin.
- Record every browser login attempt (success, invalid token, and rate-limited) in the operation audit with the client address, and lock a client for 15 minutes after 5 failures within 15 minutes (`429` + `Retry-After`). The limiter trusts a single `CF-Connecting-IP`, falls back to a shared `local` bucket, and is bounded to 4096 clients.

### Features

- Play audio and video in the local Review Pack Style 3 viewer with Media Chrome 4.2.1. The official esbuild IIFE is inlined into the viewer page, which upgrades `<audio>` and `<video>` with a Media Chrome control bar (play, time, progress, volume, and fullscreen on video). Native `controls` stay off, so the browser bar is not shown beside it. Pack file responses remain `script-src 'none'`; the library is not placed in pack HTML. Download, Markdown preview, and the double-click guard stay in place. Arrow keys still move between files.
- Add a local Review Packs page. Packs are directories on the machine running bot-vm-ops, registered in `review.sqlite`, and served by this process at `/review/packs/{id}/{token}/`. The public viewer matches Style 3 (no top title bar; desktop left rail and preview; mobile file list collapsed behind a hamburger icon; previous/next, path crumbs, and image/audio/video/markdown/html/pdf/text players). The viewer page allows inline script and style; pack file responses stay on `script-src 'none'`. A URL without the trailing slash redirects to the slash form so relative file paths stay under the token. The console can register a directory, mint or extend a preview URL, open it, and revoke it. Visit counts increase when the viewer is opened. Files are not uploaded to R2. Set `BOT_REVIEW_ROOT` and/or an authorized file root, and set `BOT_REVIEW_PUBLIC_BASE` to the origin that preview links should use.

### Fixes

- Serve hardlinked regular files from local Review Packs, and raise the single-file preview limit from 64 MiB to 512 MiB. A file over that limit returns HTTP 413 with the Chinese reason in the page; other file-open `Invalid` errors return HTTP 400 with their message. Both used to be the generic “链接无效或已失效” 404. Symlinks, directories, and path checks are unchanged. File-manager upload and download stay at 64 MiB.
- Render Markdown in the local Review Pack Style 3 viewer. `.md` and `.markdown` files are parsed in the viewer page with marked 18.1.1 and sanitized with DOMPurify 3.4.17 before insertion, so headings, lists, links, and code show as HTML. Unsafe tags, inline handlers, and non-pack URLs are removed. If rendering fails, the viewer shows the escaped source. Pack files stay `text/plain` with `script-src 'none'`. PDF preview is unchanged.
- Stop the local Review Pack Style 3 viewer from enlarging on double-click or double-tap. Image preview no longer toggles a zoomed layout on click: the first click of a double-click expanded the image, and the reflow could move it out from under the pointer so the second click never toggled it back. The page now uses `touch-action: manipulation` and cancels double-click default actions outside video, audio, and form controls. Pinch-zoom and browser or OS zoom stay available; the rail, drawer toggle, and mobile navigation are unchanged.
- Fix SIGHUP roots reload dropping the `--file-root` startup root from `/api/roots` and opening newly added roots without the protected list; the startup root now stays visible and locked across reloads.

## 0.3.6 - 2026-10-20

### Fixes

- Fix Grok per-agent discovery dropping every `DISPLAY` matcher: the real `~/.sand-window-assignments.json` stores each window as a bare integer (`{"<uuid>": 3}`) while the parser only accepted the object form, so every discovered grok-agent Bot reported `no_supported_match_condition` with no process, RSS or CPU data. Bare integers are now accepted alongside the object forms.
- Fix `roots add` path validation silently accepting non-canonical paths on Linux: `Path` equality is semantic and `join("./x")` drops the dot, so `/a/./b` passed the canonical comparison (macOS only rejected it because `/tmp` is a symlink). The validator now compares the exact input string against the canonical form and rejects symlink final components via `symlink_metadata`. This was the Linux verify-app failure that blocked the v0.3.5 and first v0.3.6 release runs.

## 0.3.5 - 2026-10-19

### Features

- Add CLI-managed folder authorization: authorized roots persist in `roots.json` (atomic, 0600) and can only be changed via the local `bot-vm-ops roots add|remove|list` CLI; the HTTP API exposes read-only `GET /api/roots` and the Web file manager gains an authorized-roots tab that generates copyable request prompts instead of mutating grants.
- Reload authorized roots on SIGHUP without restarting `serve`; per-root read-only mode is enforced and Grok-discovery-only roots are never browsable through file APIs.
- Add a built-in locked read-only Grok agent discovery grant on `grok-bot-vm-*` hosts, disabled with `--no-grok-discovery`.

## 0.3.4 - 2026-10-19

### Features

- Add opt-in Grok per-agent discovery using `DISPLAY`-matched process sets, with bounded `/proc` environment collection and per-agent CPU/RSS accounting.

## 0.3.3 - 2026-10-18

### Features

- Add Bot JSON CLI queries for the registry, resource history, and bounded log reads.
- Add a Web Bot overview page showing registered Bots with bounded status and resource summaries.
- Add a Web Bot detail page with bounded resource history, log, and diagnosis evidence.
- Add a local MCP stdio entry: `bot-vm-ops mcp` speaks line-delimited JSON-RPC over stdio, reuses CLI credential resolution, and enforces bounded frames, in-flight requests, and timeouts against a running local `serve`.

### Fixes

- Fix the Web update check querying the never-published bare package name `bot-vm-ops`; it now queries the scoped `@chufa/bot-vm-ops`.
- Redact audit paths in Web views with a fixed-length summary instead of exposing full paths.
- Preserve Bot RSS accounting and source sampling time in resource history.

### Changes

- Tighten lint enforcement: frontend ESLint runs with `--max-warnings 0` aligned with Rust `-D warnings`; lint/typecheck/test failures no longer mask independent Rust check evidence in verification reports.
- Move release blockers earlier: the release workflow extends npm registry visibility polling to 6 minutes, CI adds a fast Linux musl `cargo check` job on every push, and a `make pre-release VERSION=X.Y.Z` gate verifies version/lockfile consistency, a clean tree, upstream sync, and `make verify-app` before tagging.
- Add `make clean` to remove local build outputs, caches, and verification evidence while preserving archived CI evidence.
- Record the 2026-10-18 module/security/clean-code review and queue follow-up tasks CR01-CR07.

## 0.3.2 - 2026-10-17

### Features

- Expose the Bot registry and per-Bot resource history through bounded HTTP APIs.
- Expose bounded Bot log reads and diagnosis results through the HTTP API with read auditing.
- Discover Grok boxes during `serve` startup and auto-register matching Bots in memory under authorization checks.
- Enhance Bot resource sampling and API integration.

### Fixes

- Resolve a Linux-only type mismatch in process command extraction.
- Avoid a macOS dyld hang in simulated process tests.

## 0.3.1 - 2026-10-17

### Features

- Show process executable path and working directory in the expanded process detail, and extend process search to match them.
- Extend Linux command hints beyond Node.js: per-executable extraction rules now cover Deno, Bun, Python, Java (`-jar`), Ruby, Perl, PHP, common shells, dotnet, and wrapper processes (`tini`, `busybox`), still returning only a sanitized basename without paths or arguments.
- Expose file path, destination, and actor fields in the audit query API for authorized clients.
- Show file path, destination, and actor in the Web audit table and mobile cards; long paths truncate the leading portion with a hover tooltip for the full value, and operation filter options are generated from a single source of truth.
- Add Bot runtime diagnostics for registered Bots with bounded evidence collection.
- Add Web update check endpoint and UI that queries the npm registry and returns copyable upgrade instructions.
- Load the Bot registry during `serve` startup from an optional `bots.json` config file.

### Changes

- SQLite schema version advances from v3 to v4 to add the `actor` column to `operation_audit`; existing databases are migrated transactionally.
- The audit API now returns file paths and actors; the Web UI displays them directly, so deployment should treat the audit page as operator-only surface.

### Fixes

- Fix integrated app verification formatting and imports.

## 0.3.0 - 2026-10-17

### Features

- Add validated Bot configuration registry with authorized log reads and process-tree association.
- Sample and retain Bot resource history through bounded cgroup v2 collector.
- Add bounded audit query API and CLI for persisted file-operation records.
- Persist file-operation audit in SQLite with bounded retention and transactional writes.
- Add identity-checked process signaling with pinned process handles.
- Expose bounded object and process filters for history queries.
- Enhance file preview functionality and update CSP settings.
- Add Web update check: query npm registry from the service and display copyable upgrade instructions for the Bot.

### Fixes

- Restore audit query route with process signaling.
- Fail closed without pinned process handles.
- Safely open target cgroup mounts.
- Respect Bot history retention and mount namespaces.
- Record file mutation attempts before changes.
- Audit edits before validation.

## 0.2.2 - 2026-10-16

### Fixes

- Wait for collector readiness before WebSocket stream-limit tests.

## 0.2.1 - 2026-10-16

### Features

- Combine current readings and rolling 60-second trends for CPU, memory, Swap, process count, network traffic, and disk I/O; explain when rates are waiting for samples or unsupported on the current platform.
- Add a Codex Skill for the implemented CLI and one-command installation for the CLI plus Skill.
- License the source and future npm package metadata under Apache-2.0.

## 0.2.0 - 2026-10-16

### Features

- Search Web processes by name, PID, status, or user ID, and toggle CPU and memory sorting directly from the table headers.
- Auto-refresh the Web process list on a configurable interval, preserving thread expansion and stopping after failures.
- Show the available thread count in the process thread panel header.

### Features (0.2.0 base)

- Persist CPU, memory, Swap and load history in bundled SQLite, with configurable retention, weighted aggregation, peaks and bounded authenticated API/CLI queries.
- Add history time ranges and custom dates to the Web dashboard; data survives reload and service restart.
- Add a file tree with lazy directory loading, keyboard navigation, inline editing and unsaved-change protection.
- Add `doctor --json`, configurable runtime directories with XDG defaults, and explicit worker-thread and WebSocket connection limits.

### Storage and builds

- Migrate existing history databases to schema v2 transactionally, and add regression coverage for migration recovery, retention, queue saturation and bounded shutdown.
- Linux static builds require a target musl C compiler for SQLite; native CI installs musl-tools.

### Limits

- The new behavior still requires native Linux x86_64 and ARM64 verification and long-term resource testing. Local macOS checks do not establish Linux compatibility.

## 0.1.0 - 2026-10-15

### Features

- Linux x86_64 and ARM64 system monitoring, embedded Web dashboard, authenticated JSON CLI and bounded file management.
- Public npm launcher and exact-version native platform packages with no installation scripts or Rust compiler requirement.
- `bot-vm-ops update` checks and upgrades the current global npm installation, with exact versions and JSON output.
- GitHub CI verifies both native architectures; version tags publish npm packages and a GitHub Release after installation checks.

### Limits

- Grok Bot persistence, background process management and long-term resource use require platform verification.
- SQLite history and Bot adapters are planned.
