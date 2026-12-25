#!/usr/bin/env bash
# Reproducible RustProxy / nginx / HAProxy comparison.
#
#   tools/bench/bench.sh [--rounds N] [--duration SECONDS] [--conns N] [--pin] \
#                        [--no-nginx] [--no-haproxy] [LABEL=PATH_TO_RUST_PROXY ...]
#
# Needs: wrk, openssl, curl, taskset (with --pin), and nginx / haproxy in PATH
# (or NGINX_BIN / HAPROXY_BIN). Everything runs on 127.0.0.1 from a temporary
# directory; nothing is installed and no privileges are needed.
#
# Scenarios (1 KiB body, HTTP/1.1 keep-alive, identical origin for every proxy):
#   static_http, static_https   RustProxy Web Service vs nginx `root`
#   proxy_http,  proxy_https    reverse proxy to a local nginx origin
# HAProxy takes part in the proxy scenarios only (it does not serve files).
#
# Every server is started alone, must answer 200 before the measurement starts,
# is warmed up for 3 s, and a round with any non-2xx answer is rejected, so a
# server that is still starting (health checks) can never inflate the result.
# With --pin the origin and wrk share CPU 0 and the server under test gets
# CPU 1 alone (one worker everywhere), which removes scheduler noise on small
# machines and compares CPU efficiency per core. With 6 or more CPUs the origin
# gets CPUs 2-3 and wrk CPUs 4-5 instead, so that neither of them limits a fast
# server. "server CPU" is the utilisation of the server under test: a value well
# below 100% (per core) means the load generator or the origin was the limit.
# --only LIST runs a subset of scenarios, for example --only proxy_http,proxy_https.
set -u
OP=${ORIGIN_PORT:-9100}  # origin listen port (set ORIGIN_PORT if 9100 is taken)
ROUNDS=3; DURATION=5; CONNS=64; PIN=0; USE_NGINX=1; USE_HAPROXY=1; ONLY=; BINS=()
while [ $# -gt 0 ]; do
  case "$1" in
    --rounds) ROUNDS=$2; shift 2 ;;
    --duration) DURATION=$2; shift 2 ;;
    --conns) CONNS=$2; shift 2 ;;
    --pin) PIN=1; shift ;;
    --only) ONLY=$2; shift 2 ;;
    --no-nginx) USE_NGINX=0; shift ;;
    --no-haproxy) USE_HAPROXY=0; shift ;;
    *=*) BINS+=("$1"); shift ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
done
NGINX_BIN=${NGINX_BIN:-$(command -v nginx || true)}
HAPROXY_BIN=${HAPROXY_BIN:-$(command -v haproxy || true)}
WRK=${WRK_BIN:-$(command -v wrk || true)}
[ -n "$WRK" ] || { echo "wrk not found" >&2; exit 1; }
[ "$USE_NGINX" = 0 ] || [ -n "$NGINX_BIN" ] || { echo "nginx not found (use --no-nginx)" >&2; exit 1; }
[ "$USE_HAPROXY" = 0 ] || [ -n "$HAPROXY_BIN" ] || { echo "haproxy not found (use --no-haproxy)" >&2; exit 1; }
ulimit -n 65535 2>/dev/null || true

W=$(mktemp -d); chmod 755 "$W"  # nginx workers may run as another user when started by root
trap 'cleanup; rm -rf "$W"' EXIT
mkdir -p "$W"/{www,logs,rp,rpdata/certs}; chmod 700 "$W/rpdata" "$W/rpdata/certs"
head -c 1024 /dev/urandom | base64 -w0 | head -c 1024 > "$W/www/small.txt"
openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes -days 7 \
  -keyout "$W/rp/key.pem" -out "$W/rp/cert.pem" -subj "/CN=bench.test" \
  -addext "subjectAltName=DNS:static.test,DNS:proxy.test" 2>/dev/null
cat "$W/rp/cert.pem" "$W/rp/key.pem" > "$W/rp/hap.pem"
cp "$W/rp/cert.pem" "$W/rpdata/certs/bench.crt"; cp "$W/rp/key.pem" "$W/rpdata/certs/bench.key"
chmod 600 "$W/rp/key.pem" "$W/rp/hap.pem" "$W"/rpdata/certs/*
OW=1; WT=1
if [ "$PIN" = 1 ] && [ "$(nproc)" -ge 6 ]; then NW=1; OW=2; WT=2; ORIGIN_CPU="taskset -c 2,3"; SERVER_CPU="taskset -c 1"; WRK_CPU="taskset -c 4,5"
elif [ "$PIN" = 1 ]; then NW=1; ORIGIN_CPU="taskset -c 0"; SERVER_CPU="taskset -c 1"; WRK_CPU="taskset -c 0"
else NW=2; ORIGIN_CPU=""; SERVER_CPU=""; WRK_CPU=""; fi

cat > "$W/origin.conf" <<EOF
worker_processes $OW; daemon off; pid $W/logs/origin.pid; error_log $W/logs/origin.err warn;
events { worker_connections 4096; }
http { access_log off; sendfile on; keepalive_requests 1000000; keepalive_timeout 120;
  client_body_temp_path $W/logs/o1; proxy_temp_path $W/logs/o2; fastcgi_temp_path $W/logs/o3; uwsgi_temp_path $W/logs/o4; scgi_temp_path $W/logs/o5;
  server { listen 127.0.0.1:$OP; root $W/www; } }
EOF
cat > "$W/nginx.conf" <<EOF
worker_processes $NW; daemon off; pid $W/logs/nginx.pid; error_log $W/logs/nginx.err warn;
events { worker_connections 4096; }
http { access_log off; sendfile on; tcp_nopush on; keepalive_timeout 65; keepalive_requests 1000000;
  client_body_temp_path $W/logs/t1; proxy_temp_path $W/logs/t2; fastcgi_temp_path $W/logs/t3; uwsgi_temp_path $W/logs/t4; scgi_temp_path $W/logs/t5;
  upstream origin { server 127.0.0.1:$OP; keepalive 256; }
  server { listen 127.0.0.1:8082; listen 127.0.0.1:8445 ssl; ssl_certificate $W/rp/cert.pem; ssl_certificate_key $W/rp/key.pem;
    server_name static.test; root $W/www; }
  server { listen 127.0.0.1:8083; listen 127.0.0.1:8446 ssl; ssl_certificate $W/rp/cert.pem; ssl_certificate_key $W/rp/key.pem;
    server_name proxy.test; location / { proxy_pass http://origin; proxy_http_version 1.1; proxy_set_header Connection ""; proxy_set_header Host \$host; } } }
EOF
cat > "$W/haproxy.cfg" <<EOF
global
  nbthread $NW
  maxconn 20000
defaults
  mode http
  timeout connect 5s
  timeout client 60s
  timeout server 60s
  option http-keep-alive
frontend fe
  bind 127.0.0.1:8084
  bind 127.0.0.1:8447 ssl crt $W/rp/hap.pem alpn http/1.1
  default_backend be
backend be
  server o1 127.0.0.1:$OP
EOF
cat > "$W/rp/config.json" <<EOF
{
  "web_services": [ { "id": "st", "name": "st", "document_root": "$W/www" } ],
  "vhosts": [
    { "id": "static", "frontend": { "hosts": ["static.test"] }, "source": { "type": "web_server", "web_service_id": "st" } },
    { "id": "proxy", "frontend": { "hosts": ["proxy.test"] }, "backends": [ { "id": "o1", "url": "http://127.0.0.1:$OP", "allow_private": true } ],
      "cache": { "enabled": false } }
  ],
  "tls": { "certificates": [ { "id": "bench", "cert_file": "bench.crt", "key_file": "bench.key", "hosts": ["static.test", "proxy.test"] } ] },
  "cache": { "enabled": false }
}
EOF

PIDS=()
cleanup() { for p in "${PIDS[@]:-}"; do [ -n "$p" ] && kill "$p" 2>/dev/null; done; wait 2>/dev/null; PIDS=(); }
start() { "$@" >"$W/logs/last.log" 2>&1 & PIDS+=($!); }
ready() { # url host
  for _ in $(seq 60); do
    [ "$(curl -sk -o /dev/null -w '%{http_code}' -H "Host: $2" "$1")" = 200 ] && return 0; sleep 0.5
  done; return 1
}
median() { sort -n | awk '{a[NR]=$1} END{print a[int((NR+1)/2)]}'; }
declare -A RESULT
cpu_ticks() { # total user+system ticks of the server under test and its workers
  local total=0 p t
  for p in $SERVER_PID $(pgrep -P "$SERVER_PID" 2>/dev/null); do
    t=$(sed 's/.*) //' "/proc/$p/stat" 2>/dev/null | awk '{print $12+$13}'); total=$((total + ${t:-0}))
  done; echo "$total"
}
run_case() { # name url host
  local name=$1 url=$2 host=$3 vals=() out rps c0 t0 cpu
  if [ -n "$ONLY" ] && [[ ",$ONLY," != *",${name#*|},"* ]]; then return; fi
  $WRK_CPU "$WRK" -t$WT -c"$CONNS" -d3s -H "Host: $host" "$url" >/dev/null 2>&1
  c0=$(cpu_ticks); t0=$(date +%s%N)
  for _ in $(seq "$ROUNDS"); do
    out=$($WRK_CPU "$WRK" -t$WT -c"$CONNS" -d"${DURATION}s" -H "Host: $host" "$url" 2>&1)
    if echo "$out" | grep -q "Non-2xx"; then echo "  $name: rejected round (non-2xx answers)" >&2; continue; fi
    rps=$(echo "$out" | awk '/Requests\/sec/{print int($2)}'); [ -n "$rps" ] && vals+=("$rps")
  done
  cpu=$(( ($(cpu_ticks) - c0) * 1000000000 / $(getconf CLK_TCK) * 100 / ($(date +%s%N) - t0) ))
  if [ "${#vals[@]}" -gt 0 ]; then RESULT[$name]=$(printf '%s\n' "${vals[@]}" | median); else RESULT[$name]=n/a; fi
  echo "  $name = ${RESULT[$name]} req/s (server CPU ${cpu}%)" >&2
}
with_origin() { start $ORIGIN_CPU "$NGINX_BIN" -c "$W/origin.conf" -p "$W/" -e "$W/logs/origin.err"; sleep 1; }

declare -a ORDER=()
bench_rustproxy() { # label bin
  local label=$1 bin=$2
  echo "== RustProxy $label" >&2; cleanup; rm -f "$W"/rpdata/*.sqlite3*; with_origin  # an older release may not read a newer database
  start $SERVER_CPU "$bin" --data-dir "$W/rpdata" --config "$W/rp/config.json" --headless serve \
    --proxy-listen 127.0.0.1:8081 --tls-listen 127.0.0.1:8444
  SERVER_PID=${PIDS[-1]}
  ready http://127.0.0.1:8081/small.txt proxy.test && ready http://127.0.0.1:8081/small.txt static.test || { echo "  not ready" >&2; return; }
  run_case "$label|static_http" http://127.0.0.1:8081/small.txt static.test
  run_case "$label|static_https" https://127.0.0.1:8444/small.txt static.test
  run_case "$label|proxy_http" http://127.0.0.1:8081/small.txt proxy.test
  run_case "$label|proxy_https" https://127.0.0.1:8444/small.txt proxy.test
  ORDER+=("$label")
}
bench_nginx() {
  echo "== nginx $("$NGINX_BIN" -v 2>&1 | sed 's/.*nginx\///')" >&2; cleanup; with_origin
  start $SERVER_CPU "$NGINX_BIN" -c "$W/nginx.conf" -p "$W/" -e "$W/logs/nginx.err"
  SERVER_PID=${PIDS[-1]}
  ready http://127.0.0.1:8083/small.txt proxy.test || { echo "  not ready" >&2; return; }
  run_case "nginx|static_http" http://127.0.0.1:8082/small.txt static.test
  run_case "nginx|static_https" https://127.0.0.1:8445/small.txt static.test
  run_case "nginx|proxy_http" http://127.0.0.1:8083/small.txt proxy.test
  run_case "nginx|proxy_https" https://127.0.0.1:8446/small.txt proxy.test
  ORDER+=("nginx")
}
bench_haproxy() {
  echo "== haproxy $("$HAPROXY_BIN" -v | head -1 | awk '{print $3}')" >&2; cleanup; with_origin
  start $SERVER_CPU "$HAPROXY_BIN" -f "$W/haproxy.cfg"
  SERVER_PID=${PIDS[-1]}
  ready http://127.0.0.1:8084/small.txt proxy.test || { echo "  not ready" >&2; return; }
  run_case "haproxy|proxy_http" http://127.0.0.1:8084/small.txt proxy.test
  run_case "haproxy|proxy_https" https://127.0.0.1:8447/small.txt proxy.test
  ORDER+=("haproxy")
}
for spec in "${BINS[@]:-}"; do [ -n "$spec" ] && bench_rustproxy "${spec%%=*}" "${spec#*=}"; done
[ "$USE_NGINX" = 1 ] && bench_nginx
[ "$USE_HAPROXY" = 1 ] && bench_haproxy
cleanup

echo
echo "wrk -t$WT -c$CONNS, ${DURATION}s x $ROUNDS rounds (median), $([ "$PIN" = 1 ] && echo "server pinned to one CPU" || echo "all CPUs"), $(nproc) CPU(s)"
echo
echo "| Server | static HTTP | static HTTPS | proxy HTTP | proxy HTTPS |"
echo "|---|---:|---:|---:|---:|"
for s in "${ORDER[@]:-}"; do
  [ -n "$s" ] && echo "| $s | ${RESULT[$s|static_http]:--} | ${RESULT[$s|static_https]:--} | ${RESULT[$s|proxy_http]:--} | ${RESULT[$s|proxy_https]:--} |"
done
