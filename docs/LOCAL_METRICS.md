# Local Overview metrics history (0.44.0)

**Settings → Local metrics** adds optional persistent history for the main **Overview** dashboard. It is **disabled by default**. With storage off, the existing browser-only 60/120/300/600-sample picker and live charts remain unchanged. The feature is unrelated to the Prometheus exporter, traffic analytics and request logging.

## Enable and configure

1. Open **Settings → Local metrics**, enable **Local metrics history** and choose the retention in hours: **1–720** (default **24 hours**, maximum **30 days**).
2. Select **Automatic** downsampling (default), or **Manual** and a preferred history interval from **1 second to 24 hours**.
3. Save. The collector starts without restarting RustProxy. On **Overview**, the history range picker extends to the configured retention. The compact **Auto / Manual** button temporarily overrides the history resolution *only in the current dashboard view* (it does not change saved settings). The interval selector appears only in manual mode.

Manual downsampling is a *minimum* preferred spacing, not a way to request an unlimited number of samples. To keep the interface responsive, the server selects at least `ceil(requested_window_seconds / 600)` seconds between returned points, rounded up to a supported step; at most **600 historical points** are returned. The **live data stream continues at the configured dashboard refresh rate**. The browser periodically reloads disk history so that live high-resolution data never permanently pushes the older portion off the chart.

## Disk usage and growth in Settings

The **Disk usage** card shows the absolute runtime path to the `metrics.sqlite3` file (read from the configured data directory, even when the file has not yet been created) and its current on-disk size **plus its `-wal` and `-shm` sidecar files**, with the three components separately. The Settings tab refreshes this reading every 30 seconds when active and offers a manual Refresh button. Other tabs and proxy request handlers do not poll storage.

While collection is enabled, the existing background database writer also records **one combined disk-size measurement every 5 minutes** in a small `storage_usage` table inside the metrics database. This creates a persistent **24-hour size chart** and **signed changes over the last hour and 24 hours**, shown only when the corresponding time-window baseline exists (within one sampling interval plus jitter). The chart/deltas initially show a placeholder until enough samples exist. SQLite WAL checkpoints and incremental vacuum can **reduce** the observed size; a negative change means space was reclaimed, not necessarily that monitoring was disabled. The chart reflects actual file sizes, not logical uncompressed sample volume. Disabling collection preserves both the database and recorded disk measurements; the historical trend stops updating until collection resumes.

The authenticated **`GET /api/metrics/local/storage`** returns `database_path` (absolute file path), `database_bytes`, `wal_bytes`, `shm_bytes`, `total_bytes`, `sample_interval_seconds: 300` and at most **512** records in `samples: [{at,bytes}]` (oldest first). It works even when collection is disabled so that leftover disk usage remains visible. It requires an administrator session; general API Bearer tokens cannot access it. A missing configured data directory returns **503**. Metadata reads and limited SQLite history selects happen only on demand from the control plane.

## Storage and resource isolation

By default, the database location is **`/var/lib/rustproxy/metrics.sqlite3`**, directly beside `config.sqlite3` in the persistent data directory. With a custom `--data-dir` or `RUST_PROXY_DATA_DIR`, the location is the configured data directory followed by `/metrics.sqlite3`; the panel reports the absolute path for the running instance. The collector creates a new database at that location when first enabled; it does not search for or relocate databases from other directories. SQLite may also create `-wal`/`-shm` sidecars during operation. This is a separate **binary SQLite WAL database**, independent of the authoritative configuration database, log files and backup file format. Each sample stores only the main dashboard's chart-counter/gauge snapshot, compressed with **Zstandard level 1**. Request headers, bodies, access logs, backend addresses, probe error details and administrator credentials are not recorded. Agent diagnostic metadata is limited to the information needed by the Overview widgets.

- A dedicated background sampler runs once a second when enabled; **proxy request handlers never perform metrics-database I/O**. A bounded **32-entry channel** uses nonblocking sends. If the writer is overwhelmed, samples can be dropped rather than delaying proxy traffic.
- The writer batches up to **8 samples** or flushes at least every **5 seconds**, using a single SQLite connection. Compression and historical decompression use blocking worker threads, not the async proxy reactor. Disk-size samples share this writer and use filesystem metadata, not full table scans.
- **Automatic retention and compaction** run every **60 seconds** and on activation: keep approximately **1 s resolution for 15 minutes**, **10 s for six hours**, **1 min for three days**, and **5 min thereafter** until the retention cutoff. Incremental SQLite vacuum reclaims free pages over time.
- History reads are on demand via authenticated **`GET /api/metrics/local/history?seconds=86400&step=0`**. The endpoint returns `{seconds, step_seconds, retention_hours, samples:[{at,status}]}`. `at` is a Unix timestamp in seconds; results are oldest first. `step=0` forces automatic selection; an omitted step uses the saved setting. Values outside 60 seconds–retention, or unsupported intervals, are rejected. A disabled feature returns HTTP **409**. Ordinary external API tokens cannot read this endpoint.

Changing settings applies immediately, and shortening retention is enforced on the next maintenance pass. Disabling collection **does not delete the database**; previously saved records are pruned on the next activation. To permanently discard collected metrics, stop RustProxy, disable the feature, then remove the absolute database path shown by the panel and its WAL/SHM sidecars. Do not remove active database files during runtime.

## Diagnostics and limits

- If history shows no points immediately after activation, allow the writer's first batch/5-second flush. The current live dashboard still works.
- If the configured data directory is unwritable, collection retries opening storage every 60 seconds, reports a warning and leaves the proxy operational. History reads may return 503. Check filesystem permissions and free space.
- The snapshot limit is **512 KiB uncompressed**; oversized snapshots are skipped to keep memory/CPU bounded. The binary database does not guarantee a precise disk size and the chart history is monitoring data, not a durable audit record.
- SQLite WAL supports live readers; retention uses an incremental vacuum rather than frequent full database rewrites. Long-term storage size depends on the number of enabled modules, backend pools and saved snapshot entropy.
- **Performance has not been benchmarked** as part of this source-only update. Validate end-to-end throughput, slow-disk and restart scenarios before production rollout.

See [Dashboard](DASHBOARD.md) for Overview charts and [Monitoring](MONITORING.md) for Prometheus and JSON telemetry.
