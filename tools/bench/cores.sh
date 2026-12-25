#!/usr/bin/env bash
# Scaling over CPU cores: the same requests with the server on 1, 2, 3 ... cores.
#
#   tools/bench/cores.sh [--cores "1 2 3 4"] [--rounds N] [--duration SECONDS] [--conns N]
#                        [--only REGEX] [nginx] [haproxy] LABEL=PATH_TO_RUST_PROXY ...
#
# Needs wrk, nginx (origin), openssl, curl; h2load is optional. The server gets the first N CPUs,
# the origin and the load generator share all others, so the machine sets the limit: the table
# shows how many cores the server really used. If that is clearly below N, the generator or the
# origin was the limit, and requests per second per used core is the value to compare.
# Everything uses 127.0.0.1 and a temporary directory.
set -u
CORES="1 2 3 4"; ROUNDS=3; DURATION=3; CONNS=128; ONLY=.; BINS=()
while [ $# -gt 0 ]; do
  case "$1" in
    --cores) CORES=$2; shift 2 ;;
    --rounds) ROUNDS=$2; shift 2 ;;
    --duration) DURATION=$2; shift 2 ;;
    --conns) CONNS=$2; shift 2 ;;
    --only) ONLY=$2; shift 2 ;;
    *=*) BINS+=("$1"); shift ;;
    nginx|haproxy) BINS+=("$1=$1"); shift ;;
    *) echo "unknown argument: $1" >&2; exit 2 ;;
  esac
done
[ ${#BINS[@]} -gt 0 ] || { sed -n 2,12p "$0" >&2; exit 2; }
CPUS=$(nproc); TICK=$(getconf CLK_TCK)
O=${ORIGIN_PORT:-19350}; P=${PORT:-18281}; S=$((P + 1)); H=127.0.0.1
ulimit -n 65535 2>/dev/null || true
W=$(mktemp -d); chmod 755 "$W"; mkdir -p "$W"/{www,logs}
PIDS=()
trap 'for p in "${PIDS[@]:-}"; do [ -n "$p" ] && kill "$p" 2>/dev/null; done; wait 2>/dev/null; rm -rf "$W"' EXIT
head -c 768 /dev/urandom | base64 | tr -d '\n' > "$W/www/small.txt"; head -c 204800 /dev/urandom > "$W/www/large.bin"; touch -d '1 hour ago' "$W/www/"*
openssl req -x509 -newkey ec -pkeyopt ec_paramgen_curve:prime256v1 -nodes -days 7 -subj "/CN=proxy.test" \
  -addext "subjectAltName=DNS:proxy.test,DNS:static.test" -keyout "$W/key.pem" -out "$W/cert.pem" 2>/dev/null
cat "$W/cert.pem" "$W/key.pem" > "$W/both.pem"
TEMP="client_body_temp_path $W/logs/a; proxy_temp_path $W/logs/b; fastcgi_temp_path $W/logs/c;
  uwsgi_temp_path $W/logs/d; scgi_temp_path $W/logs/e;"
nginx_conf() { # file workers servers
  cat > "$W/$1" <<EOF
worker_processes $2; daemon off; pid $W/logs/$1.pid; error_log $W/logs/$1.err;
events { worker_connections 8192; }
http { access_log off; http2 on; keepalive_requests 100000000; sendfile on; $TEMP $3 }
EOF
}
nginx_conf origin.conf 3 "server { listen $H:$O; add_header Cache-Control 'public, max-age=600';
  location / { return 200 '$(cat "$W/www/small.txt")'; } location = /large.bin { root $W/www; } }"
vhost() { # id cache extra
  echo "{ \"id\": \"$1\", \"frontend\": { \"hosts\": [\"$1.test\"] }, $3
    \"backends\": [ { \"id\": \"o\", \"url\": \"http://$H:$O\", \"allow_private\": true } ], \"cache\": { \"enabled\": $2 } }"
}
cat > "$W/config.json" <<EOF
{ "tls": { "certificates": [ { "id": "b", "cert_file": "b.crt", "key_file": "b.key", "hosts": ["proxy.test", "static.test"] } ] },
  "cache": { "enabled": true },
  "web_services": [ { "id": "w", "name": "w", "document_root": "$W/www" } ],
  "vhosts": [ $(vhost proxy false ""), $(vhost cache true ""),
    { "id": "static", "frontend": { "hosts": ["static.test"] }, "source": { "type": "web_server", "web_service_id": "w" } },
    $(vhost limited false '"rate_limit": { "enabled": true, "requests": 1000000, "window_seconds": 1, "burst": 1000000 },') ] }
EOF
printf 'wrk.method = "POST"\nwrk.body = string.rep("x", 512)\n' > "$W/post.lua"

start() { # label binary cores
  local cpus=0; [ "$3" -gt 1 ] && cpus=0-$(($3 - 1))
  case $2 in
    nginx)
      nginx_conf server.conf "$3" "upstream o { server $H:$O; keepalive 256; }
        server { listen $H:$P reuseport; listen $H:$S ssl reuseport; server_name static.test; root $W/www;
          ssl_certificate $W/cert.pem; ssl_certificate_key $W/key.pem; }
        server { listen $H:$P; listen $H:$S ssl; server_name proxy.test;
          ssl_certificate $W/cert.pem; ssl_certificate_key $W/key.pem;
          location / { proxy_pass http://o; proxy_http_version 1.1; proxy_set_header Connection ''; } }"
      taskset -c "$cpus" nginx -c "$W/server.conf" -p "$W/" 2> "$W/server.log" & ;;
    haproxy)
      cat > "$W/h.cfg" <<EOF
global
 nbthread $3
 maxconn 8000
defaults
 mode http
 timeout client 60s
 timeout connect 5s
 timeout server 60s
frontend f
 bind $H:$P
 bind $H:$S ssl crt $W/both.pem alpn h2,http/1.1
 default_backend b
backend b
 http-reuse always
 server o $H:$O
EOF
      taskset -c "$cpus" haproxy -db -f "$W/h.cfg" > "$W/server.log" 2>&1 & ;;
    *)
      rm -rf "$W/data"; mkdir -p "$W/data/certs"; chmod 700 "$W/data" "$W/data/certs"
      cp "$W/cert.pem" "$W/data/certs/b.crt"; cp "$W/key.pem" "$W/data/certs/b.key"; chmod 600 "$W"/data/certs/*
      taskset -c "$cpus" "$2" --data-dir "$W/data" --config "$W/config.json" --headless serve \
        --proxy-listen $H:$P --tls-listen $H:$S > "$W/server.log" 2>&1 & ;;
  esac
  A=$!; PIDS[1]=$A
  for _ in $(seq 60); do
    [ "$(curl -s -o /dev/null -w '%{http_code}' -H 'Host: proxy.test' "http://$H:$P/small.txt")" = 200 ] && return
    kill -0 "$A" 2>/dev/null || break
    sleep 0.3
  done
  echo "$1 did not start:" >&2; tail -5 "$W/server.log" >&2; exit 1
}
ticks() { cat /proc/"$A"/stat $(pgrep -P "$A" | sed 's|.*|/proc/&/stat|') 2>/dev/null | awk '{ s += $14 + $15 } END { print s }'; }
run() { # name host url [wrk options]
  local name=$1 host=$2 url=$3 out rate p99 t0 t1 c0 c1 n; shift 3
  [[ $name =~ $ONLY ]] || return
  : > "$W/rounds"
  for n in $(seq "$ROUNDS"); do
    c0=$(ticks); t0=$(date +%s%N)
    if [ "$name" = "HTTP/2" ]; then
      out=$(taskset -c "$LOAD" h2load -t"$THREADS" -c$((CONNS / 4)) -m8 -D"$DURATION" -H ":authority: $host" "$url" 2>&1)
      rate=$(awk '/^finished in/ { printf "%d", $4 }' <<<"$out"); p99=-
    else
      out=$(taskset -c "$LOAD" wrk -t"$THREADS" -c"$CONNS" -d"${DURATION}s" --latency -H "Host: $host" "$@" "$url" 2>&1)
      rate=$(awk '/^Requests.sec/ { printf "%d", $2 }' <<<"$out"); p99=$(awk '$1 == "99%" { print $2 }' <<<"$out")
      grep -q "Non-2xx" <<<"$out" && { echo "  $LABEL $name: non-2xx answers" >&2; rate=0; }
    fi
    c1=$(ticks); t1=$(date +%s%N)
    echo "${rate:-0} $p99 $(awk -v a="$c0" -v b="$c1" -v s="$t0" -v e="$t1" -v t="$TICK" 'BEGIN { printf "%.2f", (b - a) / t / ((e - s) / 1e9) }')" >> "$W/rounds"
  done
  sort -n "$W/rounds" | awk -v n="$name" -v l="$LABEL" -v c="$N" '{ v[NR] = $0 } END {
    split(v[int((NR + 1) / 2)], x, " "); printf "| %s | %s | %d | %d | %s | %.2f | %d |\n", n, l, c, x[1], x[2], x[3], (x[3] > 0 ? x[1] / x[3] : 0) }'
}
echo "| Request | Server | Cores | Requests/s | p99 | Cores used | Per used core |"
echo "|---|---|---:|---:|---:|---:|---:|"
for N in $CORES; do
  [ "$N" -lt "$CPUS" ] || { echo "skipped $N cores: no CPU left for the load generator" >&2; continue; }
  LOAD=$N-$((CPUS - 1)); THREADS=$((CPUS - N))
  taskset -c "$LOAD" nginx -c "$W/origin.conf" -p "$W/" 2>/dev/null & PIDS[0]=$!
  for bin in "${BINS[@]}"; do
    LABEL=${bin%%=*}; B=${bin#*=}; start "$LABEL" "$B" "$N"
    taskset -c "$LOAD" wrk -t"$THREADS" -c64 -d1s -H "Host: proxy.test" "http://$H:$P/small.txt" > /dev/null 2>&1
    if [ "$B" != haproxy ]; then
      run "static HTTP" static.test "http://$H:$P/small.txt"
      run "static HTTPS" static.test "https://$H:$S/small.txt"
    fi
    run "proxy HTTP" proxy.test "http://$H:$P/small.txt"
    run "proxy HTTPS" proxy.test "https://$H:$S/small.txt"
    run "new HTTP connection" proxy.test "http://$H:$P/small.txt" -H "Connection: close"
    run "new HTTPS connection" proxy.test "https://$H:$S/small.txt" -H "Connection: close"
    run "proxy HTTP 200 KB" proxy.test "http://$H:$P/large.bin"
    run "proxy HTTPS 200 KB" proxy.test "https://$H:$S/large.bin"
    run "POST 512 B" proxy.test "http://$H:$P/post" -s "$W/post.lua"
    command -v h2load > /dev/null && run "HTTP/2" proxy.test "https://$H:$S/small.txt"
    if [ "$B" != nginx ] && [ "$B" != haproxy ]; then
      run "cache hit" cache.test "http://$H:$P/small.txt"
      run "rate limit" limited.test "http://$H:$P/small.txt"
    fi
    kill "$A"; wait "$A" 2>/dev/null; sleep 0.5
  done
  kill "${PIDS[0]}"; wait "${PIDS[0]}" 2>/dev/null; sleep 0.5
done
