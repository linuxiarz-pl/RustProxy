// Storage inspection is control-plane only: poll while the Local metrics tab is
// open, never in the request pipeline or while other settings tabs are visible.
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
        // Do not label 5 minutes of data as a full 1h/24h change. Allow one
        // 5-minute storage sampling interval plus minor scheduling jitter.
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
    function render(data) {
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
        node("updated").textContent = `${t("localMetricsStorageUpdated")}: ${formatDateParts(new Date(), false, false)}`;
    }
    const refresh = () => window.rustProxyRefresh?.manual?.("local-metrics-storage");
    document.getElementById("local-metrics-storage-refresh")?.addEventListener("click", () => { void refresh(); });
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
    return { render, refresh };
})();
