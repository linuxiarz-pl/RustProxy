#!/usr/bin/env bash
# Request types next to the main scenarios of bench.sh, for comparing two RustProxy builds:
# uploads, large files, cache hits, browser headers, many or new connections, HTTP/2 and
# virtual hosts with a rate limit and with cache rules (VCL).
#
#   tools/bench/paths.sh [--rounds N] [--duration SECONDS] LABEL=PATH_TO_RUST_PROXY ...
#
# Needs 6 or more CPUs, wrk, nginx (origin), openssl, curl; h2load is optional. The server runs
# alone on CPU 1, the origin on CPUs 2-3, the load generator on CPUs 4-5. Everything uses
# 127.0.0.1 and a temporary directory.
set -u
ROUNDS=3; DURATION=3; BINS=()
while [ $# -gt 0 ]; do
  case "$1" in
    --rounds) ROUNDS=$2; shift 2 ;;
    --duration) DURATION=$2; shift 2 ;;
    *=*) BINS+=("$1"); shift ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
done
[ ${#BINS[@]} -gt 0 ] || { sed -n 2,11p "$0" >&2; exit 2; }
[ "$(nproc)" -ge 6 ] || { echo "6 CPUs are needed" >&2; exit 1; }
O=${ORIGIN_PORT:-19300}; P=${PORT:-18181}; S=$((P + 1)); H=127.0.0.1
W=$(mktemp -d); chmod 755 "$W"; mkdir -p "$W"/{www,logs}
PIDS=()
trap 'for p in "${PIDS[@]:-}"; do [ -n "$p" ] && kill "$p" 2>/dev/null; done; wait 2>/dev/null; rm -rf "$W"' EXIT
head -c 768 /dev/urandom | base64 | tr -d '\n' > "$W/www/small.txt"
head -c 204800 /dev/urandom > "$W/www/large.bin"
cp "$W/www/small.txt" "$W/www/page"
openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes -days 7 -subj "/CN=proxy.test" \
  -addext "subjectAltName=DNS:proxy.test" -keyout "$W/key.pem" -out "$W/cert.pem" 2>/dev/null
cat > "$W/origin.conf" <<EOF
worker_processes 2; daemon off; pid $W/logs/pid; error_log $W/logs/err;
events { worker_connections 4096; }
http {
  access_log off; keepalive_requests 1000000;
  client_body_temp_path $W/logs/a; proxy_temp_path $W/logs/b; fastcgi_temp_path $W/logs/c;
  uwsgi_temp_path $W/logs/d; scgi_temp_path $W/logs/e;
  server { listen $H:$O; root $W/www; add_header Cache-Control "public, max-age=600"; location /post { return 200 ok; } }
}
EOF
vhost() { # id cache extra cache_rules
  echo "{ \"id\": \"$1\", \"frontend\": { \"hosts\": [\"$1.test\"] }, $3
    \"backends\": [ { \"id\": \"o\", \"url\": \"http://$H:$O\", \"allow_private\": true } ],
    \"cache\": { \"enabled\": $2, \"rules\": [${4:-}] } }"
}
RULES='{ "id": "session", "conditions": [ { "field": "cookie", "name": "session", "operator": "exists" } ],
    "actions": [ { "type": "pass" } ], "stop": true },
  { "id": "clean", "actions": [ { "type": "strip_query", "params": ["utm_*"] }, { "type": "strip_cookies" } ] },
  { "id": "site", "stage": "deliver", "actions": [ { "type": "set_header", "name": "X-Site", "value": "app" } ] }'
cat > "$W/config.json" <<EOF
{ "tls": { "certificates": [ { "id": "b", "cert_file": "b.crt", "key_file": "b.key", "hosts": ["proxy.test"] } ] },
  "cache": { "enabled": true },
  "vhosts": [ $(vhost proxy false ""), $(vhost cache true ""), $(vhost rules true "" "$RULES"),
    $(vhost limited false '"rate_limit": { "enabled": true, "requests": 1000000, "window_seconds": 1, "burst": 1000000 },') ] }
EOF
printf 'wrk.method = "POST"\nwrk.body = string.rep("x", 512)\n' > "$W/post.lua"
taskset -c 2,3 "$(command -v nginx)" -c "$W/origin.conf" -p "$W/" 2>/dev/null & PIDS+=($!)

run() { # name host path [wrk options]
  local name=$1 host=$2 path=$3 out rate; shift 3
  out=$(taskset -c 4,5 wrk -t2 -d"${DURATION}s" -H "Host: $host" "$@" "http://$H:$P$path" 2>&1)
  rate=$(awk '/^Requests.sec/ { printf "%d", $2 }' <<<"$out")
  if grep -q "Non-2xx" <<<"$out"; then rate=0; echo "  $LABEL $name: non-2xx answers" >&2; fi
  echo "$name|$LABEL|${rate:-0}" >> "$W/results"
}
for round in $(seq "$ROUNDS"); do
  for bin in "${BINS[@]}"; do
    LABEL=${bin%%=*}; D=$W/data-$LABEL
    mkdir -p "$D/certs"; chmod 700 "$D" "$D/certs"
    cp "$W/cert.pem" "$D/certs/b.crt"; cp "$W/key.pem" "$D/certs/b.key"; chmod 600 "$D"/certs/*
    taskset -c 1 "${bin#*=}" --data-dir "$D" --config "$W/config.json" --headless serve \
      --proxy-listen $H:$P --tls-listen $H:$S > "$W/server.log" 2>&1 & A=$!; PIDS+=("$A")
    for _ in $(seq 60); do
      [ "$(curl -s -o /dev/null -w '%{http_code}' -H 'Host: proxy.test' "http://$H:$P/small.txt")" = 200 ] && break
      kill -0 "$A" 2>/dev/null || { echo "$LABEL did not start:" >&2; tail -5 "$W/server.log" >&2; exit 1; }
      sleep 0.3
    done
    taskset -c 4,5 wrk -t2 -c64 -d2s -H "Host: proxy.test" "http://$H:$P/small.txt" >/dev/null 2>&1
    run "POST, 512-byte body" proxy.test /post -c64 -s "$W/post.lua"
    run "GET, Vhost with a rate limit" limited.test /small.txt -c64
    run "GET, 200 KB response" proxy.test /large.bin -c64
    run "GET, browser Accept-Encoding (compressed)" proxy.test /small.txt -c64 -H "Accept-Encoding: gzip, deflate, br"
    run "GET, cache hit" cache.test /small.txt -c64
    run "GET, cached Vhost, login cookie" cache.test /page -c64 -H "Cookie: session=1"
    run "GET, cache rules, hit with cookie and utm_source" rules.test "/small.txt?utm_source=a" -c64 -H "Cookie: _ga=1"
    run "GET, cache rules, pass" rules.test /page -c64 -H "Cookie: session=1"
    run "GET, 256 connections" proxy.test /small.txt -c256
    run "GET, new connection each time" proxy.test /small.txt -c64 -H "Connection: close"
    if command -v h2load >/dev/null 2>&1; then
      rate=$(taskset -c 4,5 h2load -t2 -c16 -m8 -D"$DURATION" -H ':authority: proxy.test' "https://$H:$S/small.txt" 2>&1 |
        awk '/^finished in/ { printf "%d", $4 }')
      echo "GET, HTTP/2 (16 clients x 8 streams)|$LABEL|${rate:-0}" >> "$W/results"
    fi
    kill "$A"; wait "$A" 2>/dev/null
    echo "round $round $LABEL done" >&2
  done
done
printf '\n| Request |'; for bin in "${BINS[@]}"; do printf ' %s |' "${bin%%=*}"; done
printf '\n|---|'; for bin in "${BINS[@]}"; do printf -- '---:|'; done; echo
cut -d'|' -f1 "$W/results" | awk '!seen[$0]++' | while IFS= read -r name; do
  printf '| %s |' "$name"
  for bin in "${BINS[@]}"; do
    awk -F'|' -v n="$name" -v l="${bin%%=*}" '$1 == n && $2 == l { print $3 }' "$W/results" | sort -n |
      awk '{ v[NR] = $1 } END { printf " %d |", v[int((NR + 1) / 2)] }'
  done
  echo
done
