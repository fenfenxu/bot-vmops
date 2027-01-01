#!/bin/sh
# Skill-bundled Cloudflare remote access helper.
# Starts or stops only the tunnel recorded in this state directory.
# Never prints login tokens, tunnel tokens, or credential files.
# Never invokes sudo, never binds bot-vm-ops to a public interface,
# and never kills unrelated cloudflared / cf processes.
set -eu
umask 077

origin='http://127.0.0.1:9876'
hostname=''
zone=''
tunnel_name='bot-vm-ops'
state_dir=''
timeout_sec=45
allow_install=1
command_name=''

fail() { printf 'bot-vm-ops remote-access: %s\n' "$*" >&2; exit 1; }

usage() {
    cat <<'EOF'
Usage: sh remote-access.sh <command> [options]

Commands:
  quick                 Temporary trycloudflare.com URL. No Cloudflare account.
  named                 Stable hostname on a domain already on the Cloudflare account.
  login                 Start `cf auth login --no-browser` and print the link/code.
  status                Show the tunnel this helper started, if any.
  stop                  Stop only the tunnel this helper started.
  help                  Show this help.

Options:
  --origin URL          Loopback origin of bot-vm-ops (default: http://127.0.0.1:9876)
  --hostname HOST       Public hostname for `named` (required for named)
  --zone ZONE           Cloudflare zone for `named` (default: parent of --hostname)
  --tunnel-name NAME    Named tunnel name (default: bot-vm-ops)
  --state-dir PATH      State directory (default: $XDG_STATE_HOME/bot-vm-ops/remote-access)
  --timeout SEC         Seconds to wait for a public URL (default: 45)
  --no-install          Do not install cf or cloudflared; fail if both are missing

Environment:
  BOT_VM_OPS_REMOTE_STATE   Override --state-dir
  CF_BIN                    Use this cf binary instead of searching PATH
  CLOUDFLARED_BIN           Use this cloudflared binary instead of searching PATH
  BOT_VM_OPS_SKIP_INSTALL   Same as --no-install when set to 1

quick prints a public https URL on stdout. Anyone with that URL can reach the
login page; the console token still protects the panel. The URL changes when
the tunnel process stops.

named needs a Cloudflare login (`cf auth login --no-browser`) and a zone on
that account. Cloudflare does not give a default browsable hostname for a
named tunnel: <uuid>.cfargotunnel.com is a CNAME target, and workers.dev is a
Workers hostname, not a Tunnel address.

This helper does not restart bot-vm-ops. After it prints a URL, restart only
the bot-vm-ops service with --web-origin https://<hostname>.
EOF
}

redact() {
    sed -E \
        -e 's/(--token[= ]+)[^[:space:]]+/\1<redacted>/g' \
        -e 's/(Authorization:[[:space:]]*Bearer[[:space:]]+)[^[:space:]]+/\1<redacted>/Ig' \
        -e 's/eyJ[A-Za-z0-9._-]{20,}/<redacted-jwt>/g'
}

need_abs() {
    case "$1" in
        /*) ;;
        *) fail "$2 must be an absolute path" ;;
    esac
}

default_state_dir() {
    if [ -n "${BOT_VM_OPS_REMOTE_STATE:-}" ]; then
        printf '%s\n' "$BOT_VM_OPS_REMOTE_STATE"
        return
    fi
    if [ -n "${XDG_STATE_HOME:-}" ]; then
        printf '%s\n' "$XDG_STATE_HOME/bot-vm-ops/remote-access"
        return
    fi
    [ -n "${HOME:-}" ] || fail 'HOME is unset; provide --state-dir'
    printf '%s\n' "$HOME/.local/state/bot-vm-ops/remote-access"
}

validate_origin() {
    case "$origin" in
        http://127.0.0.1:[0-9]*|http://localhost:[0-9]*|http://\[::1\]:[0-9]*) ;;
        *) fail '--origin must be a loopback http URL with a port, e.g. http://127.0.0.1:9876' ;;
    esac
    printf '%s\n' "$origin" | grep -Eq '^http://(127\.0\.0\.1|localhost|\[::1\]):[0-9]{1,5}$' \
        || fail '--origin must be a loopback http URL with a port'
}

validate_hostname() {
    printf '%s\n' "$hostname" | grep -Eq '^[A-Za-z0-9]([A-Za-z0-9-]{0,61}[A-Za-z0-9])?(\.[A-Za-z0-9]([A-Za-z0-9-]{0,61}[A-Za-z0-9])?)+$' \
        || fail '--hostname must be a DNS name such as ops.example.com'
    case "$hostname" in
        *.trycloudflare.com) fail 'use the quick command for trycloudflare.com hostnames' ;;
        *.cfargotunnel.com) fail 'cfargotunnel.com is a CNAME target, not a browser hostname' ;;
        *.workers.dev) fail 'workers.dev is a Workers hostname, not a Tunnel default; add a domain or use quick' ;;
    esac
}

derive_zone() {
    if [ -n "$zone" ]; then
        printf '%s\n' "$zone" | grep -Eq '^[A-Za-z0-9]([A-Za-z0-9-]{0,61}[A-Za-z0-9])?(\.[A-Za-z0-9]([A-Za-z0-9-]{0,61}[A-Za-z0-9])?)+$' \
            || fail '--zone must be a DNS name such as example.com'
        return
    fi
    labels=$(printf '%s\n' "$hostname" | awk -F. '{ print NF }')
    [ "$labels" -ge 2 ] || fail 'cannot derive --zone from --hostname'
    if [ "$labels" -eq 2 ]; then
        zone=$hostname
    else
        zone=${hostname#*.}
    fi
}

record_name() {
    if [ "$hostname" = "$zone" ]; then
        printf '@\n'
    else
        suffix=.$zone
        case "$hostname" in
            *"$suffix") printf '%s\n' "${hostname%"$suffix"}" ;;
            *) fail "--hostname $hostname is not under zone $zone" ;;
        esac
    fi
}

ensure_state_dir() {
    mkdir -p "$state_dir"
    chmod 700 "$state_dir"
}

pid_file() { printf '%s\n' "$state_dir/pid"; }
log_file() { printf '%s\n' "$state_dir/tunnel.log"; }

read_trimmed() {
    if [ -f "$1" ]; then
        tr -d '\n' < "$1"
    fi
}

process_cmdline() {
    pid=$1
    if [ -r "/proc/$pid/cmdline" ]; then
        tr '\0' ' ' < "/proc/$pid/cmdline"
    else
        printf ''
    fi
}

our_tunnel_pid() {
    pid=$(read_trimmed "$(pid_file)")
    [ -n "$pid" ] || return 1
    case "$pid" in
        *[!0-9]*) return 1 ;;
    esac
    kill -0 "$pid" 2>/dev/null || return 1
    cmd=$(process_cmdline "$pid")
    case "$cmd" in
        *'tunnels quick-start'*|*'tunnels run'*|*'cloudflared tunnel'*|*'cloudflared '*'--url'*|*'cloudflared '*'--protocol http2'*)
            printf '%s\n' "$pid"
            return 0
            ;;
    esac
    return 1
}

stop_our_tunnel() {
    pid=''
    if pid=$(our_tunnel_pid); then
        kill -TERM "$pid" 2>/dev/null || true
        i=0
        while [ "$i" -lt 20 ]; do
            kill -0 "$pid" 2>/dev/null || break
            i=$((i + 1))
            sleep 0.1
        done
        if kill -0 "$pid" 2>/dev/null; then
            kill -KILL "$pid" 2>/dev/null || true
        fi
    fi
    rm -f "$(pid_file)"
}

find_cf() {
    if [ -n "${CF_BIN:-}" ]; then
        [ -x "$CF_BIN" ] || fail "CF_BIN is not executable: $CF_BIN"
        printf '%s\n' "$CF_BIN"
        return
    fi
    if command -v cf >/dev/null 2>&1; then
        command -v cf
        return
    fi
    if command -v cloudflare >/dev/null 2>&1; then
        command -v cloudflare
        return
    fi
    if [ -x "${HOME:-}/.local/bin/cf" ]; then
        printf '%s\n' "$HOME/.local/bin/cf"
        return
    fi
    if [ -x "${HOME:-}/.local/bin/cloudflare" ]; then
        printf '%s\n' "$HOME/.local/bin/cloudflare"
        return
    fi
    return 1
}

find_cloudflared() {
    if [ -n "${CLOUDFLARED_BIN:-}" ]; then
        [ -x "$CLOUDFLARED_BIN" ] || fail "CLOUDFLARED_BIN is not executable: $CLOUDFLARED_BIN"
        printf '%s\n' "$CLOUDFLARED_BIN"
        return
    fi
    if command -v cloudflared >/dev/null 2>&1; then
        command -v cloudflared
        return
    fi
    if [ -x "${HOME:-}/.local/bin/cloudflared" ]; then
        printf '%s\n' "$HOME/.local/bin/cloudflared"
        return
    fi
    return 1
}

install_cf() {
    [ "$allow_install" = 1 ] || return 1
    command -v npm >/dev/null 2>&1 || return 1
    [ -n "${HOME:-}" ] || return 1
    mkdir -p "$HOME/.local"
    npm install -g --prefix "$HOME/.local" cf >/dev/null
    PATH="$HOME/.local/bin:$PATH"
    export PATH
    find_cf
}

install_cloudflared() {
    [ "$allow_install" = 1 ] || return 1
    command -v curl >/dev/null 2>&1 || return 1
    [ -n "${HOME:-}" ] || return 1
    [ "$(uname -s)" = Linux ] || fail 'cloudflared download fallback supports Linux only'
    case "$(uname -m)" in
        x86_64|amd64) asset=cloudflared-linux-amd64 ;;
        aarch64|arm64) asset=cloudflared-linux-arm64 ;;
        *) fail 'cloudflared download fallback supports Linux x86_64 and aarch64 only' ;;
    esac
    mkdir -p "$HOME/.local/bin"
    tmp=$(mktemp "$HOME/.local/bin/.cloudflared.XXXXXX")
    curl --fail --silent --show-error --location --proto '=https' --proto-redir '=https' \
        --connect-timeout 15 --max-time 180 --retry 2 \
        "https://github.com/cloudflare/cloudflared/releases/latest/download/$asset" \
        -o "$tmp"
    chmod 755 "$tmp"
    mv -f "$tmp" "$HOME/.local/bin/cloudflared"
    printf '%s\n' "$HOME/.local/bin/cloudflared"
}

ensure_quick_runner() {
    if cf_bin=$(find_cf); then
        runner=cf
        runner_bin=$cf_bin
        return
    fi
    if cloudflared_bin=$(find_cloudflared); then
        runner=cloudflared
        runner_bin=$cloudflared_bin
        return
    fi
    if cf_bin=$(install_cf); then
        runner=cf
        runner_bin=$cf_bin
        return
    fi
    if cloudflared_bin=$(install_cloudflared); then
        runner=cloudflared
        runner_bin=$cloudflared_bin
        return
    fi
    fail 'need cf or cloudflared; install with: npm install -g --prefix "$HOME/.local" cf'
}

ensure_cf() {
    if cf_bin=$(find_cf); then
        return
    fi
    if cf_bin=$(install_cf); then
        return
    fi
    fail 'named tunnels need the Cloudflare CLI (cf). Install with: npm install -g --prefix "$HOME/.local" cf'
}

cf_authenticated() {
    whoami=$("$cf_bin" auth whoami --json 2>/dev/null || true)
    printf '%s\n' "$whoami" | grep -Eq '"authenticated"[[:space:]]*:[[:space:]]*true'
}

extract_trycloudflare_url() {
    redact < "$(log_file)" | grep -Eo 'https://[A-Za-z0-9.-]+\.trycloudflare\.com' | tail -n 1
}

tunnel_registered() {
    grep -q 'Registered tunnel connection' "$(log_file)"
}

wait_for_quick_url() {
    i=0
    while [ "$i" -lt "$timeout_sec" ]; do
        if ! our_tunnel_pid >/dev/null; then
            printf 'tunnel process exited before publishing a URL. Last log lines:\n' >&2
            redact < "$(log_file)" | tail -n 20 >&2
            fail 'quick tunnel failed'
        fi
        url=$(extract_trycloudflare_url || true)
        if [ -n "$url" ] && tunnel_registered; then
            printf '%s\n' "$url"
            return
        fi
        i=$((i + 1))
        sleep 1
    done
    printf 'timed out waiting for a trycloudflare.com URL. Last log lines:\n' >&2
    redact < "$(log_file)" | tail -n 20 >&2
    fail 'quick tunnel timed out'
}

start_logged() {
    ensure_state_dir
    : > "$(log_file)"
    # Keep the tunnel alive after this helper exits. stdin is closed so cf
    # cannot prompt. Logs stay in the state dir and are redacted on read.
    nohup "$@" >> "$(log_file)" 2>&1 < /dev/null &
    printf '%s\n' "$!" > "$(pid_file)"
}

write_meta() {
    printf '%s\n' "$1" > "$state_dir/mode"
    printf '%s\n' "$origin" > "$state_dir/origin"
    printf '%s\n' "$2" > "$state_dir/url"
    printf '%s\n' "$hostname" > "$state_dir/hostname"
    printf '%s\n' "$tunnel_name" > "$state_dir/tunnel-name"
}

reuse_if_running() {
    want_mode=$1
    want_url_prefix=$2
    if pid=$(our_tunnel_pid); then
        current_mode=$(read_trimmed "$state_dir/mode")
        current_origin=$(read_trimmed "$state_dir/origin")
        current_url=$(read_trimmed "$state_dir/url")
        current_host=$(read_trimmed "$state_dir/hostname")
        if [ "$current_mode" = "$want_mode" ] && [ "$current_origin" = "$origin" ]; then
            if [ "$want_mode" = named ] && [ "$current_host" != "$hostname" ]; then
                return 1
            fi
            case "$current_url" in
                "$want_url_prefix"*)
                    printf '%s\n' "$current_url"
                    return 0
                    ;;
            esac
        fi
        stop_our_tunnel
    fi
    return 1
}

json_tunnel_id() {
    command -v python3 >/dev/null 2>&1 || fail 'python3 is required to read cf JSON output for named tunnels'
    python3 -c '
import json, sys
raw = sys.stdin.read()
start_obj = raw.find("{")
start_arr = raw.find("[")
starts = [n for n in (start_obj, start_arr) if n >= 0]
if not starts:
    raise SystemExit(0)
data = json.loads(raw[min(starts):])
if isinstance(data, dict):
    if data.get("id"):
        print(data["id"])
        raise SystemExit(0)
    data = data.get("result", data.get("tunnels", []))
if isinstance(data, list):
    name = sys.argv[1]
    for item in data:
        if isinstance(item, dict) and item.get("name") == name and item.get("id"):
            print(item["id"])
            raise SystemExit(0)
' "$tunnel_name"
}

cmd_quick() {
    validate_origin
    ensure_state_dir
    if url=$(reuse_if_running quick 'https://'); then
        printf '%s\n' "$url"
        return
    fi
    ensure_quick_runner
    # HTTP/2 works when outbound QUIC/UDP is blocked. cloudflared reads this
    # environment variable; the cloudflared fallback also gets --protocol http2.
    TUNNEL_TRANSPORT_PROTOCOL=http2
    export TUNNEL_TRANSPORT_PROTOCOL
    if [ "$runner" = cf ]; then
        start_logged "$runner_bin" tunnels quick-start "$origin"
    else
        start_logged "$runner_bin" tunnel --url "$origin" --protocol http2
    fi
    url=$(wait_for_quick_url)
    hostname=${url#https://}
    write_meta quick "$url"
    printf '%s\n' "$url"
}

cmd_login() {
    ensure_cf
    printf 'Open the link below in your own browser and approve access. This helper never asks for a Cloudflare password.\n' >&2
    "$cf_bin" auth login --no-browser
}

require_login() {
    if cf_authenticated; then
        return
    fi
    fail 'not signed in to Cloudflare. Run: sh remote-access.sh login
Then open the printed link in your own browser. After whoami succeeds, rerun named.'
}

ensure_named_tunnel() {
    list_json=$("$cf_bin" tunnels list --name "$tunnel_name" --is-deleted false)
    tunnel_id=$(printf '%s\n' "$list_json" | json_tunnel_id)
    if [ -z "$tunnel_id" ]; then
        create_json=$("$cf_bin" tunnels create --name "$tunnel_name" --config-source cloudflare)
        tunnel_id=$(printf '%s\n' "$create_json" | json_tunnel_id)
    fi
    [ -n "$tunnel_id" ] || fail 'could not create or find the named tunnel'
    ingress=$(printf '[{"hostname":"%s","service":"%s"},{"service":"http_status:404"}]' "$hostname" "$origin")
    "$cf_bin" tunnels config update "$tunnel_id" --tunnel-config-ingress "$ingress" >/dev/null
    printf '%s\n' "$tunnel_id"
}

ensure_dns() {
    tunnel_id=$1
    name=$(record_name)
    body=$(printf '{"type":"CNAME","name":"%s","content":"%s.cfargotunnel.com","proxied":true}' "$name" "$tunnel_id")
    if "$cf_bin" dns records create --zone "$zone" --body "$body" >/dev/null 2>"$state_dir/dns.err"; then
        rm -f "$state_dir/dns.err"
        return
    fi
    # A matching record may already exist. Do not print API bodies that could
    # include tokens; keep only a short error class.
    if grep -qiE 'already exists|record.*exist' "$state_dir/dns.err"; then
        rm -f "$state_dir/dns.err"
        return
    fi
    redact < "$state_dir/dns.err" >&2
    rm -f "$state_dir/dns.err"
    fail "could not create DNS for $hostname on zone $zone. Add the domain to this Cloudflare account, or use quick."
}

cmd_named() {
    validate_origin
    [ -n "$hostname" ] || fail 'named requires --hostname. Without a domain on Cloudflare, use quick or add a domain first.
Cloudflare does not provide a default browsable hostname for a named tunnel.'
    validate_hostname
    derive_zone
    ensure_state_dir
    public_url=https://$hostname
    if url=$(reuse_if_running named "$public_url"); then
        printf '%s\n' "$url"
        return
    fi
    ensure_cf
    require_login
    tunnel_id=$(ensure_named_tunnel)
    ensure_dns "$tunnel_id"
    TUNNEL_TRANSPORT_PROTOCOL=http2
    export TUNNEL_TRANSPORT_PROTOCOL
    start_logged "$cf_bin" tunnels run "$tunnel_name"
    i=0
    while [ "$i" -lt 10 ]; do
        if ! our_tunnel_pid >/dev/null; then
            printf 'named tunnel process exited. Last log lines:\n' >&2
            redact < "$(log_file)" | tail -n 20 >&2
            fail 'named tunnel failed'
        fi
        i=$((i + 1))
        sleep 0.2
    done
    write_meta named "$public_url"
    printf '%s\n' "$public_url"
}

cmd_status() {
    ensure_state_dir
    mode=$(read_trimmed "$state_dir/mode")
    url=$(read_trimmed "$state_dir/url")
    origin_saved=$(read_trimmed "$state_dir/origin")
    if pid=$(our_tunnel_pid); then
        printf 'status=running\nmode=%s\npid=%s\norigin=%s\nurl=%s\n' \
            "${mode:-unknown}" "$pid" "${origin_saved:-}" "${url:-}"
        return
    fi
    printf 'status=stopped\nmode=%s\norigin=%s\nurl=%s\n' \
        "${mode:-}" "${origin_saved:-}" "${url:-}"
}

cmd_stop() {
    ensure_state_dir
    stop_our_tunnel
    printf 'status=stopped\n'
}

if [ "${BOT_VM_OPS_SKIP_INSTALL:-}" = 1 ]; then
    allow_install=0
fi

[ "$#" -ge 1 ] || { usage >&2; exit 1; }
case "$1" in
    help|--help|-h) usage; exit 0 ;;
    quick|named|login|status|stop) command_name=$1; shift ;;
    *) fail "unknown command: $1" ;;
esac

while [ "$#" -gt 0 ]; do
    case "$1" in
        --help) usage; exit 0 ;;
        --origin|--hostname|--zone|--tunnel-name|--state-dir|--timeout)
            [ "$#" -ge 2 ] && [ -n "$2" ] || fail "missing value for $1"
            case "$1" in
                --origin) origin=$2 ;;
                --hostname) hostname=$2 ;;
                --zone) zone=$2 ;;
                --tunnel-name) tunnel_name=$2 ;;
                --state-dir) state_dir=$2 ;;
                --timeout) timeout_sec=$2 ;;
            esac
            shift 2 ;;
        --no-install) allow_install=0; shift ;;
        *) fail "unknown option: $1" ;;
    esac
done

if [ -z "$state_dir" ]; then
    state_dir=$(default_state_dir)
fi
need_abs "$state_dir" '--state-dir'
printf '%s\n' "$timeout_sec" | grep -Eq '^[0-9]+$' || fail '--timeout must be an integer'
[ "$timeout_sec" -ge 1 ] && [ "$timeout_sec" -le 180 ] || fail '--timeout must be between 1 and 180'

case "$command_name" in
    quick) cmd_quick ;;
    named) cmd_named ;;
    login) cmd_login ;;
    status) cmd_status ;;
    stop) cmd_stop ;;
esac
