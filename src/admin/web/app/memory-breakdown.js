// Memory breakdown card (memory_breakdown): splits process RSS into cache data,
// cache bookkeeping, cache buffers, allocator-held free memory, file-backed pages
// and the rest of the process, and tracks the "outside cache" share over time so
// a steady climb (a leak) is distinguishable from flat overhead.
window.rustProxyMemoryBreakdown = (() => {
    const $ = id => document.getElementById(id);
    const segments = ["cache-data", "cache-meta", "transient", "alloc-free", "files", "rest"];
    const MIN_TREND_MS = 10 * 60 * 1000;
    let samples = [];
    const num = value => value == null || value === "" ? null : (Number.isFinite(Number(value)) ? Number(value) : null);
    const limit = () => window.rustProxyOverviewSamples?.getLimit?.() ?? 600;

    function compute(status) {
        const live = status.live_system || {}, system = status.system || {}, cache = status.cache || {};
        const rss = num(live.process_rss_bytes) ?? num(system.process_rss_bytes);
        if (rss == null || rss <= 0) return null;
        const allocated = num(cache.hot_allocated_bytes) ?? num(cache.resident_bytes) ?? 0;
        const logical = Math.min(num(cache.hot_logical_bytes) ?? allocated, allocated);
        const transient = num(cache.transient_bytes) ?? 0;
        const fileBacked = (num(system.process_rss_file_bytes) ?? 0) + (num(system.process_rss_shmem_bytes) ?? 0);
        const allocator = status.memory_allocator || null;
        let free = allocator ? (num(allocator.free_bytes) ?? 0) : 0;
        const values = { "cache-data": logical, "cache-meta": allocated - logical, transient, "alloc-free": free, files: fileBacked };
        let rest = rss - Object.values(values).reduce((sum, value) => sum + value, 0);
        // Allocator free memory may already be released to the kernel (malloc_trim),
        // so it is the first share to shrink when the parts exceed the measured RSS.
        if (rest < 0) { const cut = Math.min(free, -rest); free -= cut; values["alloc-free"] = free; rest += cut; }
        values.rest = Math.max(0, rest);
        return {
            rss, values, allocator, allocated, logical,
            entries: num(cache.entries),
            outside: Math.max(0, rss - allocated - transient)
        };
    }

    function slopePerHour(points) {
        if (points.length < 3) return null;
        const t0 = points[0].t, n = points.length;
        let sx = 0, sy = 0, sxx = 0, sxy = 0;
        for (const p of points) { const x = (p.t - t0) / 3600000; sx += x; sy += p.v; sxx += x * x; sxy += x * p.v; }
        const den = n * sxx - sx * sx;
        return den > 0 ? (n * sxy - sx * sy) / den : null;
    }

    function setText(id, text) { const node = $(id); if (node) node.textContent = text; }

    function render(status, appendSample = true) {
        const card = document.querySelector('[data-dashboard-widget="memory_breakdown"]');
        if (!card || !$("mb-bar")) return;
        const lang = typeof locale === "function" ? locale() : undefined;
        const fmtBytes = value => value == null || !Number.isFinite(value) ? "-" : bytes(Math.max(0, value));
        const percent = value => Number.isFinite(value) ? `${(value * 100).toLocaleString(lang, { maximumFractionDigits: 1 })}%` : "-";
        const tr = key => (typeof t === "function" ? t(key) : key);
        const data = compute(status);
        if (!data) {
            setText("mb-rss", "-");
            return;
        }
        setText("mb-rss", `RSS ${fmtBytes(data.rss)}`);
        const bar = $("mb-bar").children;
        segments.forEach((key, index) => {
            const value = data.values[key], share = value / data.rss;
            bar[index].style.width = `${Math.max(0, share * 100)}%`;
            bar[index].title = `${tr(rowKey(key))}: ${fmtBytes(value)} (${percent(share)})`;
            setText(`mb-${key}-value`, fmtBytes(value));
            setText(`mb-${key}-share`, percent(share));
            const row = card.querySelector(`[data-mb-row="${key}"]`);
            if (row) row.hidden = key === "alloc-free" && !data.allocator;
        });
        setText("mb-ratio", data.allocated > 0 ? `${(data.rss / data.allocated).toFixed(2)}×` : "-");
        setText("mb-per-object", data.entries > 0 ? fmtBytes((data.allocated - data.logical) / data.entries) : "-");
        setText("mb-objects", data.entries == null ? "-" : data.entries.toLocaleString(lang));

        const allocator = data.allocator, heap = num(allocator?.heap_bytes);
        $("mb-allocator").hidden = !allocator;
        $("mb-allocator-unavailable").hidden = !!allocator;
        setText("mb-fragmentation", allocator && heap > 0 ? percent(num(allocator.free_bytes) / heap) : "-");
        if (allocator) {
            setText("mb-heap", fmtBytes(heap));
            setText("mb-in-use", fmtBytes(num(allocator.in_use_bytes)));
            setText("mb-free", `${fmtBytes(num(allocator.free_bytes))}${heap > 0 ? ` · ${percent(num(allocator.free_bytes) / heap)}` : ""}`);
            setText("mb-mmap", `${fmtBytes(num(allocator.mmap_bytes))} · ${num(allocator.mmap_blocks) ?? 0}`);
        }

        if (appendSample) {
            samples.push({ t: Date.now(), v: data.outside });
            samples = samples.slice(-limit());
        }
        const values = samples.map(sample => sample.v);
        const peak = Math.max(1, ...values) * 1.1;
        const width = 300, height = 60, pad = 5;
        const points = values.length < 2 ? "0,55 300,55" : values.map((value, index) =>
            `${index * width / (values.length - 1)},${height - pad - value / peak * (height - pad * 2)}`).join(" ");
        $("mb-outside-sparkline").setAttribute("points", points);
        window.rustProxyChartScale?.axes?.("mb-outside-sparkline", peak, "bytes", values.length, { top: 5 / 60, bottom: 55 / 60 });
        setText("mb-outside-value", fmtBytes(data.outside));

        const badge = $("mb-trend-badge");
        const span = samples.length ? samples.at(-1).t - samples[0].t : 0;
        const slope = span >= MIN_TREND_MS ? slopePerHour(samples) : null;
        let state = "collecting";
        if (slope != null) {
            // Rising faster than 2% of the current outside-cache size per hour (and at least 4 MiB/h).
            const threshold = Math.max(4 * 1048576, data.outside * 0.02);
            state = slope > threshold ? "rising" : slope < -threshold ? "falling" : "stable";
        }
        badge.dataset.state = state;
        badge.textContent = tr({ collecting: "memoryTrendCollecting", rising: "memoryTrendRising", falling: "memoryTrendFalling", stable: "memoryTrendStable" }[state]);
        const minutes = Math.round(span / 60000);
        setText("mb-trend-rate", slope == null
            ? `${minutes} / ${MIN_TREND_MS / 60000} min`
            : `${slope >= 0 ? "+" : "−"}${fmtBytes(Math.abs(slope))}/h · ${minutes} min`);
    }

    function rowKey(key) {
        return { "cache-data": "memoryCacheData", "cache-meta": "memoryCacheMeta", transient: "memoryTransient",
            "alloc-free": "memoryAllocatorFree", files: "memoryFiles", rest: "memoryRest" }[key];
    }

    window.rustProxyOverviewSamples?.onChange?.(() => { samples = samples.slice(-limit()); });
    return { render, compute };
})();
