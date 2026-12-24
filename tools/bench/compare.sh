#!/usr/bin/env bash
# Popular web servers and reverse proxies under the same conditions as RustProxy.
#
#   tools/bench/compare.sh [--rounds N] [--duration SECONDS] [--conns N] [LABEL=PATH_TO_RUST_PROXY ...]
#
# Needs 6 or more CPUs, wrk, nginx (also the origin), openssl and curl. Every other server is
# used when its binary is given: HAPROXY_BIN, APACHE_BIN (with APACHE_MODULES), LIGHTTPD_BIN,
# CADDY_BIN, TRAEFIK_BIN, ENVOY_BIN; SERVER_LD_PATH is added to LD_LIBRARY_PATH of Apache and
# lighttpd. Nothing is installed; everything runs on 127.0.0.1 from a temporary directory.
#
# Conditions, the same for every server: alone on CPU 1 with one worker (thread, GOMAXPROCS),
# origin on CPUs 2-3, wrk on CPUs 4-5, HTTP/1.1 keep-alive, 1 KiB body, the same ECDSA P-256
# certificate, no access log, no cache, no compression. RustProxy keeps its statistics, traffic
# analytics and request log on, because they cannot be switched off. Servers without a file
# server have no static result. "server CPU" must be close to 100%, otherwise something else
# was the limit.
set -u
ROUNDS=3; DURATION=4; CONNS=64; BINS=()
while [ $# -gt 0 ]; do
  case "$1" in
    --rounds) ROUNDS=$2; shift 2 ;;
    --duration) DURATION=$2; shift 2 ;;
    --conns) CONNS=$2; shift 2 ;;
    *=*) BINS+=("$1"); shift ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
done
[ "$(nproc)" -ge 6 ] || { echo "6 CPUs are needed" >&2; exit 1; }
NGINX=${NGINX_BIN:-$(command -v nginx)} || { echo "nginx not found" >&2; exit 1; }
HAPROXY=${HAPROXY_BIN:-$(command -v haproxy || true)}
OP=${ORIGIN_PORT:-19555}; P=${PORT:-19600}; S=$((P + 1))
ulimit -n 65535 2>/dev/null || true
W=$(mktemp -d); chmod 755 "$W"
PIDS=()
cleanup() { for p in "${PIDS[@]:-}"; do [ -n "$p" ] && kill "$p" 2>/dev/null; done; wait 2>/dev/null; PIDS=(); }
trap 'cleanup; rm -rf "$W"' EXIT
mkdir -p "$W"/{www,logs,rp,rpdata/certs}; chmod 700 "$W/rpdata" "$W/rpdata/certs"
head -c 768 /dev/urandom | base64 | tr -d '\n' > "$W/www/small.txt"
openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes -days 7 -subj "/CN=bench.test" \
  -addext "subjectAltName=DNS:static.test,DNS:proxy.test" -keyout "$W/key.pem" -out "$W/cert.pem" 2>/dev/null
cat "$W/cert.pem" "$W/key.pem" > "$W/both.pem"
cp "$W/cert.pem" "$W/rpdata/certs/bench.crt"; cp "$W/key.pem" "$W/rpdata/certs/bench.key"
chmod 600 "$W"/*.pem "$W"/rpdata/certs/*
TMPS="client_body_temp_path $W/logs/a; proxy_temp_path $W/logs/b; fastcgi_temp_path $W/logs/c; uwsgi_temp_path $W/logs/d; scgi_temp_path $W/logs/e;"
ORIGIN="http://127.0.0.1:$OP"

cat > "$W/origin.conf" <<EOF
worker_processes 2; daemon off; pid $W/logs/origin.pid; error_log $W/logs/origin.err;
events { worker_connections 4096; }
http { access_log off; sendfile on; keepalive_requests 1000000; keepalive_timeout 120; $TMPS
  server { listen 127.0.0.1:$OP; root $W/www; } }
EOF
cat > "$W/nginx.conf" <<EOF
worker_processes 1; daemon off; pid $W/logs/nginx.pid; error_log $W/logs/nginx.err;
events { worker_connections 4096; }
http { access_log off; sendfile on; tcp_nopush on; keepalive_requests 1000000; $TMPS
  ssl_certificate $W/cert.pem; ssl_certificate_key $W/key.pem;
  upstream origin { server 127.0.0.1:$OP; keepalive 256; keepalive_requests 1000000; }
  server { listen 127.0.0.1:$P; listen 127.0.0.1:$S ssl; server_name static.test; root $W/www; }
  server { listen 127.0.0.1:$P; listen 127.0.0.1:$S ssl; server_name proxy.test;
    location / { proxy_pass http://origin; proxy_http_version 1.1; proxy_set_header Connection ""; proxy_set_header Host \$host; } } }
EOF
cat > "$W/haproxy.cfg" <<EOF
global
  nbthread 1
  maxconn 20000
defaults
  mode http
  timeout connect 5s
  timeout client 60s
  timeout server 60s
frontend fe
  bind 127.0.0.1:$P
  bind 127.0.0.1:$S ssl crt $W/both.pem alpn http/1.1
  default_backend be
backend be
  server o1 127.0.0.1:$OP
EOF
AM=${APACHE_MODULES:-/usr/lib/apache2/modules}
{
  for m in mpm_event authz_core mime proxy proxy_http socache_shmcb ssl unixd; do
    [ -e "$AM/mod_$m.so" ] && echo "LoadModule ${m}_module $AM/mod_$m.so"
  done
  cat <<EOF
ServerRoot $W
PidFile $W/logs/apache.pid
ErrorLog $W/logs/apache.err
ServerName bench.test
User nobody
Group nogroup
Mutex pthread
Listen 127.0.0.1:$P
Listen 127.0.0.1:$S
StartServers 1
ServerLimit 4
ThreadsPerChild 100
MaxRequestWorkers 400
KeepAlive On
MaxKeepAliveRequests 0
KeepAliveTimeout 60
TypesConfig /dev/null
SSLCertificateFile $W/cert.pem
SSLCertificateKeyFile $W/key.pem
<Directory $W/www>
  Require all granted
  AllowOverride None
</Directory>
EOF
  for port in $P $S; do
    ssl=; [ "$port" = "$S" ] && ssl="SSLEngine on"
    printf '<VirtualHost 127.0.0.1:%s>\n ServerName static.test\n %s\n DocumentRoot %s/www\n</VirtualHost>\n' "$port" "$ssl" "$W"
    printf '<VirtualHost 127.0.0.1:%s>\n ServerName proxy.test\n %s\n ProxyPreserveHost On\n ProxyPass / %s/ enablereuse=on keepalive=on\n</VirtualHost>\n' "$port" "$ssl" "$ORIGIN"
  done
} > "$W/apache.conf"
cat > "$W/lighttpd.conf" <<EOF
server.modules = ("mod_openssl", "mod_proxy")
server.bind = "127.0.0.1"
server.port = $P
server.document-root = "$W/www"
server.errorlog = "$W/logs/lighttpd.err"
server.max-keep-alive-requests = 65535
server.max-fds = 16384
mimetype.assign = (".txt" => "text/plain")
\$SERVER["socket"] == "127.0.0.1:$S" { ssl.engine = "enable" ssl.pemfile = "$W/cert.pem" ssl.privkey = "$W/key.pem" }
\$HTTP["host"] == "proxy.test" { proxy.server = ("" => (("host" => "127.0.0.1", "port" => $OP))) }
EOF
cat > "$W/Caddyfile" <<EOF
{
  auto_https off
  admin off
  persist_config off
  default_sni proxy.test
  fallback_sni proxy.test
}
http://static.test:$P, https://static.test:$S {
  bind 127.0.0.1
  root * $W/www
  file_server
  SITE
}
http://proxy.test:$P, https://proxy.test:$S {
  bind 127.0.0.1
  reverse_proxy 127.0.0.1:$OP {
    transport http {
      keepalive_idle_conns_per_host 256
    }
  }
  SITE
}
EOF
# `tls` is only valid in an https site: write the http and https sites separately.
python3 - "$W" "$P" "$S" <<'EOF'
import re, sys
w, p, s = sys.argv[1:]
text = open(f"{w}/Caddyfile").read()
head, sites = text.split("}\nhttp://", 1)
out = head + "}\n"
for site in ("http://" + sites).split("\nhttp://"):
    body = site[site.index("{"):]
    host = re.search(r"(\w+\.test)", site).group(1)
    out += f"http://{host}:{p} " + body.replace("  SITE\n", "") + "\n"
    out += f"https://{host}:{s} " + body.replace("  SITE\n", f"  tls {w}/cert.pem {w}/key.pem\n") + "\n"
open(f"{w}/Caddyfile", "w").write(out)
EOF
cat > "$W/traefik.yml" <<EOF
global: { checkNewVersion: false, sendAnonymousUsage: false }
log: { level: ERROR }
entryPoints:
  web: { address: "127.0.0.1:$P" }
  websecure: { address: "127.0.0.1:$S" }
serversTransport: { maxIdleConnsPerHost: 256 }
providers: { file: { filename: "$W/dynamic.yml" } }
EOF
cat > "$W/dynamic.yml" <<EOF
http:
  routers:
    plain: { rule: "Host(\`proxy.test\`)", entryPoints: [web], service: origin }
    secure: { rule: "Host(\`proxy.test\`)", entryPoints: [websecure], service: origin, tls: {} }
  services:
    origin: { loadBalancer: { servers: [ { url: "$ORIGIN" } ] } }
tls:
  stores: { default: { defaultCertificate: { certFile: "$W/cert.pem", keyFile: "$W/key.pem" } } }
EOF
envoy_listener() { # name port tls
  cat <<EOF
  - name: $1
    address: { socket_address: { address: 127.0.0.1, port_value: $2 } }
    filter_chains:
    - filters:
      - name: envoy.filters.network.http_connection_manager
        typed_config:
          "@type": type.googleapis.com/envoy.extensions.filters.network.http_connection_manager.v3.HttpConnectionManager
          stat_prefix: $1
          http_filters:
          - name: envoy.filters.http.router
            typed_config: { "@type": type.googleapis.com/envoy.extensions.filters.http.router.v3.Router }
          route_config:
            virtual_hosts:
            - { name: all, domains: ["*"], routes: [ { match: { prefix: "/" }, route: { cluster: origin } } ] }
EOF
  [ "$3" = tls ] && cat <<EOF
      transport_socket:
        name: envoy.transport_sockets.tls
        typed_config:
          "@type": type.googleapis.com/envoy.extensions.transport_sockets.tls.v3.DownstreamTlsContext
          common_tls_context: { tls_certificates: [ { certificate_chain: { filename: $W/cert.pem }, private_key: { filename: $W/key.pem } } ] }
EOF
}
{
  echo "static_resources:"; echo "  listeners:"
  envoy_listener plain "$P" no; envoy_listener secure "$S" tls
  cat <<EOF
  clusters:
  - name: origin
    type: STATIC
    load_assignment:
      cluster_name: origin
      endpoints: [ { lb_endpoints: [ { endpoint: { address: { socket_address: { address: 127.0.0.1, port_value: $OP } } } } ] } ]
EOF
} > "$W/envoy.yaml"
cat > "$W/rp/config.json" <<EOF
{ "web_services": [ { "id": "st", "name": "st", "document_root": "$W/www" } ],
  "vhosts": [
    { "id": "static", "frontend": { "hosts": ["static.test"] }, "source": { "type": "web_server", "web_service_id": "st" } },
    { "id": "proxy", "frontend": { "hosts": ["proxy.test"] }, "cache": { "enabled": false },
      "backends": [ { "id": "o1", "url": "$ORIGIN", "allow_private": true } ] } ],
  "tls": { "certificates": [ { "id": "bench", "cert_file": "bench.crt", "key_file": "bench.key", "hosts": ["static.test", "proxy.test"] } ] },
  "cache": { "enabled": false } }
EOF

ticks() {
  local total=0 p t
  for p in $1 $(pgrep -P "$1" 2>/dev/null); do
    t=$(sed 's/.*) //' "/proc/$p/stat" 2>/dev/null | awk '{print $12+$13}'); total=$((total + ${t:-0}))
  done; echo "$total"
}
rss() { # KiB, proportional share, with children
  local total=0 p k
  for p in $1 $(pgrep -P "$1" 2>/dev/null); do
    k=$(awk '/^Pss:/{print $2}' "/proc/$p/smaps_rollup" 2>/dev/null); total=$((total + ${k:-0}))
  done; echo $((total / 1024))
}
ROWS=()
measure() { # label static(1|0) command...
  local label=$1 static=$2 pid name url host rps lat out vals c0 t0 cpu row; shift 2
  cleanup
  taskset -c 2,3 "$NGINX" -c "$W/origin.conf" -p "$W/" -e "$W/logs/origin.err" & PIDS+=($!)
  taskset -c 1 "$@" > "$W/logs/server.log" 2>&1 & pid=$!; PIDS+=("$pid")
  local ok=0
  for _ in $(seq 60); do
    [ "$(curl -sk -o /dev/null -w '%{http_code}' -H 'Host: proxy.test' "http://127.0.0.1:$P/small.txt")" = 200 ] && { ok=1; break; }
    sleep 0.3
  done
  [ "$ok" = 1 ] || { echo "== $label: not ready" >&2; for f in "$W/logs/server.log" "$W"/logs/*.err; do tail -n 5 "$f" >&2; done; return; }
  sleep 1; echo "== $label" >&2; row="| $label |"
  for name in proxy_http proxy_https static_http static_https; do
    host=${name%_*}.test; url="http://127.0.0.1:$P/small.txt"
    [ "${name#*_}" = https ] && url="https://127.0.0.1:$S/small.txt"
    if [ "${name%_*}" = static ] && [ "$static" = 0 ]; then row+=" - |"; continue; fi
    vals=(); lat=
    taskset -c 4,5 "$WRK" -t2 -c"$CONNS" -d2s -H "Host: $host" "$url" >/dev/null 2>&1
    c0=$(ticks "$pid"); t0=$(date +%s%N)
    for _ in $(seq "$ROUNDS"); do
      out=$(taskset -c 4,5 "$WRK" --latency -t2 -c"$CONNS" -d"${DURATION}s" -H "Host: $host" "$url" 2>&1)
      if echo "$out" | grep -qE "Non-2xx|unable|^Requests/sec: +0.00"; then echo "  $name: rejected round: $(echo "$out" | grep -E 'Non-2xx|unable|Requests/sec')" >&2; continue; fi
      vals+=("$(echo "$out" | awk '/Requests\/sec/{print int($2)}')"); lat=$(echo "$out" | awk '$1=="99%"{print $2; exit}')
    done
    cpu=$(( ($(ticks "$pid") - c0) * 1000000000 / $(getconf CLK_TCK) * 100 / ($(date +%s%N) - t0) ))
    rps=$(printf '%s\n' "${vals[@]:-n/a}" | sort -n | awk '{a[NR]=$1} END{print a[int((NR+1)/2)]}')
    echo "  $name = $rps req/s, p99 $lat, server CPU $cpu%" >&2
    row+=" $rps |"
  done
  ROWS+=("$row $(rss "$pid") |")
}
WRK=${WRK_BIN:-$(command -v wrk)} || { echo "wrk not found" >&2; exit 1; }

for spec in "${BINS[@]:-}"; do
  [ -n "$spec" ] && measure "${spec%%=*}" 1 "${spec#*=}" --data-dir "$W/rpdata" --config "$W/rp/config.json" --headless serve \
    --proxy-listen "127.0.0.1:$P" --tls-listen "127.0.0.1:$S"
done
measure "Nginx" 1 "$NGINX" -c "$W/nginx.conf" -p "$W/" -e "$W/logs/nginx.err"
[ -n "$HAPROXY" ] && measure "HAProxy" 0 "$HAPROXY" -f "$W/haproxy.cfg"
[ -n "${ENVOY_BIN:-}" ] && measure "Envoy" 0 "$ENVOY_BIN" -c "$W/envoy.yaml" --concurrency 1 --log-level error
export LD_LIBRARY_PATH=${SERVER_LD_PATH:-}
[ -n "${APACHE_BIN:-}" ] && measure "Apache" 1 "$APACHE_BIN" -d "$W" -f "$W/apache.conf" -DFOREGROUND
[ -n "${LIGHTTPD_BIN:-}" ] && measure "lighttpd" 1 "$LIGHTTPD_BIN" -D -f "$W/lighttpd.conf" ${LIGHTTPD_MODULES:+-m "$LIGHTTPD_MODULES"}
unset LD_LIBRARY_PATH
[ -n "${CADDY_BIN:-}" ] && measure "Caddy" 1 env GOMAXPROCS=1 HOME="$W" "$CADDY_BIN" run --config "$W/Caddyfile" --adapter caddyfile
[ -n "${TRAEFIK_BIN:-}" ] && measure "Traefik" 0 env GOMAXPROCS=1 "$TRAEFIK_BIN" --configFile="$W/traefik.yml"
cleanup
echo
echo "wrk -t2 -c$CONNS, ${DURATION}s x $ROUNDS rounds (median), every server on one CPU core; memory after the test"
echo
echo "| Server | proxy HTTP | proxy HTTPS | static HTTP | static HTTPS | memory MiB |"
echo "|---|---:|---:|---:|---:|---:|"
printf '%s\n' "${ROWS[@]}"
