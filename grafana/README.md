# Grafana dashboard

`rustproxy-overview.json` is a provisioning/import dashboard for the dedicated
RustProxy Prometheus exporter. It covers global traffic, status classes, vhost
latency, backend health/latency, upstream-client generation/retry/rotation diagnostics,
a dedicated Docker-vhost section, hot/cold/transient cache memory, Linux process and cgroup diagnostics, HTTP/2/HTTP/3/TLS/WebSocket
counters, Layer-4 streams, structured-log sink health, configuration inventory and bounded Traffic analytics.

The **Docker vhosts** row uses only the dedicated `rust_proxy_docker_*` metric
families and includes configured/enabled counts, request/error rates, p95 exchange
latency, backend health/EWMA latency/active work, traffic, probe age and upstream-client lifecycle/retry panels. Dashboard
variables **Docker agent** and **Docker service** filter only this section, which keeps
multi-agent installations readable without changing the ordinary vhost panels.

**Several RustProxy servers.** Every query filters by the **Job** and
**RustProxy server** (`instance`) variables, both multi-select with *All*. Totals
sum the selected servers; the **RustProxy servers** row at the top shows a table
with one row per server (version, uptime, request and error rate, active
exchanges, RSS, CPU), scrape targets that are down and per-server request,
error, active, CPU and RSS time series. Scrape each server as its own target
(same job, different `instance`), for example:

```yaml
scrape_configs:
  - job_name: rustproxy
    static_configs:
      - targets: ["proxy-a.example.net:9191", "proxy-b.example.net:9191"]
```

The **Docker hosts and alerts** row (RustProxy 0.37.0+, Docker agent 0.37.0+)
uses `rust_proxy_docker_agent_up`, `rust_proxy_docker_host_*`,
`rust_proxy_docker_container_*` and `rust_proxy_docker_alert`: agents up,
active alerts with a table (agent offline, disk/memory/load thresholds, missing
published service, unhealthy container, invalid labels), host CPU, memory, load
per CPU, disk, network and containers per agent, and the top containers by CPU
and memory.

The **Web Server** row adds header-ready request rates, status-class and
static/PHP/other donut breakdowns, error percentage, response-header latency,
payload byte rates, and downstream compression by codec. **PHP-FPM / FastCGI**
adds request activity, RustProxy PHP permit capacity, and errors grouped by
finite reason. **Per Web Service** shows top service rates, HTTP methods and
selected status codes, while **WWW / PHP correlation** compares PHP load and
Web Server errors with cache activity. Use the **Web service** variable to
filter the new panels by configured Web Service ID. All new panels are
added to the existing dashboard without changing the legacy rows.

The **Traffic analytics and Web Server** row uses the `rust_proxy_traffic_*` families.
The **Traffic vhost** variable filters that row and exposes Web Server request rate,
serving-source rate, top countries, fixed User-Agent families, HTTP methods, status
classes, cache outcomes, capture-state gauges and configured-route traffic. Raw IP addresses, request paths and full User-Agent strings
are intentionally absent from Prometheus labels.

Import the JSON in Grafana and select a Prometheus datasource when prompted. The
dashboard expects a RustProxy version that exports the Web Server metric names
(and also retains the older panels); a scrape interval around 15s is suitable.
Collectors can be disabled in RustProxy settings; panels for disabled collectors
will simply show no series.

Recommended scrape job:

```yaml
scrape_configs:
  - job_name: rustproxy
    scrape_interval: 15s
    metrics_path: /metrics
    static_configs:
      - targets: ['rustproxy-host:9191']
```

When the exporter is protected with a bearer token, configure Prometheus
`authorization.credentials_file`. For a private monitoring VLAN, RustProxy can
instead explicitly allow actual peers from configured trusted CIDRs to scrape
without a token. Forwarded client-IP headers never satisfy that trust check.

## Loki access log dashboard

Import [rustproxy-loki.json](rustproxy-loki.json) in **Grafana → Dashboards → New → Import**
and choose your **Loki datasource**. The ready-made panels show request volume,
requests/s, 4xx/5xx percentages, p95 per Loki stream, bytes, HTTP status and cache
breakdowns, methods, transport, busiest hosts/URIs/upstreams/clients/countries,
upstream errors and original JSON logs. Default range: last hour; refresh 30 s.
The dashboard is separate from the Prometheus overview above.

**Requirements**: Logs need a Loki stream label `job="rustproxy"` (the default
when RustProxy's `logging.loki.labels` is not overridden), and JSON with
standard RustProxy access-log fields or the *Nginx-style JSON* preset. The
query normalizes both `path`/`request_uri`, `method`/`request_method`,
`duration_ms`/`request_time_ms`, `response_bytes`/`bytes_sent`,
`backend`/`upstream` and `client_ip`/`remote_addr`. Keep `status`, `host`,
`cache`, `upstream_error`, `transport` and similar fields in the log output.
If you use an unrelated custom JSON mapping, update the queries accordingly.

The **Instancja RustProxy** dropdown filters the optional indexed Loki
`server_id` label. In each proxy, set a different stable `logging.server_id`
through Settings → Logging → JSON format or in the headless configuration.
If you have not configured it, select *All* to include older streams without
an ID. Other filters (**Host**, **URI**, **Metoda**, **Status**) are textbox
**regular expressions** applied to parsed JSON (default `.*`). These fields
are *not* high-cardinality indexed Loki labels. The dashboard deliberately
has a fixed `job="rustproxy"` selector to keep LogQL valid even with every
filter set to All (`job=~".*"` and `server_id=~".*"` alone would match empty
labels and be rejected by Loki).

The example `examples/headless-logging-loki.json` provides a complete headless
JSON setup with Nginx-style field names and `server_id`, with an address you
should replace to point to your Loki instance. If Loki has multi-tenancy,
set the optional `logging.loki.tenant_id` (for `X-Scope-OrgID`). If it needs a
Bearer token, set `logging.loki.bearer_token_env` to the name of the environment
variable that stores it; never put the token into labels or JSON settings.

**Operational notes**: `p95 (najwolniejszy strumień)` is the highest p95
among matching Loki streams, not a mathematically combined global percentile.
The p50/p95 graphs show per-stream distributions. High-cardinality URI and
client-IP *top 10* queries can be expensive on long time ranges; narrow the
range or filters if Loki reports limits or slow queries. Never add raw paths,
request IDs or IPs as Loki *indexed labels*. Limit access to Grafana because
client IPs and URL paths may contain personal data.

Verification in Grafana Explore, using the same datasource:

```logql
{job="rustproxy"} | json | status >= 500
```

```logql
sum(rate({job="rustproxy"} | json [$__auto]))
```

If results are empty, check Loki labels, the selected datasource, time range,
retained log fields, and the separated Loki sink status under **Settings → Logging**.
