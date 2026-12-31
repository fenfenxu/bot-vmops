---
name: review-pack
description: >-
  When a reply delivers a group of local files that are hard to inspect in chat,
  pack them as a bot-vm-ops review pack with an access token and send the HTTPS
  viewer URL in the same conversation.
---
# Review pack fixture

Pack local files into a **token-protected viewer** and return an HTTPS URL a phone can open. Do not paste raw host paths.

## When to load

Load this skill when a reply would otherwise list two or more local files, or one media file the other person needs to open.

## Delivery rules

1. The bot that packs the files sends `pack_url` in its own chat.
2. Do not ask another bot to confirm acceptance.
3. The caller still sends the link, even if another tool created the pack.

## Default path: local bot-vm-ops

Keep files on the machine that runs `bot-vm-ops serve`. Public viewer:

`https://vmops.example.com/review/packs/{pack_id}/{token}/`

### Prerequisites

- serve is running: `curl -sS -o /dev/null -w '%{http_code}' -H 'Host: vmops.example.com' http://127.0.0.1:9876/` should be `200`
- admin token: `$HOME/.config/bot-vm-ops/token` (one line; `Authorization: Bearer <token>`)
- pack directory must sit inside an authorized file root and must not be the root itself

Start or stop the local service with the project's documented serve command. If the local viewer is unavailable, use the fallback at the end of this file.

### How to pack

1. Put the files in one directory, for example `$HOME/review-packs/<short-name>/` (subdirectories allowed).
2. **Register** (the same `path` returns 409; reuse the existing `pack_id` or pick another directory):

```bash
TOKEN=$(tr -d '\n' < "$HOME/.config/bot-vm-ops/token")
curl -sS -X POST http://127.0.0.1:9876/api/admin/packs \
  -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' \
  -H 'Host: vmops.example.com' \
  -d '{"title":"标题","creator":"bot名或短标识","path":"'"$HOME"'/review-packs/短名"}'
```

Read `data.pack_id` from the JSON.

3. **Mint a preview** (omit `ttl_hours` for **168 hours / 7 days**; allowed range `1`–`2160`):

```bash
curl -sS -X POST "http://127.0.0.1:9876/api/admin/packs/<pack_id>/preview" \
  -H "Authorization: Bearer $TOKEN" -H 'Content-Type: application/json' \
  -H 'Host: vmops.example.com' \
  -d '{"ttl_hours":168}'
```

`data.pack_url` is the link to send. It must include the trailing slash.

4. To revoke: `POST /api/admin/packs/<pack_id>/revoke` with the same Bearer token and Host header.

### Local limits

- The token is in the URL; expired or revoked links cannot be read
- Do not upload to an external object store by default / `review.example.com`

## Fallback publisher

Use this only when the local serve process cannot recover quickly:

`review-pack-publish` → `https://review.example.com`

```bash
review-pack-publish --title '标题' --dir /path/to/files
```

## Reply must include

- title, viewer URL, expiry
- if this is an acceptance request, ask in the same chat

Example:

> Pack ready: [title](https://vmops.example.com/review/packs/.../) (expires in about 7 days).

## Do not

- paste a raw host path instead of a viewer URL
- send the serve token in chat
