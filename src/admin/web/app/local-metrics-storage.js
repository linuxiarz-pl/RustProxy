window.rustProxyLocalMetricsStorage = (() => {
    const ids = {
        total: "local-metrics-storage-total",
        path: "local-metrics-database-path",
        database: "local-metrics-database-size",
        wal: "local-metrics-wal-size",
        shm: "local-metrics-shm-size",
        hour: "local-metrics-growth-1h",
        day: "local-metrics-growth-24h",
        line: "local-metrics-storage-line",
        placeholder: "local-metrics-chart-placeholder",
        updated: "local-metrics-storage-updated",
        forecast: "local-metrics-storage-forecast",
        forecastDetail: "local-metrics-storage-forecast-detail",
    };
    const node = key => document.getElementById(ids[key]);
    const size = n => typeof bytes === "function" ? bytes(n) : `${n} B`;
    const formatDelta = n => n == null ? "—" : `${n > 0 ? "+" : n < 0 ? "−" : ""}${size(Math.abs(n))}`;
    const samplesFrom = items => (Array.isArray(items) ? items : [])
        .map(row => ({ at: Number(row.at), bytes: Number(row.bytes) }))
        .filter(row => Number.isSafeInteger(row.at) && Number.isSafeInteger(row.bytes) && row.bytes >= 0)
        .sort((a, b) => a.at - b.at);
    function growth(samples, total, now, duration) {
        const cutoff = now - duration;
        let baseline = null, offset = Infinity;
        for (const point of samples) {
            const distance = Math.abs(point.at - cutoff);
            if (distance < offset) { baseline = point; offset = distance; }
        }
        if (!baseline || offset > 360) return null;
        return total - baseline.bytes;
    }
    function draw(samples, total, now) {
        const values = samples.filter(point => point.at >= now - 86400 && point.at <= now);
        values.push({ at: now, bytes: total });
        const chart = node("line"), empty = node("placeholder");
        if (values.length < 2 || values.at(-1).at - values[0].at < 30) {
            chart?.setAttribute("points", "");
            if (empty) empty.hidden = false;
            return;
        }
        const min = Math.min(...values.map(point => point.bytes));
        const max = Math.max(...values.map(point => point.bytes));
        const spread = Math.max(4096, max - min);
        const start = now - 86400;
        const path = values.map(point => {
            const x = ((point.at - start) / 86400 * 500).toFixed(2);
            const y = (82 - (point.bytes - min) / spread * 72).toFixed(2);
            return `${x},${y}`;
        }).join(" ");
        chart?.setAttribute("points", path);
        if (empty) empty.hidden = true;
    }
    let cached = null;
    function forecast(data) {
        const target = node("forecast"), detail = node("forecastDetail");
        if (!target || !detail) return;
        const hours = typeof localMetricsRetentionHours === "function" ? localMetricsRetentionHours() : Number(document.getElementById("local-metrics-retention")?.value);
        const enabled = envelope?.config?.local_metrics?.enabled === true;
        const note = (key, fallback) => typeof t === "function" ? t(key) : fallback;
        target.textContent = "—";
        if (!enabled) { detail.textContent = note("localMetricsForecastDisabled", "Enable history collection to estimate database growth."); return; }
        if (!Number.isInteger(hours) || hours < 1 || hours > 8760) {
            detail.textContent = note("localMetricsRetentionInvalid", "Select a retention period from 1 hour to 365 days."); return;
        }
        const now = Math.floor(Date.now() / 1000);
        const total = Number(data?.total_bytes), oldest = Number(data?.oldest_sample_at);
        const points = samplesFrom(data?.samples).filter(item => item.at >= now - 86400 && item.at <= now);
        if (!Number.isSafeInteger(total) || total < 0 || !Number.isSafeInteger(oldest) || oldest <= 0 || oldest > now) {
            detail.textContent = note("localMetricsForecastWaiting", "Needs at least 15 minutes of growth measurements."); return;
        }

        const observedHours = (now - oldest) / 3600;
        if (observedHours > hours + 1 / 12) {
            const sidecars = Number(data?.wal_bytes) + Number(data?.shm_bytes);
            if (!Number.isSafeInteger(sidecars) || sidecars < 0 || sidecars > total) return;
            const estimate = sidecars + (total - sidecars) * hours / observedHours;
            target.textContent = `≈ ${size(Math.round(estimate))}`;
            detail.textContent = note("localMetricsForecastShorter", "Scaled from stored history age; cleanup, compaction and WAL affect the actual size.");
            return;
        }
        if (observedHours >= hours - 1 / 12) {
            target.textContent = `≈ ${size(total)}`;
            detail.textContent = note("localMetricsForecastSteady", "Retention window already filled; size may still fluctuate with WAL and vacuum.");
            return;
        }

        if (points.length < 3 || points.at(-1).at - points[0].at < 900 || now - points.at(-1).at > 900) {
            detail.textContent = note("localMetricsForecastWaiting", "Needs at least 15 minutes of growth measurements."); return;
        }
        const first = points[0], last = points.at(-1);
        const perSecond = (last.bytes - first.bytes) / (last.at - first.at);
        if (!Number.isFinite(perSecond) || perSecond < 0) {
            detail.textContent = note("localMetricsForecastUnstable", "Disk use is shrinking or fluctuating; growth cannot be projected reliably."); return;
        }
        const remaining = Math.max(0, hours - observedHours) * 3600;
        const estimate = total + perSecond * remaining;
        if (!Number.isFinite(estimate) || estimate > Number.MAX_SAFE_INTEGER) return;
        target.textContent = `≈ ${size(Math.round(estimate))}`;
        detail.textContent = note("localMetricsForecastRate", "Based on {growth} / day over {hours} h; approximate, WAL and compaction may change it.")
            .replace("{growth}", size(Math.round(perSecond * 86400)))
            .replace("{hours}", String(Math.round((last.at - first.at) / 3600 * 10) / 10));
    }
    function render(data) {
        cached = data;
        const total = Number(data?.total_bytes), database = Number(data?.database_bytes),
            wal = Number(data?.wal_bytes), shm = Number(data?.shm_bytes);
        if (![total, database, wal, shm].every(n => Number.isSafeInteger(n) && n >= 0))
            throw new Error("invalid disk usage response");
        if (typeof data?.database_path !== "string" || !data.database_path.trim())
            throw new Error("invalid database path");
        node("path").textContent = data.database_path;
        node("total").textContent = size(total);
        node("database").textContent = size(database);
        node("wal").textContent = size(wal);
        node("shm").textContent = size(shm);
        const now = Math.floor(Date.now() / 1000);
        const samples = samplesFrom(data.samples).filter(point => point.at >= now - 86400 && point.at <= now);
        for (const [key, duration] of [["hour", 3600], ["day", 86400]]) {
            const delta = growth(samples, total, now, duration);
            node(key).textContent = formatDelta(delta);
            node(key).dataset.trend = delta > 0 ? "up" : delta < 0 ? "down" : "flat";
        }
        draw(samples, total, now);
        forecast(data);
        node("updated").textContent = `${t("localMetricsStorageUpdated")}: ${formatDateParts(new Date(), false, false)}`;
    }
    const refresh = () => window.rustProxyRefresh?.manual?.("local-metrics-storage");
    document.getElementById("local-metrics-storage-refresh")?.addEventListener("click", () => { void refresh(); });
    for (const id of ["local-metrics-retention", "local-metrics-retention-unit"]) document.getElementById(id)?.addEventListener("input", () => { if (cached) forecast(cached); });
    window.rustProxyRefresh?.register?.("local-metrics-storage", {
        interval: () => 30,
        active: () => currentPanel === "settings" && window.rustProxySettings?.current?.() === "local-metrics",
        run: async ({ signal, isCurrent }) => {
            const data = await api("/api/metrics/local/storage", { signal });
            if (isCurrent()) render(data);
        },
        onError: error => {
            const updated = node("updated");
            if (updated) updated.textContent = t("localMetricsStorageError");
            if (error?.status !== 401) console.warn("Local metrics storage inspection failed:", error);
        },
    });
    return { render, refresh, forecast: () => { if (cached) forecast(cached); } };
})();
