window.rustProxyMetricsSeries = (() => {
    "use strict";
    const byId = id => document.getElementById(id);
    const help = () => window.rustProxyMetricsHistory.helpers;
    const tr = (key, fallback) => help().tr(key, fallback);
    const finite = value => typeof value === "number" && Number.isFinite(value) ? value : null;
    const maxPaths = 128, maxSelected = 64, maxQueryChars = 6000;
    const storageKey = "rustproxy.metricsSeries";
    const state = { node: null, selected: [], selectedOpen: true, hidden: {}, open: new Set(), search: "", focus: null, view: null, views: null };
    const linkParameter = (() => {
        if (typeof location === "undefined" || location.pathname !== "/metrics-history") return null;
        const value = new URLSearchParams(location.search).get("v") || "";
        return /^[a-hjkmnp-z2-9]{8}$/.test(value) ? value : null;
    })();
    let pendingLink = linkParameter;
    function normalizeCharts(list) {
        const numbers = new Map();
        for (const item of list) {
            const key = Number.isInteger(item.chart) && item.chart >= 1 && item.chart <= maxSelected ? item.chart : Symbol();
            if (!numbers.has(key)) numbers.set(key, numbers.size + 1);
            item.chart = numbers.get(key);
        }
        return list;
    }
    const chartCount = () => state.selected.reduce((max, item) => Math.max(max, item.chart), 0);
    try {
        const saved = JSON.parse(localStorage.getItem(storageKey) || "{}");
        if (typeof saved.node === "string") state.node = saved.node;
        if (Array.isArray(saved.selected)) state.selected = saved.selected
            .filter(item => typeof item?.path === "string" && item.path.startsWith("/")).slice(0, maxSelected)
            .map(item => ({ path: item.path, rate: item.rate === true, chart: item.chart }));
        normalizeCharts(state.selected);
        if (typeof saved.view === "string") state.view = saved.view;
        if (saved.selectedOpen === false) state.selectedOpen = false;
        if (saved.hidden && typeof saved.hidden === "object") for (const [key, value] of Object.entries(saved.hidden)) if (Array.isArray(value)) state.hidden[key] = value.filter(item => typeof item === "string");
    } catch { }
    const save = () => {
        try { localStorage.setItem(storageKey, JSON.stringify({ node: state.node, selected: state.selected, selectedOpen: state.selectedOpen, hidden: state.hidden, view: state.view })); } catch { }
    };
    const segment = value => value.replace(/~/g, "~0").replace(/\//g, "~1");
    const unescape = value => value.replace(/^~2/, "").replace(/~1/g, "/").replace(/~0/g, "~");
    const catalogCache = { seconds: null, at: 0, data: null };
    async function catalog(seconds, signal) {
        if (catalogCache.data && catalogCache.seconds === seconds && Date.now() - catalogCache.at < 60000) return catalogCache.data;
        const data = await api(`/api/metrics/local/catalog?seconds=${seconds}`, { signal });
        Object.assign(catalogCache, { seconds, at: Date.now(), data });
        return data;
    }
    async function loadRows(paths, seconds, signal, step = 0, until = null) {
        const chunks = [];
        // Bound both path count and encoded URL length, since object names may be long.
        for (let index = 0; index < paths.length;) {
            const offset = index, chunk = [];
            while (index < paths.length && chunk.length < maxPaths) {
                const candidate = [...chunk, paths[index]];
                if (chunk.length && encodeURIComponent(JSON.stringify(candidate)).length > maxQueryChars) break;
                chunk.push(paths[index++]);
            }
            chunks.push({ paths: chunk, offset });
        }
        const results = await Promise.all(chunks.map(({ paths: chunk }) => {
            const query = new URLSearchParams({ paths: JSON.stringify(chunk), seconds: String(Math.max(60, Math.round(seconds))), step: String(step) });
            if (until !== null) query.set("until", String(until));
            return api(`/api/metrics/local/series?${query}`, { signal });
        }));
        const merged = new Map();
        results.forEach((result, chunkIndex) => {
            const offset = chunks[chunkIndex].offset;
            for (const row of result.rows || []) {
                const target = merged.get(row[0]) || new Array(paths.length + 1).fill(null);
                target[0] = row[0];
                row.slice(1).forEach((value, index) => { target[offset + index + 1] = value; });
                merged.set(row[0], target);
            }
        });
        return { step: Number(results[0]?.step_seconds) || step || 60, paths, rows: [...merged.values()].sort((a, b) => a[0] - b[0]) };
    }
    const statIndex = { min: 0, avg: 1, max: 2, last: 3 };
    const newSelector = () => ({ stat: "avg", touched: false });
    function withStat(list, stat, run) {
        const selector = list?.selector;
        if (!selector) return run();
        const before = selector.stat; selector.stat = stat;
        try { return run(); } finally { selector.stat = before; }
    }
    function points(data, shift = 0, selector = newSelector()) {
        const index = new Map(data.paths.map((path, i) => [path, i + 1]));
        const spacing = data.rows.slice(1).map((row, i) => row[0] - data.rows[i][0]).sort((a, b) => a - b);
        const limit = 3 * Math.max(data.step, spacing[Math.floor(spacing.length / 2)] || 0);
        let previous = null;
        return data.rows.map(row => {
            const before = previous; previous = row;
            const elapsed = before ? row[0] - before[0] : 0;
            const raw = path => {
                const i = index.get(path);
                if (!i) return null;
                const cell = row[i];
                if (!Array.isArray(cell)) return finite(cell);
                selector.touched = true;
                return finite(cell[statIndex[selector.stat]]);
            };
            const inc = path => {
                const i = index.get(path);
                if (!before || elapsed <= 0 || !i) return null;
                const a = finite(before[i]), b = finite(row[i]);
                return a === null || b === null ? null : b >= a ? b - a : b;
            };
            return { at: row[0] + shift, elapsed, gap: elapsed > limit, raw, inc,
                rate: path => { const value = inc(path); return value === null || elapsed > limit ? null : value / elapsed; } };
        });
    }
    async function fetchData(paths, start, end, context, signal, step = 0, until = null) {
        const main = await loadRows(paths, end - start, signal, step, until);
        const selector = newSelector();
        let previous = null;
        if (context.comparePrevious) {
            const before = await loadRows(paths, end - start + main.step, signal, main.step, end - context.range);
            previous = points(before, context.range, selector).filter(point => point.at >= start);
            previous.selector = selector;
        }
        const current = points(main, 0, selector).filter(point => point.at >= start);
        current.selector = selector;
        return { step: main.step, points: current, previous, selector };
    }
    const label = value => Array.isArray(value) ? tr(...value) : value;
    function chartsFrom(groups, data) {
        const lookup = new Map((data.previous || []).map(point => [Math.floor(point.at / data.step), point]));
        return groups.map(group => ({ title: label(group.title), plots: group.charts.map(chart => {
            const title = label(chart.title);
            const names = chart.values.map(([name]) => label(name));
            const ghost = data.previous && chart.values.length && !chart.noGhost;
            const series = chart.values.map(([, pick]) => statSeries(data, data.points, pick));
            const ghostSeries = ghost ? statSeries(data, data.points, point => { const other = lookup.get(Math.floor(point.at / data.step)); return other ? chart.values[0][1](other) : null; }) : null;
            const rows = [];
            let last = null;
            for (const [position, point] of data.points.entries()) {
                const values = series.map(column => column[position]);
                if (ghost) values.push(ghostSeries[position]);
                if (last !== null && point.gap) rows.push({ at: last + data.step, values: values.map(() => null) });
                rows.push({ at: point.at, values });
                last = point.at;
            }
            if (ghost) names.push(`${names[0]} / ${tr("metricsHistoryPrevious", "previous period")}`);
            return { title, fallback: title, kind: chart.kind, names, rows, colors: chart.colors, kinds: chart.kinds, dashed: ghost ? [names.length - 1] : [] };
        }) }));
    }
    function statSeries(data, list, pick) {
        const selector = data.selector;
        if (!selector) return list.map(point => finite(pick(point)));
        selector.touched = false;
        const mean = withStat(list, "avg", () => list.map(point => finite(pick(point))));
        if (!selector.touched) return mean;
        const high = withStat(list, "max", () => list.map(point => finite(pick(point))));
        const low = withStat(list, "min", () => list.map(point => finite(pick(point))));
        return mean.map((value, index) => value === null && high[index] === null ? null : { avg: value, max: high[index], min: low[index] });
    }
    function sum(points, pick) {
        if (!points) return null;
        let total = 0, seen = false;
        for (const point of points) { const value = pick(point); if (value !== null) { total += value; seen = true; } }
        return seen ? total : null;
    }
    function peak(points, pick) {
        if (!points) return null;
        const values = withStat(points, "max", () => points.map(pick)).filter(value => value !== null);
        return values.length ? Math.max(...values) : null;
    }
    function average(points, pick) {
        if (!points) return null;
        const values = withStat(points, "avg", () => points.map(pick)).filter(value => value !== null);
        return values.length ? values.reduce((a, b) => a + b, 0) / values.length : null;
    }
    const lastValue = (points, pick) => { for (let i = (points?.length || 0) - 1; i >= 0; i--) { const value = pick(points[i]); if (value !== null) return value; } return null; };
    const ratio = (a, b) => a === null || b === null || b <= 0 ? null : a / b * 100;
    const minus = (a, b) => a === null || b === null ? null : Math.max(0, a - b);
    const ms = value => value === null ? "-" : `${fmt(value, value < 10 ? 2 : 1)} ms`;

    const totalOf = (points, path) => sum(points, p => p.inc(path));
    const perSecond = (points, path) => { const total = totalOf(points, path), seconds = sum(points, p => p.inc(path) !== null ? p.elapsed : null); return total === null || !seconds ? null : total / seconds; };
    function proxyDefinition(paths) {
        const m = name => `/metrics/${name}`, c = name => `/cache/${name}`, x = name => `/transform_metrics/${name}`;
        const keys = prefix => paths.filter(path => path.startsWith(x(prefix + "/"))).map(path => path.slice(x(prefix + "/").length)).filter(key => !key.includes("/"));
        const kinds = keys("by_kind"), reasons = keys("reasons");
        const hitRatio = p => ratio(p.inc(c("hits")), (p.inc(c("hits")) ?? 0) + (p.inc(c("misses")) ?? 0));
        const time = p => { const applied = p.inc(x("applied")), duration = p.inc(x("duration_us")); return applied ? duration === null ? null : duration / applied / 1000 : null; };
        const { count, size, percent, rate } = help();
        const tiles = (now, before, items) => items.map(([name, pick, format]) => [name, format(pick(now)), before ? help().change(pick(now), pick(before)) : null]);
        return {
            title: ["metricsHistoryProxyTitle", "RustProxy: whole server"],
            subtitle: ["metricsHistoryProxySub", "Traffic, connections, cache and transformations from the stored Overview samples"],
            paths: [
                ...["requests", "errors", "bytes_in", "bytes_out", "active", "websocket_active", "http1_requests", "http2_requests", "http3_requests", "connections", "tls_connections",
                    "tls_handshake_errors", "active_connections", "http2_active_connections", "http3_active_connections", "rejected_connections", "rejected_requests",
                    "compression_br", "compression_gzip", "compression_zstd", "compression_deflate"].map(m),
                ...["hits", "misses", "bypasses", "entries", "cold_entries", "resident_bytes", "hot_limit_bytes", "transient_bytes", "transient_limit_bytes",
                    "cold_bytes", "cold_limit_bytes", "evictions", "expired", "fill_bytes_active", "cold_write_bytes_active", "cold_read_bytes_active",
                    "stored", "stale", "revalidated", "saved_body_bytes", "cold_hits"].map(c),
                ...["applied", "cache_hits", "skipped", "errors", "examined", "duration_us", "original_bytes", "transformed_bytes", "saved_bytes"].map(x),
                ...kinds.map(kind => x(`by_kind/${kind}`)), ...reasons.map(reason => x(`reasons/${reason}`)),
            ],
            groups: [
                { id: "traffic", title: ["metricsHistoryGroupTraffic", "Traffic"],
                    kpis: (now, before) => tiles(now, before, [
                        [tr("metricsHistoryRequests", "Requests"), points => totalOf(points, m("requests")), count],
                        [tr("metricsHistoryAverage", "Average"), points => perSecond(points, m("requests")), rate],
                        [tr("metricsHistoryPeak", "Peak"), points => peak(points, p => p.rate(m("requests"))), rate],
                        [tr("metricsHistoryErrorRate", "Errors"), points => ratio(totalOf(points, m("errors")), totalOf(points, m("requests"))), percent],
                        [tr("metricsHistoryOut", "Traffic out"), points => totalOf(points, m("bytes_out")), size],
                        [tr("metricsHistoryIn", "Traffic in"), points => totalOf(points, m("bytes_in")), size],
                    ]),
                    charts: [
                        { title: ["entityHistoryRequests", "Requests / errors per second"], kind: "rate", values: [[["metricsHistoryRequests", "Requests"], p => p.rate(m("requests"))], [["metricsHistoryErrors", "Errors"], p => p.rate(m("errors"))]] },
                        { title: ["entityHistoryTraffic", "Traffic in / out"], kind: "bytes-rate", values: [["IN", p => p.rate(m("bytes_in"))], ["OUT", p => p.rate(m("bytes_out"))]] },
                        { title: ["metricsHistoryActiveRequests", "Active requests / WebSocket"], kind: "count", values: [[["metricsHistoryActive", "Active"], p => p.raw(m("active"))], ["WebSocket", p => p.raw(m("websocket_active"))]] },
                        { title: ["metricsHistoryProtocols", "Requests by protocol per second"], kind: "rate", values: [["HTTP/1", p => p.rate(m("http1_requests"))], ["HTTP/2", p => p.rate(m("http2_requests"))], ["HTTP/3", p => p.rate(m("http3_requests"))]] },
                        { title: ["metricsHistoryCompression", "Compressed responses per second"], kind: "rate", values: [["br", p => p.rate(m("compression_br"))], ["gzip", p => p.rate(m("compression_gzip"))], ["zstd", p => p.rate(m("compression_zstd"))], ["deflate", p => p.rate(m("compression_deflate"))]] },
                    ] },
                { id: "connections", title: ["metricsHistoryGroupConnections", "Connections"],
                    kpis: (now, before) => tiles(now, before, [
                        [tr("metricsHistoryNewConnectionsShort", "New connections"), points => totalOf(points, m("connections")), count],
                        [tr("metricsHistoryConnectionsPeak", "Open connections peak"), points => peak(points, p => p.raw(m("active_connections"))), count],
                        [tr("metricsHistoryTlsErrors", "TLS errors"), points => totalOf(points, m("tls_handshake_errors")), count],
                        [tr("metricsHistoryRejectedShort", "Rejected"), points => (totalOf(points, m("rejected_connections")) ?? 0) + (totalOf(points, m("rejected_requests")) ?? 0), count],
                    ]),
                    charts: [
                        { title: ["metricsHistoryNewConnections", "New connections per second"], kind: "rate", values: [[["metricsHistoryAll", "All"], p => p.rate(m("connections"))], ["TLS", p => p.rate(m("tls_connections"))], [["metricsHistoryTlsErrors", "TLS errors"], p => p.rate(m("tls_handshake_errors"))]] },
                        { title: ["metricsHistoryOpenConnections", "Open connections"], kind: "count", values: [[["metricsHistoryAll", "All"], p => p.raw(m("active_connections"))], ["HTTP/2", p => p.raw(m("http2_active_connections"))], ["HTTP/3", p => p.raw(m("http3_active_connections"))]] },
                        { title: ["metricsHistoryRejected", "Rejected per second"], kind: "rate", values: [[["metricsHistoryConnections", "Connections"], p => p.rate(m("rejected_connections"))], [["metricsHistoryRequests", "Requests"], p => p.rate(m("rejected_requests"))]] },
                    ] },
                { id: "cache", title: ["metricsHistoryCacheTitle", "Cache"],
                    kpis: (now, before) => tiles(now, before, [
                        ["HIT", points => totalOf(points, c("hits")), count], ["MISS", points => totalOf(points, c("misses")), count],
                        [tr("metricsHistoryHitRatio", "Hit ratio"), points => ratio(totalOf(points, c("hits")), (totalOf(points, c("hits")) ?? 0) + (totalOf(points, c("misses")) ?? 0)), percent],
                        ["BYPASS", points => totalOf(points, c("bypasses")), count],
                        [tr("metricsHistoryHotPeak", "HOT peak"), points => peak(points, p => p.raw(c("resident_bytes"))), size],
                        [tr("metricsHistoryColdPeak", "COLD peak"), points => peak(points, p => p.raw(c("cold_bytes"))), size],
                        [tr("metricsHistoryCacheSaved", "Saved by cache"), points => totalOf(points, c("saved_body_bytes")), size],
                        ["STALE", points => totalOf(points, c("stale")), count],
                    ]),
                    charts: [
                        { title: ["localHistoryCacheRates", "HIT / MISS / BYPASS per second"], kind: "rate", values: [["HIT", p => p.rate(c("hits"))], ["MISS", p => p.rate(c("misses"))], ["BYPASS", p => p.rate(c("bypasses"))]] },
                        { title: ["metricsHistoryHitRatio", "Hit ratio"], kind: "percent", values: [["HIT %", hitRatio]] },
                        { title: ["entityHistoryCacheSaved", "Backend bytes saved by cache"], kind: "bytes-rate", values: [[["metricsHistorySavedShort", "Saved"], p => p.rate(c("saved_body_bytes"))]] },
                        { title: ["metricsHistoryCacheEffects", "Stored / STALE / REVALIDATED / COLD HIT per second"], kind: "rate", values: [[["metricsHistoryStored", "Stored"], p => p.rate(c("stored"))], ["STALE", p => p.rate(c("stale"))], ["REVALIDATED", p => p.rate(c("revalidated"))], ["COLD HIT", p => p.rate(c("cold_hits"))]] },
                        { title: ["metricsHistoryHotMemory", "HOT memory and limit"], kind: "bytes", values: [["HOT", p => p.raw(c("resident_bytes"))], [["metricsHistoryLimit", "Limit"], p => p.raw(c("hot_limit_bytes"))]] },
                        { title: ["metricsHistoryColdDisk", "COLD disk and limit"], kind: "bytes", values: [["COLD", p => p.raw(c("cold_bytes"))], [["metricsHistoryLimit", "Limit"], p => p.raw(c("cold_limit_bytes"))]] },
                        { title: ["metricsHistoryTransient", "Transient memory and limit"], kind: "bytes", values: [[["metricsHistoryTransientShort", "Transient"], p => p.raw(c("transient_bytes"))], [["metricsHistoryLimit", "Limit"], p => p.raw(c("transient_limit_bytes"))]] },
                        { title: ["metricsHistoryEntries", "Entries"], kind: "count", values: [["HOT", p => p.raw(c("entries"))], ["COLD", p => p.raw(c("cold_entries"))]] },
                        { title: ["metricsHistoryEvictions", "Evictions / expired per second"], kind: "rate", values: [[["metricsHistoryEvicted", "Evicted"], p => p.rate(c("evictions"))], [["metricsHistoryExpired", "Expired"], p => p.rate(c("expired"))]] },
                        { title: ["metricsHistoryCacheIo", "Active fills and disk I/O"], kind: "bytes", values: [[["metricsHistoryFill", "Fill"], p => p.raw(c("fill_bytes_active"))], [["metricsHistoryWrite", "Write"], p => p.raw(c("cold_write_bytes_active"))], [["metricsHistoryRead", "Read"], p => p.raw(c("cold_read_bytes_active"))]] },
                    ] },
                { id: "transform", title: ["metricsHistoryTransformTitle", "Transformations"],
                    kpis: (now, before) => tiles(now, before, [
                        [tr("metricsHistoryApplied", "Applied"), points => totalOf(points, x("applied")), count],
                        ["Cache HIT", points => totalOf(points, x("cache_hits")), count],
                        [tr("metricsHistorySkipped", "Skipped"), points => totalOf(points, x("skipped")), count],
                        [tr("metricsHistoryErrors", "Errors"), points => totalOf(points, x("errors")), count],
                        [tr("metricsHistorySavedShort", "Saved"), points => totalOf(points, x("saved_bytes")), size],
                        [tr("metricsHistorySaving", "Size reduction"), points => ratio(totalOf(points, x("saved_bytes")), totalOf(points, x("original_bytes"))), percent],
                        [tr("metricsHistoryTransformTime", "Average transformation time"), points => { const applied = totalOf(points, x("applied")); return applied ? (totalOf(points, x("duration_us")) ?? 0) / applied / 1000 : null; }, ms],
                    ]),
                    charts: [
                        { title: ["localHistoryTransformRates", "Applied / cache HIT / skipped / errors per second"], kind: "rate", values: [[["metricsHistoryApplied", "Applied"], p => p.rate(x("applied"))], ["Cache HIT", p => p.rate(x("cache_hits"))], [["metricsHistorySkipped", "Skipped"], p => p.rate(x("skipped"))], [["metricsHistoryErrors", "Errors"], p => p.rate(x("errors"))]] },
                        { title: ["metricsHistoryExamined", "Examined responses per second"], kind: "rate", values: [[["metricsHistoryExaminedShort", "Examined"], p => p.rate(x("examined"))]] },
                        { title: ["metricsHistoryTransformTime", "Average transformation time"], kind: "ms", values: [["ms", time]] },
                        { title: ["metricsHistoryTransformBytes", "Original / transformed bytes per second"], kind: "bytes-rate", values: [[["metricsHistoryOriginal", "Original"], p => p.rate(x("original_bytes"))], [["metricsHistoryTransformed", "Transformed"], p => p.rate(x("transformed_bytes"))]] },
                        { title: ["metricsHistorySaving", "Size reduction"], kind: "percent", values: [["%", p => ratio(p.inc(x("saved_bytes")), p.inc(x("original_bytes")))]] },
                        ...(kinds.length ? [{ title: ["metricsHistoryByKind", "Applied by type per second"], kind: "rate", noGhost: true, values: kinds.map(kind => [kind.toUpperCase(), p => p.rate(x(`by_kind/${kind}`))]) }] : []),
                        ...(reasons.length ? [{ title: ["metricsHistoryReasons", "Skip reasons per second"], kind: "rate", noGhost: true, values: reasons.map(reason => [reason.replace(/_/g, " "), p => p.rate(x(`reasons/${reason}`))]) }] : []),
                    ] },
            ],
        };
    }
    function servers(paths) {
        const names = new Map((typeof envelope !== "undefined" ? envelope?.config?.docker_agents?.agents || [] : []).map(agent => [agent.id, agent.name || agent.id]));
        const ids = new Set();
        for (const path of paths) { const match = /^\/docker\/agents\/@([^/]+)\/system\//.exec(path); if (match) ids.add(unescape(match[1])); }
        const docker = [...ids].sort().map(id => ({ id, name: names.get(id) || id, docker: true }));
        const host = paths.some(path => path.startsWith("/system/") || path.startsWith("/live_system/")) ? [{ id: "rustproxy", name: tr("metricsHistoryThisHost", "RustProxy host"), docker: false }] : [];
        return [...host, ...docker];
    }
    function hostDefinition(paths) {
        const s = name => `/system/${name}`, l = name => `/live_system/${name}`, a = name => `/memory_allocator/${name}`;
        const either = name => p => p.raw(l(name)) ?? p.raw(s(name));
        const interfaces = [...new Set(paths.map(path => /^\/live_system\/network_interfaces\/@([^/]+)\//.exec(path)?.[1]).filter(Boolean))];
        const nic = (id, field) => `/live_system/network_interfaces/@${id}/${field}`;
        const { size, percent, count } = help();
        const tiles = (now, before, items) => items.map(([name, pick, format]) => [name, format(pick(now)), before ? help().change(pick(now), pick(before)) : null]);
        const number = value => value === null ? "-" : fmt(value, 2);
        return {
            title: ["metricsHistoryThisHost", "RustProxy host"], subtitle: ["metricsHistoryHostSub", "Host and RustProxy process resources from the stored Overview samples"],
            paths: [...["cpu_percent", "process_cpu_percent", "process_rss_bytes", "network_rx_bytes_per_second", "network_tx_bytes_per_second", "open_fds", "process_threads"].flatMap(name => [l(name), s(name)]),
                ...["load_average/#0", "load_average/#1", "load_average/#2", "memory_total_bytes", "memory_used_bytes", "system_swap_total_bytes", "system_swap_used_bytes", "max_fds"].map(s),
                ...["in_use_bytes", "heap_bytes"].map(a), ...interfaces.flatMap(id => [nic(id, "rx_bytes_per_second"), nic(id, "tx_bytes_per_second")])],
            groups: [
                { id: "cpu", title: ["metricsHistoryGroupDockerLoad", "Processor and load"],
                    kpis: (now, before) => tiles(now, before, [
                        [tr("metricsHistoryHostCpu", "Host CPU avg / peak"), points => peak(points, either("cpu_percent")), value => `${percent(average(now, either("cpu_percent")))} / ${percent(value)}`],
                        [tr("metricsHistoryProcessCpu", "RustProxy CPU peak"), points => peak(points, either("process_cpu_percent")), percent],
                        [tr("metricsHistoryLoadPeak", "Load peak (1 min)"), points => peak(points, p => p.raw(s("load_average/#0"))), number],
                    ]),
                    charts: [
                        { title: ["localHistorySystemCpu", "CPU usage"], kind: "percent", values: [["Host", either("cpu_percent")], ["RustProxy", either("process_cpu_percent")]] },
                        { title: ["metricsHistoryDockerLoadAll", "Load average"], kind: "number", values: [["1 min", p => p.raw(s("load_average/#0"))], ["5 min", p => p.raw(s("load_average/#1"))], ["15 min", p => p.raw(s("load_average/#2"))]] },
                    ] },
                { id: "memory", title: ["metricsHistoryGroupMemory", "Memory"],
                    kpis: (now, before) => tiles(now, before, [
                        [tr("metricsHistoryHostMemory", "Host memory peak"), points => peak(points, p => p.raw(s("memory_used_bytes"))), size],
                        [tr("metricsHistoryRssPeak", "RustProxy RSS peak"), points => peak(points, either("process_rss_bytes")), size],
                        [tr("metricsHistoryHeapPeak", "Heap in use peak"), points => peak(points, p => p.raw(a("in_use_bytes"))), size],
                        [tr("metricsHistorySwapPeak", "Swap used peak"), points => peak(points, p => p.raw(s("system_swap_used_bytes"))), size],
                    ]),
                    charts: [
                        { title: ["metricsHistoryHostMemoryChart", "Host memory"], kind: "bytes", values: [[["metricsHistoryUsed", "Used"], p => p.raw(s("memory_used_bytes"))], [["metricsHistoryTotal", "Total"], p => p.raw(s("memory_total_bytes"))], ["Swap", p => p.raw(s("system_swap_used_bytes"))]] },
                        { title: ["metricsHistoryProcessMemory", "RustProxy memory"], kind: "bytes", values: [["RSS", either("process_rss_bytes")], [["metricsHistoryHeapUsed", "Heap in use"], p => p.raw(a("in_use_bytes"))], ["Heap", p => p.raw(a("heap_bytes"))]] },
                    ] },
                { id: "network", title: ["metricsHistoryGroupNetwork", "Network and process"],
                    kpis: (now, before) => tiles(now, before, [
                        [tr("metricsHistoryRx", "RX peak"), points => peak(points, either("network_rx_bytes_per_second")), value => value === null ? "-" : `${size(value)}/s`],
                        [tr("metricsHistoryTx", "TX peak"), points => peak(points, either("network_tx_bytes_per_second")), value => value === null ? "-" : `${size(value)}/s`],
                        [tr("metricsHistoryFilesPeak", "Open files peak"), points => peak(points, either("open_fds")), count],
                    ]),
                    charts: [
                        { title: ["localHistorySystemNetwork", "Network RX / TX"], kind: "bytes-rate", values: [["RX", either("network_rx_bytes_per_second")], ["TX", either("network_tx_bytes_per_second")]] },
                        ...(interfaces.length > 1 ? [{ title: ["metricsHistoryInterfaces", "RX + TX per interface"], kind: "bytes-rate", noGhost: true, values: interfaces.map(id => [unescape(id), p => { const rx = p.raw(nic(id, "rx_bytes_per_second")), tx = p.raw(nic(id, "tx_bytes_per_second")); return rx === null && tx === null ? null : (rx ?? 0) + (tx ?? 0); }]) }] : []),
                        { title: ["metricsHistoryFiles", "Open files / threads"], kind: "count", values: [[["metricsHistoryOpenFiles", "Open files"], either("open_fds")], [["metricsHistoryThreads", "Threads"], either("process_threads")]] },
                    ] },
            ],
        };
    }
    function dockerDefinition(nodes, choice) {
        const compare = choice === "*";
        const dockerNodes = nodes.filter(item => item.docker);
        const node = compare ? null : dockerNodes.find(item => item.id === choice);
        const base = id => `/docker/agents/@${segment(id)}/system/`;
        const fields = ["cpu_percent", "load1", "load5", "load15", "memory_total_bytes", "memory_available_bytes", "disk_total_bytes", "disk_free_bytes",
            "network_rx_bytes_per_second", "network_tx_bytes_per_second", "containers_running", "containers_total", "images"];
        const metrics = id => {
            const b = base(id), v = name => p => p.raw(b + name);
            return {
                cpu: v("cpu_percent"), load1: v("load1"), load5: v("load5"), load15: v("load15"),
                memory: p => minus(p.raw(b + "memory_total_bytes"), p.raw(b + "memory_available_bytes")), memoryTotal: v("memory_total_bytes"),
                disk: p => minus(p.raw(b + "disk_total_bytes"), p.raw(b + "disk_free_bytes")), diskTotal: v("disk_total_bytes"),
                rx: v("network_rx_bytes_per_second"), tx: v("network_tx_bytes_per_second"), running: v("containers_running"), containers: v("containers_total"), images: v("images"),
            };
        };
        const { size, percent, count } = help();
        const number = value => value === null ? "-" : fmt(value, 2);
        const tiles = (now, before, items) => items.map(([name, pick, format]) => [name, format(pick(now)), before ? help().change(pick(now), pick(before)) : null]);
        const paths = (compare ? dockerNodes : [node]).flatMap(item => fields.map(field => base(item.id) + field));
        if (compare) {
            const across = (title, kind, pick) => ({ title, kind, noGhost: true, values: dockerNodes.map(item => [item.name, pick(metrics(item.id))]) });
            return {
                title: ["metricsHistoryDockerAll", "All Docker nodes"], subtitle: ["metricsHistoryDockerAllSub", "One line per node"], paths,
                groups: [{ id: "compare", title: ["metricsHistoryGroupDockerCompare", "Nodes compared"],
                    kpis: now => dockerNodes.map(item => { const x = metrics(item.id); return [item.name, `${percent(average(now, x.cpu))} CPU / ${size(peak(now, x.memory))}`, null]; }),
                    charts: [
                        across(["metricsHistoryDockerCpu", "CPU usage"], "percent", x => x.cpu), across(["metricsHistoryDockerLoad", "Load (1 min)"], "number", x => x.load1),
                        across(["metricsHistoryDockerMemory", "Memory used"], "bytes", x => x.memory), across(["metricsHistoryDockerDisk", "Disk used"], "bytes", x => x.disk),
                        across(["metricsHistoryDockerRx", "Network RX"], "bytes-rate", x => x.rx), across(["metricsHistoryDockerTx", "Network TX"], "bytes-rate", x => x.tx),
                        across(["metricsHistoryDockerRunning", "Running containers"], "count", x => x.running),
                    ] }],
            };
        }
        const m = metrics(node.id);
        const services = async (start, end, signal, step = 0, until = null) => {
            const query = new URLSearchParams({ kind: "docker", id: node.id, seconds: String(Math.max(60, Math.round(end - start))), step: String(step) });
            if (until !== null) query.set("until", String(until));
            const result = await api(`/api/metrics/local/entities?${query}`, { signal });
            const requests = result.columns.indexOf("requests"), errors = result.columns.indexOf("errors");
            const data = { step: Number(result.step_seconds) || 60, paths: ["requests", "errors"], rows: (result.rows || []).map(row => [row[0], row[requests], row[errors]]) };
            return { step: data.step, rows: points(data).filter(point => point.at >= start).map(point => ({ at: point.at, values: [point.rate("requests"), point.rate("errors")] })) };
        };
        const extra = help().collecting("docker") ? async (start, end, signal) => {
            const first = await services(start, end, signal);
            if (!first.rows.some(row => row.values.some(value => value !== null))) return null;
            const title = tr("entityHistoryServiceRequests", "Requests to published services");
            return { title: tr("metricsHistoryGroupServices", "Published services"), plots: [{ title, fallback: title, kind: "rate",
                names: [tr("metricsHistoryRequests", "Requests"), tr("metricsHistoryErrors", "Errors")], rows: first.rows, step: first.step,
                load: (view, sig) => services(view.start, view.end, sig, view.step, view.end) }] };
        } : null;
        return {
            extra,
            title: node.name, subtitle: `Docker / ${node.id} / ${tr("metricsHistoryDockerSub", "host metrics reported by the Docker agent")}`, paths,
            groups: [
                { id: "cpu", title: ["metricsHistoryGroupDockerLoad", "Processor and load"],
                    kpis: (now, before) => tiles(now, before, [
                        [tr("metricsHistoryCpu", "CPU avg / peak"), points => peak(points, m.cpu), value => `${percent(average(now, m.cpu))} / ${percent(value)}`],
                        [tr("metricsHistoryLoadPeak", "Load peak (1 min)"), points => peak(points, m.load1), number],
                    ]),
                    charts: [
                        { title: ["metricsHistoryDockerCpu", "CPU usage"], kind: "percent", values: [["CPU", m.cpu]] },
                        { title: ["metricsHistoryDockerLoadAll", "Load average"], kind: "number", values: [["1 min", m.load1], ["5 min", m.load5], ["15 min", m.load15]] },
                    ] },
                { id: "resources", title: ["metricsHistoryGroupDockerResources", "Memory, disk and network"],
                    kpis: (now, before) => tiles(now, before, [
                        [tr("metricsHistoryMemory", "Memory peak"), points => peak(points, m.memory), value => `${size(value)}${lastValue(now, m.memoryTotal) ? ` / ${percent(ratio(value, lastValue(now, m.memoryTotal)))}` : ""}`],
                        [tr("metricsHistoryDiskUsed", "Disk used"), points => lastValue(points, m.disk), value => `${size(value)}${lastValue(now, m.diskTotal) ? ` / ${percent(ratio(value, lastValue(now, m.diskTotal)))}` : ""}`],
                        [tr("metricsHistoryRx", "RX peak"), points => peak(points, m.rx), value => value === null ? "-" : `${size(value)}/s`],
                        [tr("metricsHistoryTx", "TX peak"), points => peak(points, m.tx), value => value === null ? "-" : `${size(value)}/s`],
                    ]),
                    charts: [
                        { title: ["metricsHistoryDockerMemory", "Memory used"], kind: "bytes", values: [[["metricsHistoryUsed", "Used"], m.memory], [["metricsHistoryTotal", "Total"], m.memoryTotal]] },
                        { title: ["metricsHistoryDockerDisk", "Disk used"], kind: "bytes", values: [[["metricsHistoryUsed", "Used"], m.disk], [["metricsHistoryTotal", "Total"], m.diskTotal]] },
                        { title: ["localHistorySystemNetwork", "Network RX / TX"], kind: "bytes-rate", values: [["RX", m.rx], ["TX", m.tx]] },
                    ] },
                { id: "containers", title: ["metricsHistoryGroupDockerContainers", "Containers"],
                    kpis: (now, before) => tiles(now, before, [
                        [tr("metricsHistoryRunningNow", "Running containers"), points => lastValue(points, m.running), count],
                        [tr("metricsHistoryImages", "Images"), points => lastValue(points, m.images), count],
                    ]),
                    charts: [
                        { title: ["metricsHistoryDockerContainers", "Containers and images"], kind: "count", values: [[["metricsHistoryRunning", "Running"], m.running], [["metricsHistoryAllContainers", "All"], m.containers], [["metricsHistoryImages", "Images"], m.images]] },
                    ] },
            ],
        };
    }
    function renderPicker(nodes, choice, rerender) {
        const holder = byId("mh-series-picker");
        const options = [...nodes.map(item => [item.id, item.name])];
        if (nodes.filter(item => item.docker).length > 1) options.push(["*", tr("metricsHistoryCompareNodes", "Compare Docker nodes")]);
        holder.hidden = options.length < 2;
        holder.replaceChildren(...(options.length < 2 ? [] : options.map(([id, name]) => {
            const button = el("button", name, "mh-range"); button.type = "button"; button.dataset.uiIconName = "none";
            button.setAttribute("aria-pressed", String(choice === id));
            button.addEventListener("click", () => { state.node = id; save(); rerender(); });
            return button;
        })));
    }
    function head(definition) {
        byId("mh-series-title").textContent = label(definition.title);
        byId("mh-series-sub").textContent = label(definition.subtitle);
    }
    function renderSections(tab, definition, rerender) {
        const holder = byId("mh-series-sections");
        const hidden = new Set(state.hidden[tab] || []);
        holder.hidden = definition.groups.length < 2;
        holder.replaceChildren(...(definition.groups.length < 2 ? [] : definition.groups.map(group => {
            const button = el("button", label(group.title), "mh-filter"); button.type = "button"; button.dataset.uiIconName = "none";
            button.setAttribute("aria-pressed", String(!hidden.has(group.id)));
            button.addEventListener("click", () => {
                const next = new Set(state.hidden[tab] || []);
                if (next.has(group.id)) next.delete(group.id);
                else if (definition.groups.filter(item => !next.has(item.id)).length > 1) next.add(group.id);
                state.hidden[tab] = [...next]; save(); rerender();
            });
            return button;
        })));
        return { ...definition, groups: definition.groups.filter(group => !hidden.has(group.id)) };
    }
    async function renderDefinition(definition, context, groupsTarget, kpiTarget) {
        const end = Math.floor(Date.now() / 1000), start = end - context.range;
        const used = new Set();
        for (const path of definition.paths) used.add(path);
        const data = await fetchData([...used], start, end, context, context.signal);
        if (!context.current()) return;
        if (kpiTarget) help().tiles(kpiTarget, definition.kpis ? definition.kpis(data.points, data.previous) : []);
        let offset = 0;
        const sections = chartsFrom(definition.groups, data).map((group, groupIndex) => {
            const first = offset; offset += group.plots.length;
            const plots = group.plots.map((plot, index) => ({ ...plot, index: first + index }))
                .filter(plot => plot.rows.some(row => row.values.some(value => value !== null)));
            if (!plots.length) return null;
            const section = el("section", undefined, "mh-proxy-group");
            const charts = el("div", undefined, "mh-charts");
            section.dataset.section = definition.groups[groupIndex].id || "";
            if (group.title) section.append(el("h3", group.title, "small-label"));
            const source = definition.groups[groupIndex];
            if (source.kpis) {
                const tiles = el("div", undefined, "mh-kpis");
                help().tiles(tiles, source.kpis(data.points, data.previous));
                section.append(tiles);
            }
            section.append(charts);
            return [section, charts, plots];
        }).filter(Boolean);
        groupsTarget.replaceChildren(...sections.map(([section]) => section));
        if (definition.extra) {
            const added = await definition.extra(start, end, context.signal).catch(() => null);
            if (!context.current()) return;
            if (added) {
                const section = el("section", undefined, "mh-proxy-group"), charts = el("div", undefined, "mh-charts");
                section.append(el("h3", added.title, "small-label"), charts);
                groupsTarget.append(section);
                window.rustProxyLocalPanelHistory?.renderPlots(charts, added.plots.map(plot => ({ ...plot, start, end, context: `${label(definition.title)} / ${help().duration(context.range)}` })), context.range);
            }
        }
        if (!sections.length && !groupsTarget.children.length) groupsTarget.replaceChildren(el("p", tr("localMetricsNoData", "No saved history yet"), "card fine mh-list-empty"));
        const name = label(definition.title);
        for (const [, charts, plots] of sections) {
            window.rustProxyLocalPanelHistory?.renderPlots(charts, plots.map(plot => ({
                ...plot, start, end, step: data.step, context: `${name} / ${help().duration(context.range)}`,
                load: async (view, signal) => {
                    const detail = await fetchData([...used], view.start, view.end, context, signal, view.step, view.end);
                    return { rows: chartsFrom(definition.groups, detail).flatMap(group => group.plots)[plot.index].rows, step: detail.step };
                },
            })), context.range);
        }
        context.status(`${tr("localMetricsHistoryStep", "step")} ${help().duration(data.step)} / ${data.points.length} ${tr("localMetricsPoints", "points")} / ${help().stamp()}`);
    }

    const sectionNames = {
        metrics: ["metricsHistorySectionMetrics", "Proxy traffic"], system: ["metricsHistorySectionSystem", "System"], live_system: ["metricsHistorySectionLiveSystem", "System (live sampler)"],
        memory_allocator: ["metricsHistorySectionAllocator", "Memory allocator"], cache: ["metricsHistoryCacheTitle", "Cache"], transform_metrics: ["metricsHistoryTransformTitle", "Transformations"],
        backend_pools: ["metricsHistoryFilterBackends", "Backends"], vhost_metrics: ["metricsHistoryFilterVhosts", "Vhosts"], vhost_cache_totals: ["metricsHistorySectionVhostCache", "Cache per vhost"], vhost_transform_totals: ["metricsHistorySectionVhostTransform", "Transformations per vhost"], web_server_metrics: ["metricsHistoryFilterWeb", "Web Services"],
        docker: ["metricsHistorySectionDocker", "Docker"], streams: ["metricsHistorySectionStreams", "Streams"],
    };
    function parts(path) { return path.slice(1).split("/").map(part => part.startsWith("@") ? unescape(part.slice(1)) : part.startsWith("#") ? `[${part.slice(1)}]` : unescape(part)); }
    function names(data) {
        const map = new Map();
        for (const entry of data?.catalog || []) map.set(entry.id, entry.label);
        for (const agent of (typeof envelope !== "undefined" ? envelope?.config?.docker_agents?.agents : null) || []) map.set(agent.id, agent.name || agent.id);
        return map;
    }
    const sampledFields = new Set(["cpu_percent", "process_cpu_percent", "process_rss_bytes"]);
    const sectionNotes = {
        system: ["metricsHistorySystemNote", "One reading taken when the sample is stored."],
        live_system: ["metricsHistoryLiveSystemNote", "Values of the live sampler used by the Overview charts. CPU and RSS show the highest value within each step, so they are higher than single readings in System."],
    };
    const peakSuffix = path => {
        const [section, field, extra] = path.slice(1).split("/");
        if (extra !== undefined || !sampledFields.has(field)) return "";
        if (section === "live_system") return ` (${tr("metricsHistoryPeakInStep", "peak per step")})`;
        return section === "system" ? ` (${tr("metricsHistorySingleReading", "single reading")})` : "";
    };
    function readable(path, map) {
        const [section, ...rest] = parts(path);
        const shown = section === "docker" ? rest.filter(part => part !== "agents" && part !== "system") : rest;
        return [label(sectionNames[section] || section), ...shown.map(part => map.get(part) || part)].join(" / ") + peakSuffix(path);
    }
    const counterPattern = /(^|_)(requests|errors|bytes_in|bytes_out|hits|misses|bypasses|connections|completed|completed_success|applied|skipped|examined|evictions|expired|duration_us|rejected|total|failures|successes|saved_bytes|saved_body_bytes|stored|stale|revalidated|original_bytes|transformed_bytes|rx_bytes|tx_bytes|cache_hits|by_kind|reasons)$|_total$|^compression_|^http\d_requests$|^tls_|^websocket_(bytes_in|bytes_out|errors|handshake_errors|total|h\d_total)$/;
    function guessRate(path) {
        const [, ...rest] = parts(path);
        const field = rest.at(-1) || "";
        const parent = rest.at(-2) || "";
        if (/active|percent|per_second|limit|_ms$|latency|load|running|count|bytes$/.test(field) && !/(^|_)(bytes_in|bytes_out|saved_bytes|saved_body_bytes|original_bytes|transformed_bytes|rx_bytes|tx_bytes)$/.test(field)) return false;
        return counterPattern.test(field) || parent === "by_kind" || parent === "reasons" || parent === "status_classes";
    }
    function guessKind(path, rate) {
        const field = parts(path).at(-1) || "";
        if (/percent/.test(field)) return "percent";
        if (/bytes_per_second/.test(field)) return "bytes-rate";
        if (/bytes/.test(field)) return rate ? "bytes-rate" : "bytes";
        if (/_ms$|latency/.test(field)) return "ms";
        if (/load/.test(field)) return "number";
        return rate ? "rate" : "count";
    }
    function buildTree(paths) {
        const root = { children: new Map(), leaves: [] };
        for (const path of paths) {
            const segments = path.slice(1).split("/");
            let node = root;
            for (const part of segments.slice(0, -1)) {
                if (!node.children.has(part)) node.children.set(part, { children: new Map(), leaves: [], key: part });
                node = node.children.get(part);
            }
            node.leaves.push(path);
        }
        return root;
    }
    function explorerList(data, map, rerender) {
        const holder = byId("mh-explorer-tree");
        const selected = new Set(state.selected.map(item => item.path));
        const leaf = (path, text) => {
            const row = el("label", undefined, "check compact-check mh-metric");
            const input = document.createElement("input"); input.type = "checkbox"; input.checked = selected.has(path);
            input.disabled = !input.checked && state.selected.length >= maxSelected;
            input.addEventListener("change", () => {
                if (input.checked) state.selected.push({ path, rate: guessRate(path), chart: 0 });
                else state.selected = state.selected.filter(item => item.path !== path);
                normalizeCharts(state.selected);
                save(); rerender();
            });
            row.append(input, el("span", text));
            row.title = path;
            return row;
        };
        const query = state.search.trim().toLowerCase();
        if (query) {
            const matches = data.paths.filter(path => readable(path, map).toLowerCase().includes(query) || path.toLowerCase().includes(query));
            holder.replaceChildren(...matches.slice(0, 300).map(path => leaf(path, readable(path, map))));
            if (matches.length > 300) holder.append(el("p", `${tr("metricsHistoryMoreMatches", "More matches")}: ${matches.length - 300}`, "fine"));
            if (!matches.length) holder.append(el("p", tr("metricsHistoryNoMatches", "No metrics match."), "fine"));
            return;
        }
        const nodeView = (node, path, depth) => {
            const details = document.createElement("details"); details.className = "mh-tree-node";
            const key = path.join("/");
            const display = depth === 0 ? label(sectionNames[node.key] || node.key) : node.key.startsWith("@") ? (map.get(unescape(node.key.slice(1))) || unescape(node.key.slice(1))) : node.key.startsWith("#") ? `[${node.key.slice(1)}]` : unescape(node.key);
            const count = countLeaves(node);
            const summary = el("summary"); summary.append(el("span", display), el("b", String(count)));
            details.append(summary);
            if (depth === 0 && sectionNotes[node.key]) { summary.title = label(sectionNotes[node.key]); details.append(el("p", label(sectionNotes[node.key]), "fine mh-tree-note")); }
            details.open = state.open.has(key);
            const fill = () => {
                if (details.dataset.filled) return;
                details.dataset.filled = "1";
                for (const [part, child] of [...node.children.entries()].sort((a, b) => a[0].localeCompare(b[0]))) details.append(nodeView(child, [...path, part], depth + 1));
                for (const leafPath of node.leaves) details.append(leaf(leafPath, unescape(leafPath.split("/").at(-1)).replace(/^#/, "#") + peakSuffix(leafPath)));
            };
            details.addEventListener("toggle", () => { if (details.open) { state.open.add(key); fill(); } else state.open.delete(key); });
            if (details.open) fill();
            return details;
        };
        const tree = buildTree(data.paths);
        const order = Object.keys(sectionNames);
        holder.replaceChildren(...[...tree.children.entries()].sort((a, b) => (order.indexOf(a[0]) + 1 || 99) - (order.indexOf(b[0]) + 1 || 99))
            .map(([part, node]) => nodeView(node, [part], 0)));
    }
    function countLeaves(node) { let total = node.leaves.length; for (const child of node.children.values()) total += countLeaves(child); return total; }
    function renderChips(map, rerender) {
        const holder = byId("mh-explorer-chips");
        byId("mh-explorer-count").textContent = `${state.selected.length} / ${maxSelected}`;
        const charts = chartCount();
        byId("mh-explorer-one-chart").disabled = charts < 2;
        byId("mh-explorer-separate").disabled = charts === state.selected.length;
        byId("mh-explorer-clear").disabled = !state.selected.length;
        holder.replaceChildren(...state.selected.map((item, index) => {
            const chip = el("span", undefined, `mh-chip local-panel-history-series-${index}`);
            const mode = el("button", item.rate ? tr("metricsHistoryPerSecond", "per second") : tr("metricsHistoryValue", "value"), "quiet mh-chip-mode"); mode.type = "button"; mode.dataset.uiIconName = "none";
            mode.title = tr("metricsHistoryModeHint", "Switch between the stored value and its change per second");
            mode.addEventListener("click", () => { item.rate = !item.rate; save(); rerender(); });
            const target = document.createElement("select"); target.className = "mh-chip-chart";
            target.setAttribute("aria-label", `${tr("metricsHistoryChartFor", "Chart for")}: ${readable(item.path, map)}`);
            target.title = tr("metricsHistoryChartHint", "Metrics with the same chart number are drawn together");
            const alone = state.selected.filter(other => other.chart === item.chart).length === 1;
            for (let number = 1; number <= charts + (alone ? 0 : 1) && number <= maxSelected; number++) {
                const option = el("option", number > charts ? tr("metricsHistoryChartNew", "New chart") : `${tr("metricsHistoryChart", "Chart")} ${number}`);
                option.value = String(number); target.append(option);
            }
            target.value = String(item.chart);
            target.addEventListener("change", () => { item.chart = Number(target.value); normalizeCharts(state.selected); save(); rerender(); });
            const remove = el("button", "×", "quiet"); remove.type = "button";
            remove.setAttribute("aria-label", `${tr("metricsHistoryRemoveCompare", "Remove")}: ${readable(item.path, map)}`);
            remove.addEventListener("click", () => { state.selected = normalizeCharts(state.selected.filter(other => other !== item)); save(); rerender(); });
            chip.append(el("i"), el("span", readable(item.path, map)), mode, target, remove);
            chip.title = item.path;
            return chip;
        }));
        byId("mh-explorer-hint").hidden = state.selected.length > 0;
    }
    async function loadViews(signal) {
        const list = await api("/api/metric-views", { signal });
        state.views = Array.isArray(list) ? list : [];
        if (state.view && !state.views.some(view => view.id === state.view)) state.view = null;
        return state.views;
    }
    const currentView = () => state.views?.find(view => view.id === state.view) || null;
    const sameMetrics = view => view && view.metrics.length === state.selected.length
        && view.metrics.every((item, index) => item.path === state.selected[index]?.path && (item.rate === true) === state.selected[index]?.rate && item.chart === state.selected[index]?.chart);
    function viewLink(id) { return `${location.origin}/metrics-history?v=${id}`; }
    function applyView(view) {
        state.view = view.id;
        state.selected = normalizeCharts(view.metrics.slice(0, maxSelected).map(item => ({ path: item.path, rate: item.rate === true, chart: item.chart })));
        save();
        const name = byId("mh-view-name"); if (name) name.value = view.name;
        return Number.isInteger(view.range) ? help().setRange(view.range) : false;
    }
    function renderViews(context) {
        const select = byId("mh-view-select"), name = byId("mh-view-name"), view = currentView();
        if (!select) return;
        select.replaceChildren(el("option", state.views?.length ? tr("metricsHistoryViewPick", "Choose a saved view…") : tr("metricsHistoryViewNone", "No saved views"), ""),
            ...(state.views || []).map(item => { const option = el("option", item.name); option.value = item.id; return option; }));
        select.firstChild.value = "";
        select.value = view?.id || "";
        if (view && document.activeElement !== name && !name.dataset.edited) name.value = view.name;
        if (!view && !name.dataset.edited) name.value = "";
        const changed = view && (!sameMetrics(view) || (view.range ?? null) !== context.range || name.value.trim() !== view.name);
        byId("mh-view-save").textContent = view ? tr("metricsHistoryViewUpdate", "Save changes") : tr("metricsHistoryViewSave", "Save view");
        byId("mh-view-save").disabled = !state.selected.length || !name.value.trim() || (view && !changed);
        byId("mh-view-new").hidden = !view;
        byId("mh-view-new").disabled = !state.selected.length || !name.value.trim() || name.value.trim() === view?.name;
        byId("mh-view-link").disabled = !view;
        byId("mh-view-delete").disabled = !view;
        byId("mh-view-status").textContent = view ? changed ? tr("metricsHistoryViewChanged", "Unsaved changes") : viewLink(view.id) : "";
    }
    async function saveView(asNew) {
        const name = byId("mh-view-name").value.trim();
        const view = asNew ? null : currentView();
        const body = JSON.stringify({ name, metrics: state.selected, range: help().range() });
        try {
            if (view) await api(`/api/metric-views/${view.id}`, { method: "PUT", body });
            else { const result = await api("/api/metric-views", { method: "POST", body }); state.view = result.id; }
            save();
            delete byId("mh-view-name").dataset.edited;
            await loadViews();
            toast(tr("metricsHistoryViewSaved", "View saved"));
        } catch (error) {
            toast(error.message, true);
            if (error.status === 401 && typeof lock === "function") lock();
        }
        void window.rustProxyRefresh?.manual?.("metrics-history");
    }
    async function deleteView() {
        const view = currentView(); if (!view) return;
        const confirmed = await appConfirm(`${tr("metricsHistoryViewDeleteConfirm", "Delete the saved view")} „${view.name}”?`,
            { danger: true, confirmLabel: tr("metricsHistoryViewDelete", "Delete") });
        if (!confirmed) return;
        try {
            await api(`/api/metric-views/${view.id}`, { method: "DELETE" });
            state.view = null; save();
            delete byId("mh-view-name").dataset.edited;
            await loadViews();
            toast(tr("metricsHistoryViewDeleted", "View deleted"));
        } catch (error) { toast(error.message, true); }
        void window.rustProxyRefresh?.manual?.("metrics-history");
    }
    async function copyLink() {
        const view = currentView(); if (!view) return;
        const link = viewLink(view.id);
        try { await navigator.clipboard.writeText(link); toast(tr("metricsHistoryViewCopied", "Link copied")); }
        catch {
            const range = document.createRange(); range.selectNodeContents(byId("mh-view-status"));
            const selection = getSelection(); selection.removeAllRanges(); selection.addRange(range);
            toast(tr("metricsHistoryViewCopyManual", "Copy the selected link"));
        }
    }
    async function renderExplorer(context) {
        if (!state.views) await loadViews(context.signal).catch(() => { state.views = []; });
        if (!context.current()) return;
        if (pendingLink) {
            const view = state.views.find(item => item.id === pendingLink);
            pendingLink = null;
            if (typeof history !== "undefined" && location.search) history.replaceState(history.state, "", "/metrics-history");
            if (!view) toast(tr("metricsHistoryViewMissing", "This saved view no longer exists"), true);
            else if (applyView(view)) { void window.rustProxyRefresh?.manual?.("metrics-history"); return; }
        }
        renderViews(context);
        const data = await catalog(context.range, context.signal);
        if (!context.current()) return;
        const map = names(data);
        const available = new Set(data.paths || []);
        const rerender = () => void window.rustProxyRefresh?.manual?.("metrics-history");
        explorerList(data, map, rerender);
        renderChips(map, rerender);
        const target = byId("mh-explorer-charts");
        if (!state.selected.length) { target.replaceChildren(); context.status(`${(data.paths || []).length} ${tr("metricsHistoryMetricsAvailable", "metrics available")}`); return; }
        const items = state.selected;
        const pick = item => p => item.rate ? p.rate(item.path) : p.raw(item.path);
        const charts = Array.from({ length: chartCount() }, (_, index) => items.filter(item => item.chart === index + 1)).filter(group => group.length).map(group => {
            const colors = group.map(item => items.indexOf(item));
            return group.length === 1
                ? { title: `${readable(group[0].path, map)}${group[0].rate ? ` (${tr("metricsHistoryPerSecond", "per second")})` : ""}`, kind: guessKind(group[0].path, group[0].rate),
                    colors, values: [[parts(group[0].path).at(-1), pick(group[0])]] }
                : { title: group.map(item => parts(item.path).at(-1)).join(" / "), kind: guessKind(group[0].path, group[0].rate), noGhost: true, colors,
                    kinds: group.map(item => guessKind(item.path, item.rate)),
                    values: group.map(item => [readable(item.path, map).split(" / ").slice(-2).join(" / "), pick(item)]) };
        });
        const definition = { title: ["metricsHistoryTabExplorer", "Explorer"], subtitle: "", paths: items.map(item => item.path), groups: [{ title: "", charts }], kpis: () => [] };
        await renderDefinition(definition, context, target, byId("mh-explorer-kpis"));
        const missing = items.filter(item => !available.has(item.path));
        if (missing.length) target.prepend(el("p", `${tr("metricsHistoryMissing", "Not present in the latest samples")}: ${missing.map(item => readable(item.path, map)).join(", ")}`, "fine"));
        for (const heading of target.querySelectorAll(".mh-proxy-group > h3")) heading.remove();
    }
    let wired = false;
    function wire() {
        if (wired) return; wired = true;
        const rerender = () => void window.rustProxyRefresh?.manual?.("metrics-history");
        const selectedPanel = byId("mh-selected-panel");
        if (selectedPanel) {
            selectedPanel.open = state.selectedOpen;
            selectedPanel.addEventListener("toggle", () => {
                if (selectedPanel.open === state.selectedOpen) return;
                state.selectedOpen = selectedPanel.open;
                save();
            });
        }
        let timer = null;
        byId("mh-explorer-search")?.addEventListener("input", event => {
            state.search = event.target.value;
            clearTimeout(timer);
            timer = setTimeout(() => { if (catalogCache.data) explorerList(catalogCache.data, names(catalogCache.data), rerender); }, 150);
        });
        byId("mh-explorer-one-chart")?.addEventListener("click", () => { for (const item of state.selected) item.chart = 1; save(); rerender(); });
        byId("mh-explorer-separate")?.addEventListener("click", () => { state.selected.forEach((item, index) => { item.chart = index + 1; }); save(); rerender(); });
        byId("mh-explorer-clear")?.addEventListener("click", () => { state.selected = []; save(); rerender(); });
        byId("mh-view-select")?.addEventListener("change", event => {
            const view = state.views?.find(item => item.id === event.target.value);
            delete byId("mh-view-name").dataset.edited;
            if (view) applyView(view); else { state.view = null; save(); }
            rerender();
        });
        byId("mh-view-name")?.addEventListener("input", event => {
            event.target.dataset.edited = "1";
            const view = currentView(), name = event.target.value.trim();
            byId("mh-view-save").disabled = !state.selected.length || !name || (view && name === view.name && sameMetrics(view) && (view.range ?? null) === help().range());
            byId("mh-view-new").disabled = !state.selected.length || !name || name === view?.name;
        });
        byId("mh-view-name")?.addEventListener("keydown", event => { if (event.key === "Enter" && !byId("mh-view-save").disabled) { event.preventDefault(); void saveView(false); } });
        byId("mh-view-save")?.addEventListener("click", () => void saveView(false));
        byId("mh-view-new")?.addEventListener("click", () => void saveView(true));
        byId("mh-view-link")?.addEventListener("click", () => void copyLink());
        byId("mh-view-delete")?.addEventListener("click", () => void deleteView());
    }
    async function render(tab, context) {
        wire();
        if (tab === "explorer") { await renderExplorer(context); return; }
        const rerender = () => void window.rustProxyRefresh?.manual?.("metrics-history");
        const data = await catalog(context.range, context.signal);
        if (!context.current()) return;
        const paths = data.paths || [];
        let definition;
        if (tab === "proxy") {
            renderPicker([], null, rerender); definition = proxyDefinition(paths);
            if (state.focus) { state.hidden.proxy = (state.hidden.proxy || []).filter(id => id !== state.focus); save(); }
        }
        else {
            const nodes = servers(paths);
            if (!nodes.length) {
                renderPicker([], null, rerender);
                head({ title: ["metricsHistoryTabServers", "Servers"], subtitle: "" });
                byId("mh-series-sections").hidden = true;
                byId("mh-series-groups").replaceChildren(el("p", tr("localMetricsNoData", "No saved history yet"), "card fine mh-list-empty"));
                context.status(help().stamp());
                return;
            }
            const choice = state.node === "*" && nodes.filter(item => item.docker).length > 1 ? "*" : nodes.some(item => item.id === state.node) ? state.node : nodes[0].id;
            renderPicker(nodes, choice, rerender);
            definition = choice === "rustproxy" ? hostDefinition(paths) : dockerDefinition(nodes, choice);
        }
        head(definition);
        const shown = renderSections(tab === "proxy" ? "proxy" : `servers:${definition.groups.map(group => group.id).join(",")}`, definition, rerender);
        await renderDefinition(shown, context, byId("mh-series-groups"), null);
        if (state.focus && context.current()) {
            byId("mh-series-groups").querySelector(`[data-section="${state.focus}"]`)?.scrollIntoView({ block: "start" });
            state.focus = null;
        }
    }
    return { render, focus: section => { state.focus = section; } };
})();
