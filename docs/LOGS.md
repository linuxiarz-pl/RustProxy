# Live logs, stored logs and error logging

RustProxy has several independent logging paths. Choose the one matching the question; enabling stored file logging is not required to view recent in-memory requests.

## Live Logs

The administration panel does not fetch `/api/logs` while Live Logs is closed. Opening or docking the Live Logs window starts the bounded live snapshot refresh; closing it stops that polling. Pausing or expanding the history buffer also suspends periodic `/api/logs` reads until live viewing resumes. The main `/api/events` status stream is kept independent by using `logs=false` in the panel.

Use **Logs / Live Logs** in the authenticated panel, or locally:

```bash
rust-proxy --data-dir /var/lib/rustproxy --livelogs
```

The CLI connects to the local administration listener and follows structured request events. It can filter by host, Vhost, backend, route, method, client, protocol, status, cache state and latency; use `filters`, `pause`, `resume`, `detail on` and `quit` in the interactive view. It adapts to a loopback administration HTTPS listener where configured.

For a published Docker application, **Docker vhosts / Live logs** (beside **Open app**) opens this same dialog filtered to the generated Vhost. It includes HTTP traffic for that publication and its aliases. It does **not** display Docker container stdout/stderr; the Docker agent remains inventory-only.

Live viewing is **bounded in memory**. Slow consumers may receive a gap/loss indication and are not allowed to block proxy traffic. Low-level malformed HTTP/TLS/H2/H3 protocol errors can be sent only to persistent sinks rather than appearing in the ordinary live request list. A request ID (`X-Request-ID`) helps correlate an application response with proxy records.

## Stored Logs

The authenticated **Logs / Stored logs** page reads the configured structured JSON/JSONL access logs, optional per-Vhost files and optional error log. These files can remain readable even when their current writer is disabled. The explorer supports paging, dynamic columns, sorting, record expansion/Raw JSON and repeated-value analysis.

How to use it:

- **Source** lists one entry per log, grouped as *Vhosts*, *Redirect hosts*, *404 hosts*, *Other traffic* (`_unmatched`), *Shared access log* and *Error log*. A log includes all its rotations. Since 0.41.3, per-site sources show the current configured domains in parentheses after the site ID (for example `app (app.example.org, www.example.org) / 2 files / 303 KiB`). This includes Docker assignments and currently discovered label publications, redirects and 404 hosts; aliases and wildcard patterns are shown as configured. Sources with no current domain mapping (including deleted sites and shared logs) keep their existing label. The same domain label appears in the Source column; file IDs, rotation selection and scan limits are unchanged. These are current configuration names, not proof of which domain served an older record.
- **File** narrows a log to one file: the current file, `.1`, `.2.gz`, … Rotations are always ordered by their number (newest data first), not by file modification time, so a touched or copied `.10.gz` no longer appears first. Uncompressed rotations (`.1` with logrotate `delaycompress`) are included.
- A log is read **newest first**: the current file may use the whole scan budget, and older rotations are read only while budget remains. The status line shows the range of matching records, which files were read and, if older files were left out, how to browse them (choose the file).
- **Period** (15 minutes … 7 days) filters by record time and stops before rotations that are entirely older. **Status chips** filter 2xx/3xx/4xx/5xx or protocol errors on the server.
- **Search syntax** opens as a panel under the search field (also on phones); tap an example to use it. **← Newer / Older /** page through the results.

### Per-site files and rotation

With **per-Vhost access logs** enabled, every site has its own file in the configured directory:

| File | Traffic |
|---|---|
| `<vhost>.jsonl` | requests handled by a Vhost |
| `<id>.redirect.jsonl` | requests answered by a redirect host (records carry `redirect_host`) |
| `<id>.host404.jsonl` | requests answered by a local 404 host (records carry `local_host`) |
| `_unmatched.jsonl` | requests for hosts that match nothing |

Before 0.41.1 redirect and 404 hosts were logged to `_unmatched.jsonl` (or the shared file). The extra fields are omitted for other records, so existing parsers are unaffected.

RustProxy now notices external rotation: about once per second it checks whether the configured path still names the open file and reopens it after `logrotate` (`create` mode), `mv` or deletion. A standard policy is enough: no `postrotate` signal and no `copytruncate` is needed:

```text
/var/log/rustproxy/*.jsonl /var/log/rustproxy/vhosts/*.jsonl /var/log/rustproxy/error.log /var/log/rustproxy/backends.log {
    daily
    rotate 14
    compress
    delaycompress
    missingok
    notifempty
    create 0600 rustproxy rustproxy
}
```

`delaycompress` keeps the last rotation uncompressed for the second during which RustProxy may still finish a write to it. Earlier versions kept writing into the renamed (and, after compression, deleted) file until a restart, so records written after a rotation could be missing from disk; restart the service once after upgrading if you rotate logs externally.

Search uses a restricted case-insensitive query syntax, for example:

```text
status:>=500 AND path:/api/*
client_ip:192.0.2.* AND status:5xx
method:POST AND !country:Poland
error:"connection reset"
```

Plain words search stored values; quotes allow spaces, `!` negates a clause, `*` matches wildcards and numeric operators work on supported fields. **`OR` is not supported.** Searches and repeated-value statistics are bounded by server scan limits; do not interpret a truncated result as the entire historical archive.

## Error and protocol logs

RustProxy can persist warnings/errors and selected protocol failures separately from access traffic. Set output level, sink and optional retention/rotation under **Settings / Logging** and related error-log controls. Access logs may use the global structured file or per-Vhost locations. Log paths must be writable by the service identity, including when running inside a container/systemd sandbox.

**DNS/DDNS ACL diagnostics:** a failed DNS refresh logs `ACL DDNS resolution failed` with `hostname` and `reason` (timeout, OS resolver failure, empty or invalid A/AAAA answer). The error-file sink records this warning when enabled. Successful DNS refreshes and changes to the resolver inventory are informational events normally found via `journalctl -u rustproxy`, not warning/error records. For both successful and failed lookups, use **ACL profiles / DNS/DDNS ACL resolver status** or authenticated `GET /api/acl/dns-status` to see the last query result, permitted addresses and refresh time. A resolved name with the wrong client IP is an ACL mismatch, not a DNS error; see [Access](ACCESS.md#diagnose-dynamic-dns-access).

## Backend log (`backends.log`, since 0.51.1)

Backend events in the panel (for example `read_error`, `connect_error`, `timeout`, HTTP 5xx) show only the latest failure per backend. To find out **why** they happen, enable the separate backend log under **Settings / Logging / Backend log**. It is off by default and configured independently from the error log:

| Setting | Default | Meaning |
| --- | --- | --- |
| `enabled` | `false` | write backend events to the file |
| `path` | `/var/log/rustproxy/backends.log` | absolute or relative file path, writable by the service account |
| `format` | `json` | `json` (one object per line) or `raw` (`timestamp level backend message key=value…`) |
| `http_5xx` | `true` | also record responses where the backend itself returned HTTP 5xx |
| `active_probe_failures` | `false` | also record every failed active health probe (can be noisy) |

In the API and config the settings live in the `logging` section as an optional `backend_log` object next to `logging` and `error_log`; omitting it in a PUT keeps the current value.

Every record carries `backend`, `origin` and, when the event belongs to a request, `request_id`, `vhost`, `method`, `host` and `path` (without the query string). Error records add `event`/`class` (`read_error`, `connect_error`, `send_timeout`, `timeout`, …), `detail` with the **full error chain** of the underlying cause, `elapsed_ms` and, for body errors, `phase` (`response_body`), `upstream_status`, `request_bytes`, `response_bytes` and `http_version`. Ejections from passive health and changes between healthy/excluded are also written. Values pass through the same secret redaction as the error log.

Example of a mid-response read error:

```json
{"timestamp":"2026-12-19T10:21:07.412Z","level":"WARN","target":"backend","message":"backend error","event":"read_error","class":"read_error","detail":"read_error: error reading a body from connection: Connection reset by peer (os error 104)","elapsed_ms":"3021","phase":"response_body","upstream_status":"200","request_bytes":"0","response_bytes":"1835008","http_version":"HTTP/1.1","backend":"app-1","origin":"http://10.0.0.12:8080","request_id":"…","vhost":"shop","method":"GET","host":"shop.example.com","path":"/media/video.mp4"}
```

How to read the common causes of `read_error`:

- **`Connection reset by peer`** after some bytes: the backend (or a firewall/NAT/load balancer in between) closed the connection mid-response. Check backend worker restarts/OOM kills, its own timeouts and connection limits.
- **`connection closed before message completed`** / incomplete message: the backend promised a `Content-Length` or chunked body and ended early. Typical for crashed workers, PHP-FPM/uWSGI `max_execution_time`, or proxies with short idle timeouts.
- **`response_bytes` = 0 with a low `elapsed_ms`**: the reused keep-alive connection had already been closed by the backend. Shorten the pooled idle timeout below the backend keep-alive timeout.
- **Long `elapsed_ms` close to a configured limit**: a timeout on the backend side or between; compare with backend/upstream timeouts.
- **Uploads broken off by the client** are not backend errors since 0.54.0: they do not appear here, do not raise the error count and do not affect passive health. The access log shows them with `"outcome":"cancelled"` (or `body_error` when the client sent an invalid body); details are in the application log at debug level (`client request body failed`). Older versions wrote them as `send_error` with `phase` = `request_body`.

Correlate the `request_id` with **Logs / Stored Logs** and with the backend's own logs at the same timestamp. The default installer logrotate policy (`/var/log/rustproxy/*.log`) already covers `backends.log`; with your own policy, add the file as shown above. Restart the service once after upgrading to 0.51.1 so the backend log writer is started.

### Disk use on a busy server

`install.sh` and `update.sh` write `/etc/logrotate.d/rustproxy`: rotation once a day or at 500 MB, compressed, 60 files for each log. That is 60 days of a normal site and about two weeks of a site that writes 2 GB a day (roughly 6 GB on disk). The size limit is only checked when logrotate runs, which is once a day on most systems. On a server that writes more than 500 MB a day, run it every hour. Rules of other programs with `daily` or `weekly` keep their schedule:

```bash
sudo mkdir -p /etc/systemd/system/logrotate.timer.d
printf '[Timer]\nOnCalendar=\nOnCalendar=hourly\nRandomizedDelaySec=0\nAccuracySec=1m\n' |
  sudo tee /etc/systemd/system/logrotate.timer.d/hourly.conf
sudo systemctl daemon-reload && sudo systemctl restart logrotate.timer
```

The installed Linux deployment may configure `logrotate` for durable logs; check the installed policy rather than assuming all platforms rotate automatically. Logging is bounded/asynchronous where practical, and some records can be dropped under saturation; inspect sink drop/error counters in monitoring.

## External access-log sinks and instance IDs

**Settings / Logging** (or `logging` in a headless JSON file) controls the
asynchronous JSONL file, raw TCP Logstash and Loki HTTP push sinks. Each can use
its own optional JSON mapping (`logging.file.format`, `logging.logstash.format`,
`logging.loki.format`); if omitted, it inherits the shared `logging.format`.
Enabling one does not require the others.
A dedicated bounded Loki queue batches up to 64 events / 128 KiB and flushes
after roughly 500 ms. Failed 429/5xx/network sends are retried once; counters
show delivered, failed and dropped **entries**, not HTTP request counts.
The Logging page reports separate File/Logstash and Loki sink counters and
Loki's last error (when present). Sending POST to `/loki/api/v1/push` is
expected; GET/HEAD checks can legitimately return HTTP 405.

For several RustProxy instances sending to the same Loki:

```json
{
  "logging": {
    "server_id": "edge-waw-01",
    "loki": {
      "enabled": true,
      "url": "http://127.0.0.1:3100/loki/api/v1/push",
      "labels": { "job": "rustproxy" }
    }
  }
}
```

This is a config fragment; include it in a complete configuration. The
optional `logging.server_id` gets inserted into the emitted log JSON as
`"server_id": "edge-waw-01"`, regardless of the selected JSON format, and
also into Loki's indexed stream labels under `server_id` for efficient
per-instance filtering. Leave it absent or null to retain the old format.
Use a stable value for each instance, not a random ID per request. Do not
promote client IP, URI, user agent or request ID to indexed Loki labels;
these values have excessive cardinality. The Loki `tenant_id` setting is a
separate optional `X-Scope-OrgID` header, unrelated to `server_id`.

In headless deployments, the shared JSON field map and per-output overrides
are configurable by editing `--config` and reloading the service. In the panel,
open **Settings / Logging / Format**. The four format cards show whether
JSONL, Logstash and Loki inherit the shared format or have their own override,
including the selected preset and mapped/static field counts. Click a card to
edit that format. The same format status is shown on each enabled or disabled
output card in **Settings / Logging / Outputs**; click it to jump directly to
that output's format. Switching cards does not save changes; use **Save** for
the entire Logging configuration. Enable **Override shared format for this
output** to configure an independent format. An empty override (`"format": {}`) emits native JSON, whereas a
missing or null override inherits the shared mapping. `server_id` and required
protocol-error diagnostic fields are still included with custom mappings.
The Stored Logs explorer uses the file output's active mapping. Existing files
with older mappings are not rewritten; changing the mapping may affect how
historical rotated entries are normalized and filtered. See the [Loki-only
example](../examples/headless-logging-loki.json), the [Loki + Logstash
example](../examples/headless-logging-loki-logstash.json), the [headless
guide](HEADLESS.md#logging-and-json-format-in-headless-mode) and the
[Grafana Loki dashboard](../grafana/README.md#loki-access-log-dashboard).

## Privacy and investigation

Logs can contain client IPs, URLs, application hostnames and timing metadata. Limit access and retention. RustProxy masks selected known credential fields, but avoid deliberately logging secrets or personal data in query parameters and custom headers. The administration API and stored-log search remain behind authentication.

For common symptoms:

- **502/503/504:** correlate request ID, Vhost and backend health with upstream timeout/connect/TLS errors.
- **403/405/429:** inspect ACL, method rule, country or rate limiting.
- **Unexpected cache result:** inspect optional `X-Cache` diagnostics and Cache dashboard alongside request logs.
- **Files empty:** enable the correct sink and check permissions, path and rotation state. If only old rotations hold data (e.g. the newest records are in `.10.gz` and the current file stays empty), the service was running a version older than 0.41.1 during a rotation; restart it once.
- **Protocol failures missing from Live Logs:** inspect configured persistent error/protocol logs instead.

Also see [Monitoring](MONITORING.md) and [Troubleshooting](TROUBLESHOOTING.md).
