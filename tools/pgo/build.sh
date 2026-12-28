#!/usr/bin/env bash
# Profile-guided optimisation (PGO) build of RustProxy.
#
#   tools/pgo/build.sh [--duration SECONDS] [--features LIST] [--out FILE] [--low-disk]
#
# 1. builds an instrumented binary,
# 2. trains it with a realistic request mix on 127.0.0.1 (static files and reverse proxying,
#    HTTP and HTTPS, uploads, browser headers, virtual hosts with a rate limit and with cache
#    rules, the general request path, cache off
#    and on, and HTTP/2 when `h2load` is installed),
# 3. merges the profile and builds the final optimised binary.
#
# Result: target/pgo/use/release/rust-proxy (same features and configuration as a normal
# release build; the profile only changes how the compiler lays out and inlines code).
# --features LIST (or CARGO_FEATURES) builds both binaries with those Cargo features, for
# example `--features mimalloc`; train and final build must use the same list, so one profile
# is never shared between variants. --out FILE also copies the final binary to FILE.
# --low-disk deletes the instrumented build before the final one starts (about 2.7 GB less).
# Measured gain on one core: roughly +60..80% requests per second, see docs/PERFORMANCE.md.
#
# Needs: cargo with the `llvm-tools-preview` component (rustup component add
# llvm-tools-preview), wrk, openssl, curl; h2load (nghttp2-client) is optional.
# A full run takes about 20 minutes on 6 cores, mostly the two release builds.
# Environment: PGO_DIR (default target/pgo), RUSTFLAGS (extra flags, kept), TRAIN_CONNS,
# CARGO_FEATURES. A toolchain other than the default is selected with RUSTUP_TOOLCHAIN.
set -euo pipefail

ROOT=$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")/../.." && pwd)
cd "$ROOT"
DURATION=10
FEATURES=${CARGO_FEATURES:-}
OUT=
LOW_DISK=0
while [ $# -gt 0 ]; do
    case "$1" in
        --duration) DURATION=$2; shift 2 ;;
        --features) FEATURES=$2; shift 2 ;;
        --out) OUT=$2; shift 2 ;;
        --low-disk) LOW_DISK=1; shift ;;
        -h|--help) sed -n 2,26p "$0"; exit 0 ;;
        *) echo "unknown option: $1" >&2; exit 2 ;;
    esac
done
if ! command -v cargo >/dev/null 2>&1 && [ -x "$HOME/.cargo/bin/cargo" ]; then
    export PATH="$HOME/.cargo/bin:$PATH"
fi
PGO_DIR=${PGO_DIR:-$ROOT/target/pgo}
CONNS=${TRAIN_CONNS:-64}
EXTRA_FLAGS=${RUSTFLAGS:-}
FEAT=()
if [ -n "$FEATURES" ]; then FEAT=(--features "$FEATURES"); fi

for tool in cargo wrk openssl curl; do
    command -v "$tool" >/dev/null 2>&1 || { echo "missing tool: $tool" >&2; exit 1; }
done
SYSROOT=$(rustc --print sysroot)
HOST=$(rustc -vV | sed -n 's/^host: //p')
PROFDATA=$SYSROOT/lib/rustlib/$HOST/bin/llvm-profdata
if [ ! -x "$PROFDATA" ]; then
    PROFDATA=$(command -v llvm-profdata || true)
fi
[ -n "$PROFDATA" ] && [ -x "$PROFDATA" ] || {
    echo "llvm-profdata not found: run 'rustup component add llvm-tools-preview'" >&2; exit 1; }

RAW=$PGO_DIR/raw
rm -rf "$RAW" "$PGO_DIR/merged.profdata"
mkdir -p "$RAW"

echo "== 1/3 instrumented build" >&2
RUSTFLAGS="$EXTRA_FLAGS -Cprofile-generate=$RAW" \
    cargo build --release --locked ${FEAT[@]+"${FEAT[@]}"} --target-dir "$PGO_DIR/gen" >&2
GEN=$PGO_DIR/gen/release/rust-proxy

echo "== 2/3 training run (${DURATION}s per phase)" >&2
W=$(mktemp -d); chmod 755 "$W"
PIDS=()
stop_all() {
    for pid in "${PIDS[@]:-}"; do [ -n "$pid" ] && kill "$pid" 2>/dev/null || true; done
    # SIGTERM lets the instrumented binary flush its profile before exiting.
    for pid in "${PIDS[@]:-}"; do [ -n "$pid" ] && while kill -0 "$pid" 2>/dev/null; do sleep 0.2; done; done
    PIDS=()
}
trap 'stop_all; rm -rf "$W"' EXIT
mkdir -p "$W/www" "$W/gw/certs" "$W/origin"
chmod 700 "$W/gw" "$W/gw/certs" "$W/origin"
# 768 and 49152 random bytes give exactly 1024 and 65536 base64 characters (portable: no `base64 -w0`).
head -c 768 /dev/urandom | base64 | tr -d '\n' > "$W/www/small.txt"
head -c 49152 /dev/urandom | base64 | tr -d '\n' > "$W/www/medium.txt"
printf '<!doctype html><title>t</title><p>PGO training page</p>\n' > "$W/www/index.html"
openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes -days 2 \
    -subj "/CN=static.test" -addext "subjectAltName=DNS:static.test,DNS:proxy.test,DNS:general.test,DNS:rules.test" \
    -keyout "$W/gw/certs/train.key" -out "$W/gw/certs/train.crt" >/dev/null 2>&1
chmod 600 "$W/gw/certs/train.key" "$W/gw/certs/train.crt"

O_HTTP=${PGO_ORIGIN_PORT:-19101}; O_TLS=${PGO_ORIGIN_TLS_PORT:-19444}
G_HTTP=${PGO_HTTP_PORT:-18081};   G_TLS=${PGO_TLS_PORT:-18444}
cat > "$W/origin.json" <<EOF
{
  "web_services": [ { "id": "st", "name": "st", "document_root": "$W/www" } ],
  "vhosts": [ { "id": "origin", "frontend": { "hosts": ["127.0.0.1", "proxy.test", "general.test", "rules.test"] },
                "source": { "type": "web_server", "web_service_id": "st" },
                "routes": [ { "id": "post", "path_prefix": "/post",
                              "response": { "status": 200, "body": "ok" } } ] } ],
  "cache": { "enabled": false }
}
EOF
gateway_config() { # cache_enabled(true|false)
    cat > "$W/gw.json" <<EOF
{
  "web_services": [ { "id": "st", "name": "st", "document_root": "$W/www" } ],
  "vhosts": [
    { "id": "static", "frontend": { "hosts": ["static.test"] },
      "source": { "type": "web_server", "web_service_id": "st" } },
    { "id": "proxy", "frontend": { "hosts": ["proxy.test"] },
      "backends": [ { "id": "o1", "url": "http://127.0.0.1:$O_HTTP", "allow_private": true } ],
      "cache": { "enabled": $1 } },
    { "id": "general", "frontend": { "hosts": ["general.test"] },
      "backends": [ { "id": "o1", "url": "http://127.0.0.1:$O_HTTP", "allow_private": true } ],
      "rate_limit": { "enabled": true, "requests": 1000000, "window_seconds": 1, "burst": 1000000 },
      "cache": { "enabled": $1 } },
    { "id": "rules", "frontend": { "hosts": ["rules.test"] },
      "backends": [ { "id": "o1", "url": "http://127.0.0.1:$O_HTTP", "allow_private": true } ],
      "cache": { "enabled": $1, "rules": [
        { "id": "admin", "conditions": [ { "field": "path", "operator": "prefix", "values": ["/admin"] } ],
          "actions": [ { "type": "pass" } ], "stop": true },
        { "id": "session", "conditions": [ { "field": "cookie", "name": "session", "operator": "exists" } ],
          "actions": [ { "type": "pass" } ], "stop": true },
        { "id": "clean", "actions": [ { "type": "strip_query", "params": ["utm_*"] },
          { "type": "remove_named_cookies", "names": ["_ga*"] } ] },
        { "id": "ttl", "stage": "response", "actions": [ { "type": "ttl", "seconds": 3600 } ] },
        { "id": "site", "stage": "deliver", "actions": [
          { "type": "set_header", "name": "X-Site", "value": "app" } ] } ] } }
  ],
  "tls": { "certificates": [ { "id": "train", "cert_file": "train.crt", "key_file": "train.key",
                               "hosts": ["static.test", "proxy.test", "general.test", "rules.test"] } ] },
  "cache": { "enabled": $1 }
}
EOF
}
cat > "$W/post.lua" <<'EOF'
wrk.method = "POST"
wrk.body = string.rep("x", 512)
wrk.headers["Content-Type"] = "application/x-www-form-urlencoded"
EOF
ready() { # url host
    for _ in $(seq 80); do
        [ "$(curl -sk -o /dev/null -w '%{http_code}' -H "Host: $2" "$1")" = 200 ] && return 0
        sleep 0.5
    done
    return 1
}
wrk_phase() { # url host [wrk options]
    local url=$1 host=$2; shift 2
    wrk -t1 -c"$CONNS" -d"${DURATION}s" -H "Host: $host" "$@" "$url" >/dev/null 2>&1 || true
}

"$GEN" --data-dir "$W/origin" --config "$W/origin.json" --headless serve \
    --proxy-listen "127.0.0.1:$O_HTTP" --tls-listen "127.0.0.1:$O_TLS" >"$W/origin.log" 2>&1 &
PIDS+=($!)
ready "http://127.0.0.1:$O_HTTP/small.txt" 127.0.0.1 || { echo "origin did not start" >&2; tail "$W/origin.log" >&2; exit 1; }

for cache in false true; do
    gateway_config "$cache"
    echo "  phase: cache=$cache" >&2
    "$GEN" --data-dir "$W/gw" --config "$W/gw.json" --headless serve \
        --proxy-listen "127.0.0.1:$G_HTTP" --tls-listen "127.0.0.1:$G_TLS" >"$W/gw.log" 2>&1 &
    GW=$!
    PIDS+=("$GW")
    ready "http://127.0.0.1:$G_HTTP/small.txt" static.test && ready "http://127.0.0.1:$G_HTTP/small.txt" proxy.test \
        && ready "http://127.0.0.1:$G_HTTP/small.txt" general.test \
        && ready "http://127.0.0.1:$G_HTTP/small.txt" rules.test \
        || { echo "gateway did not start" >&2; curl -si -H "Host: proxy.test" "http://127.0.0.1:$G_HTTP/small.txt" | head -5 >&2; tail "$W/gw.log" >&2; exit 1; }
    for _ in 1 2; do curl -s -o /dev/null "http://127.0.0.1:$G_HTTP/nope" -H "Host: static.test" || true; done
    wrk_phase "http://127.0.0.1:$G_HTTP/small.txt"   static.test
    wrk_phase "https://127.0.0.1:$G_TLS/small.txt"   static.test
    wrk_phase "http://127.0.0.1:$G_HTTP/medium.txt"  static.test
    wrk_phase "http://127.0.0.1:$G_HTTP/small.txt"   proxy.test
    wrk_phase "https://127.0.0.1:$G_TLS/small.txt"   proxy.test
    wrk_phase "http://127.0.0.1:$G_HTTP/medium.txt"  proxy.test
    # Simple GET requests use the short path of `src/proxy/lean.rs`. Without the phases below
    # the general path would be treated as cold code and get slower.
    wrk_phase "http://127.0.0.1:$G_HTTP/small.txt"   general.test
    wrk_phase "https://127.0.0.1:$G_TLS/small.txt"   general.test
    wrk_phase "http://127.0.0.1:$G_HTTP/small.txt"   general.test -H "TE: trailers"
    # Cache rules (VCL): hits after the edits, and requests that pass.
    wrk_phase "http://127.0.0.1:$G_HTTP/small.txt?utm_source=a" rules.test -H "Cookie: _ga=1; _gid=2"
    wrk_phase "http://127.0.0.1:$G_HTTP/small.txt"   rules.test -H "Cookie: lang=en; session=1"
    wrk_phase "http://127.0.0.1:$G_HTTP/post"        proxy.test -s "$W/post.lua"
    wrk_phase "http://127.0.0.1:$G_HTTP/small.txt"   proxy.test -H "Accept-Encoding: gzip, deflate, br, zstd" \
        -H "User-Agent: Mozilla/5.0 (X11; Linux x86_64) AppleWebKit/537.36" -H "Accept-Language: en"
    if command -v h2load >/dev/null 2>&1; then
        h2load -n 60000 -c 16 -m 8 -t1 --sni=static.test -H "host: static.test" \
            "https://127.0.0.1:$G_TLS/small.txt" >/dev/null 2>&1 || true
        h2load -n 60000 -c 16 -m 8 -t1 --sni=proxy.test -H ":authority: proxy.test" \
            "https://127.0.0.1:$G_TLS/small.txt" >/dev/null 2>&1 || true
    fi
    kill "$GW" 2>/dev/null || true
    while kill -0 "$GW" 2>/dev/null; do sleep 0.2; done
done
stop_all

COUNT=$(find "$RAW" -name '*.profraw' | wc -l)
[ "$COUNT" -gt 0 ] || { echo "no profile data was written" >&2; exit 1; }
"$PROFDATA" merge -o "$PGO_DIR/merged.profdata" "$RAW"
if [ "$LOW_DISK" = 1 ]; then rm -rf "$PGO_DIR/gen" "$RAW"; fi

echo "== 3/3 optimised build" >&2
RUSTFLAGS="$EXTRA_FLAGS -Cprofile-use=$PGO_DIR/merged.profdata" \
    cargo build --release --locked ${FEAT[@]+"${FEAT[@]}"} --target-dir "$PGO_DIR/use" >&2
echo "PGO binary: $PGO_DIR/use/release/rust-proxy" >&2
if [ -n "$OUT" ]; then
    mkdir -p "$(dirname -- "$OUT")"
    install -m 0755 "$PGO_DIR/use/release/rust-proxy" "$OUT"
    echo "copied to: $OUT" >&2
fi
