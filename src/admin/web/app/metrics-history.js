window.rustProxyMetricsHistory = (() => {
    "use strict";
    const ranges = [3600, 21600, 86400, 604800, 2592000, 7776000, 31536000];
    const kinds = ["vhost", "backend", "web", "cache_domain"];
    const tabs = ["objects", "proxy", "servers", "explorer"];
    const seriesTabs = ["proxy", "servers", "explorer"];
    const settingKey = { vhost: "vhosts", backend: "backends", web: "web", docker: "docker", cache_domain: "cache_domains" };
    const filters = [
        { id: "all", label: ["metricsHistoryFilterAll", "All"] },
        { id: "vhost", label: ["metricsHistoryFilterVhosts", "Vhosts"], kind: "vhost", docker: false },
        { id: "service", label: ["metricsHistoryFilterServices", "Docker services"], kind: "vhost", docker: true },
        { id: "web", label: ["metricsHistoryFilterWeb", "Web Services"], kind: "web" },
        { id: "backend", label: ["metricsHistoryFilterBackends", "Backends"], kind: "backend" },
        { id: "domain", label: ["metricsHistoryFilterDomains", "Cache domains"], kind: "cache_domain" },
    ];
    const typeLabel = {
        vhost: ["metricsHistoryTypeVhost", "Vhost"], service: ["metricsHistoryTypeService", "Docker service"],
        web: ["metricsHistoryTypeWeb", "Web Service"], backend: ["metricsHistoryTypeBackend", "Backend pool"],
        cache_domain: ["metricsHistoryTypeDomain", "Cache domain"],
    };
    const cacheCounters = ["cache_hits", "cache_misses", "cache_bypasses", "cache_saved_bytes"];
    const transformCounters = ["transform_applied", "transform_saved_bytes"];
    const storeCounters = ["cache_store_saved_bytes", "cache_hit_encoded", "cache_hit_decoded"];
    const hasStore = item => storeCounters.some(name => finite(item?.[name]) !== null && finite(item?.[name]) > 0);
    const hasCache = item => finite(item?.cache_hits) !== null || finite(item?.cache_misses) !== null || finite(item?.cache_bypasses) !== null;
    const hasTransform = item => finite(item?.transform_applied) !== null;
    const splitDomain = id => { const index = id.indexOf("/"); return index < 0 ? [id, ""] : [id.slice(0, index), id.slice(index + 1)]; };
    const hitRatio = (hits, misses) => hits === null && misses === null ? null : (hits ?? 0) + (misses ?? 0) > 0 ? (hits ?? 0) / ((hits ?? 0) + (misses ?? 0)) * 100 : null;
    const maxCompared = 4;
    const storageKey = "rustproxy.metricsHistory";
    const tr = (key, fallback) => typeof t === "function" && t(key) !== key ? t(key) : fallback;
    const byId = id => document.getElementById(id);
    const settings = () => typeof envelope !== "undefined" ? envelope?.config?.local_metrics : null;
    const enabled = () => settings()?.enabled === true;
    const collecting = kind => enabled() && settings()?.entities?.[settingKey[kind]] === true;
    const anyCollecting = () => kinds.some(collecting);
    const now = () => Math.floor(Date.now() / 1000);
    const finite = value => typeof value === "number" && Number.isFinite(value) ? value : null;
    const statCell = value => Array.isArray(value)
        ? { min: finite(value[0]), avg: finite(value[1]), max: finite(value[2]), last: finite(value[3]) }
        : value && typeof value === "object" ? value : finite(value);
    const high = value => value && typeof value === "object" ? finite(value.max) : finite(value);
    const mean = value => value && typeof value === "object" ? finite(value.avg) : finite(value);
    function mergeCell(current, value) {
        if (current === undefined || current === null) return value;
        if (value === null) return current;
        if (typeof current !== "object" || typeof value !== "object") return value;
        const pick = (a, b, choose) => a === null ? b : b === null ? a : choose(a, b);
        return { min: pick(current.min, value.min, Math.min), max: pick(current.max, value.max, Math.max),
            avg: pick(current.avg, value.avg, (a, b) => (a + b) / 2), last: value.last ?? current.last };
    }
    const state = {
        tab: null, range: 86400, comparePrevious: false, filter: "all", search: "", selected: null, compared: [],
        topSort: "requests", summaries: new Map(), generation: 0, controller: null, loadedAt: null,
    };
    try {
        const saved = JSON.parse(localStorage.getItem(storageKey) || "{}");
        if (ranges.includes(saved.range)) state.range = saved.range;
        if (typeof saved.selected === "string") state.selected = saved.selected;
        state.comparePrevious = saved.comparePrevious === true;
        if (filters.some(filter => filter.id === saved.filter)) state.filter = saved.filter;
        if (tabs.includes(saved.tab)) state.tab = saved.tab;
    } catch { }
    const save = () => {
        try {
            localStorage.setItem(storageKey, JSON.stringify({ range: state.range, selected: state.selected,
                comparePrevious: state.comparePrevious, filter: state.filter, tab: state.tab }));
        } catch { }
    };
    const duration = value => window.rustProxyLocalPanelHistory?.duration?.(value) || `${value} s`;
    const retention = () => Math.min(31536000, (Number(settings()?.retention_hours) || 24) * 3600);
    const availableRanges = () => {
        const limit = retention();
        return [...new Set([...ranges.filter(value => value <= limit), limit])].sort((a, b) => a - b);
    };
    const rate = value => value === null ? "-" : `${fmt(value, value < 10 ? 2 : 1)}/s`;
    const count = value => value === null ? "-" : value >= 1e6 ? `${fmt(value / 1e6, 2)} M` : value >= 1e4 ? `${fmt(value / 1e3, 1)} k` : fmt(value);
    const size = value => value === null ? "-" : bytes(value);
    const percent = value => value === null ? "-" : `${fmt(value, 1)} %`;

    function objectsFrom(kind, data, vhostCatalog = null) {
        const config = typeof envelope !== "undefined" ? envelope?.config : null;
        if (kind === "cache_domain") {
            const vhosts = new Map((vhostCatalog || []).map(entry => [entry.id, entry]));
            return (data?.items || []).map(item => {
                const [vhost, domain] = splitDomain(item.id);
                const owner = vhosts.get(vhost);
                const spark = sparkValues(kind, item.spark || [], data.spark_step_seconds || 3600);
                return { key: `${kind}:${item.id}`, kind, id: item.id, vhost, domain, docker: false, type: kind,
                    removed: vhosts.size > 0 && !owner, label: domain || item.id, owner: owner?.label || vhost, item, spark, hosts: [domain],
                    value: percent(hitRatio(finite(item.cache_hits), finite(item.cache_misses))) };
            });
        }
        const catalog = new Map((data?.catalog || []).map(entry => [entry.id, entry]));
        const names = new Map();
        if (kind === "web") for (const service of config?.web_services || []) names.set(service.id, service.name || service.id);
        if (kind === "docker") for (const agent of config?.docker_agents?.agents || []) names.set(agent.id, agent.name || agent.id);
        return (data?.items || []).map(item => {
            const entry = catalog.get(item.id);
            const docker = kind === "vhost" || kind === "backend" ? entry ? entry.docker === true : item.id.startsWith("docker-") : false;
            const type = kind === "vhost" ? docker ? "service" : "vhost" : kind;
            const removed = (kind === "vhost" || kind === "backend") && !entry && catalog.size > 0;
            const label = entry?.label || names.get(item.id) || item.id;
            const spark = sparkValues(kind, item.spark || [], data.spark_step_seconds || 3600);
            return { key: `${kind}:${item.id}`, kind, id: item.id, docker, type, removed, label, item, spark, hosts: entry?.hosts || [],
                value: kind === "docker" ? percent(mean(item.cpu_percent)) : count(finite(item.requests)) };
        });
    }
    function sparkValues(kind, points, step) {
        if (kind === "docker") return points.map(point => finite(point[2]) ?? 0);
        const values = [];
        for (let i = 1; i < points.length; i++) {
            const previous = finite(points[i - 1][1]), current = finite(points[i][1]);
            const elapsed = Math.max(step, points[i][0] - points[i - 1][0]);
            values.push(previous !== null && current !== null && current >= previous ? (current - previous) / elapsed : 0);
        }
        return values;
    }
    function sparkPath(values, width = 64, height = 18) {
        if (values.length < 2) return `M0 ${height - 1} H${width}`;
        const peak = Math.max(...values, 1e-9);
        return values.map((value, index) => `${index ? "L" : "M"}${(index * width / (values.length - 1)).toFixed(1)} ${(height - 1 - value / peak * (height - 3)).toFixed(1)}`).join(" ");
    }
    function sparkSvg(values, cls = "") {
        const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
        svg.setAttribute("viewBox", "0 0 64 18"); svg.setAttribute("aria-hidden", "true");
        svg.classList.add("mh-spark"); if (cls) svg.classList.add(cls);
        const path = document.createElementNS("http://www.w3.org/2000/svg", "path");
        path.setAttribute("d", sparkPath(values)); svg.append(path);
        return svg;
    }
    const allObjects = () => kinds.flatMap(kind => state.summaries.get(kind)?.objects || []);
    const find = key => allObjects().find(object => object.key === key) || null;
    function matchesFilter(object, filterId = state.filter) {
        const filter = filters.find(item => item.id === filterId);
        if (!filter || filter.id === "all") return object.kind !== "cache_domain";
        return object.kind === filter.kind && (filter.docker === undefined || object.docker === filter.docker);
    }
    function visibleObjects() {
        const query = state.search.trim().toLowerCase();
        return allObjects().filter(object => matchesFilter(object)
            && (!query || object.label.toLowerCase().includes(query) || object.id.toLowerCase().includes(query)));
    }

    async function loadSummaries(signal) {
        const active = kinds.filter(collecting);
        const results = await Promise.all(active.map(kind =>
            api(`/api/metrics/local/entities/summary?kind=${kind}&seconds=${state.range}`, { signal })
                .then(data => [kind, data]).catch(error => { if (signal?.aborted) throw error; return [kind, null]; })));
        const vhostCatalog = results.find(([kind, data]) => kind === "vhost" && data)?.[1]?.catalog || null;
        state.summaries = new Map(results.filter(([, data]) => data).map(([kind, data]) => [kind, { data, objects: objectsFrom(kind, data, vhostCatalog) }]));
    }
    async function loadSeries(object, seconds, signal, step = 0, until = null) {
        const query = new URLSearchParams({ kind: object.kind, id: object.id, seconds: String(Math.max(60, seconds)), step: String(step) });
        if (until !== null) query.set("until", String(until));
        return api(`/api/metrics/local/entities?${query}`, { signal });
    }
    async function fetchSeries(object, compared, start, end, signal, step = 0, until = null) {
        const seconds = end - start;
        const main = await loadSeries(object, seconds, signal, step, until);
        const used = Number(main.step_seconds) || step;
        const others = await Promise.all(compared.map(key => loadSeries(find(key), seconds, signal, used, until)));
        let previous = null;
        if (state.comparePrevious && !compared.length && state.range * 2 <= retention()) {
            const before = await loadSeries(object, seconds + used, signal, used, end - state.range);
            const shifted = { ...before, step_seconds: used, rows: (before.rows || []).map(row => [row[0] + state.range, ...row.slice(1)]) };
            previous = grid(shifted, start, end);
        }
        return [{ object, grid: grid(main, start, end), previous },
            ...others.map((result, index) => ({ object: find(compared[index]), grid: grid(result, start, end) }))];
    }
    function grid(result, start, end) {
        const step = Number(result.step_seconds) || 60;
        const column = name => result.columns.indexOf(name);
        const counters = ["requests", "errors", "bytes_in", "bytes_out", "duration_us", ...cacheCounters, ...transformCounters, ...storeCounters];
        const gauges = ["active", "latency_ms", "cpu_percent", "memory_bytes", "rx_bytes_per_second", "tx_bytes_per_second"];
        const buckets = new Map();
        for (const row of result.rows || []) {
            const key = Math.floor(row[0] / step);
            const bucket = buckets.get(key) || {};
            for (const name of counters) { const v = finite(row[column(name)]); if (v !== null) bucket[name] = v; }
            for (const name of gauges) { const v = statCell(row[column(name)]); if (v !== null) bucket[name] = mergeCell(bucket[name], v); }
            buckets.set(key, bucket);
        }
        const first = Math.floor(start / step) + 1, last = Math.floor(end / step);
        const keys = [...buckets.keys()];
        const firstData = keys.length ? Math.min(...keys) : Infinity;
        const out = [];
        const carry = {};
        let previous = null;
        for (let key = first; key <= last; key++) {
            const bucket = buckets.get(key);
            const point = { at: key * step + step, rates: {}, gauges: {} };
            if (key < firstData) { for (const name of counters) point.rates[name] = null; for (const name of gauges) point.gauges[name] = null; out.push(point); continue; }
            for (const name of gauges) {
                if (bucket && bucket[name] !== undefined) carry[name] = bucket[name];
                point.gauges[name] = carry[name] ?? null;
            }
            const current = {};
            for (const name of counters) current[name] = bucket?.[name] ?? previous?.[name] ?? null;
            for (const name of counters) {
                const a = previous?.[name], b = current[name];
                point.rates[name] = a == null || b == null ? null : (b >= a ? b - a : b) / step;
            }
            point.latencyFromCounters = point.rates.requests > 0 && point.rates.duration_us !== null
                ? point.rates.duration_us / point.rates.requests / 1000 : null;
            previous = current;
            out.push(point);
        }
        return { step, points: out };
    }
    function cacheCharts(item = null) {
        return [
            ...(hasStore(item) ? [
                { title: ["entityHistoryStoreHits", "Stored compression: HITs per second"], kind: "rate", values: [[tr("entityHistoryStoreEncoded", "Sent compressed"), p => p.rates.cache_hit_encoded], [tr("entityHistoryStoreDecoded", "Decoded"), p => p.rates.cache_hit_decoded]] },
                { title: ["entityHistoryStoreSaved", "Memory saved by stored compression"], kind: "bytes-rate", values: [[tr("metricsHistorySavedShort", "Saved"), p => p.rates.cache_store_saved_bytes]] },
            ] : []),
            { title: ["entityHistoryCacheRates", "Cache HIT / MISS / BYPASS per second"], kind: "rate", values: [["HIT", p => p.rates.cache_hits], ["MISS", p => p.rates.cache_misses], ["BYPASS", p => p.rates.cache_bypasses]] },
            { title: ["metricsHistoryHitRatio", "Hit ratio"], kind: "percent", values: [["HIT %", p => hitRatio(p.rates.cache_hits, p.rates.cache_misses)]] },
            { title: ["entityHistoryCacheSaved", "Backend bytes saved by cache"], kind: "bytes-rate", values: [[tr("metricsHistorySavedShort", "Saved"), p => p.rates.cache_saved_bytes]] },
        ];
    }
    function chartDefinitions(type, item = null) {
        if (type === "cache_domain") return cacheCharts(item);
        const extra = [
            ...(type !== "backend" && type !== "web" && hasCache(item) ? cacheCharts(item) : []),
            ...(type !== "backend" && type !== "web" && hasTransform(item) ? [
                { title: ["entityHistoryTransform", "Transformations applied per second"], kind: "rate", values: [[tr("metricsHistoryApplied", "Applied"), p => p.rates.transform_applied]] },
                { title: ["entityHistoryTransformSaved", "Bytes saved by transformations"], kind: "bytes-rate", values: [[tr("metricsHistorySavedShort", "Saved"), p => p.rates.transform_saved_bytes]] },
            ] : []),
        ];
        if (type === "web") return [
            { title: ["entityHistoryRequests5xx", "Requests / 5xx per second"], kind: "rate", values: [[tr("metricsHistoryRequests", "Requests"), p => p.rates.requests], ["5xx", p => p.rates.errors]] },
            { title: ["entityHistoryBody", "Response body bytes"], kind: "bytes-rate", values: [["OUT", p => p.rates.bytes_out]] },
            { title: ["entityHistoryHeaderLatency", "Average time to headers"], kind: "ms", values: [["ms", p => p.latencyFromCounters]] },
            { title: ["entityHistoryActiveHeaders", "Waiting for headers"], kind: "count", values: [[tr("metricsHistoryActive", "Active"), p => p.gauges.active]] },
        ];
        return [
            { title: ["entityHistoryRequests", "Requests / errors per second"], kind: "rate", values: [[tr("metricsHistoryRequests", "Requests"), p => p.rates.requests], [tr("metricsHistoryErrors", "Errors"), p => p.rates.errors]] },
            { title: ["entityHistoryTraffic", "Traffic in / out"], kind: "bytes-rate", values: [["IN", p => p.rates.bytes_in], ["OUT", p => p.rates.bytes_out]] },
            { title: ["entityHistoryActive", "Active requests"], kind: "count", values: [[tr("metricsHistoryActive", "Active"), p => p.gauges.active]] },
            { title: type === "backend" ? ["entityHistoryLatencyProbe", "Probe latency"] : ["entityHistoryLatencyP95", "Latency p95"], kind: "ms", values: [["ms", p => p.gauges.latency_ms]] },
            ...extra,
        ];
    }
    function buildPlots(series) {
        const [main, ...others] = series;
        const definitions = chartDefinitions(main.object.type, main.object.item);
        return definitions.map(definition => {
            const title = tr(...definition.title);
            if (others.length) {
                const pick = definition.kind === "bytes-rate" && definition.values.length > 1 ? definition.values[1][1] : definition.values[0][1];
                return { title, fallback: title, kind: definition.kind, names: series.map(entry => entry.object.label),
                    rows: main.grid.points.map((point, index) => ({ at: point.at, values: series.map(entry => {
                        const other = entry.grid.points[index]; return other ? statCell(pick(other)) : null; }) })) };
            }
            const names = definition.values.map(([name]) => name);
            const rows = main.grid.points.map((point, index) => {
                const values = definition.values.map(([, pick]) => statCell(pick(point)));
                if (main.previous) values.push(statCell(definition.values[0][1](main.previous.points[index] || { gauges: {}, rates: {} })));
                return { at: point.at, values };
            });
            if (main.previous) names.push(`${definition.values[0][0]} / ${tr("metricsHistoryPrevious", "previous period")}`);
            return { title, fallback: title, kind: definition.kind, names, rows, dashed: main.previous ? [names.length - 1] : [] };
        });
    }
    function totals(grid) {
        const sum = name => grid.points.reduce((total, point) => total + (point.rates[name] ?? 0) * grid.step, 0);
        const max = pick => grid.points.reduce((peak, point) => Math.max(peak, high(pick(point)) ?? -Infinity), -Infinity);
        const has = pick => grid.points.some(point => high(pick(point)) !== null);
        const peak = pick => has(pick) ? max(pick) : null;
        const avg = pick => { const values = grid.points.map(point => mean(pick(point))).filter(value => value !== null); return values.length ? values.reduce((a, b) => a + b, 0) / values.length : null; };
        const requests = sum("requests");
        return { requests, errors: sum("errors"), out: sum("bytes_out"), in: sum("bytes_in"),
            hits: sum("cache_hits"), misses: sum("cache_misses"), bypasses: sum("cache_bypasses"), saved: sum("cache_saved_bytes"),
            transformApplied: sum("transform_applied"), transformSaved: sum("transform_saved_bytes"),
            peakRate: peak(p => p.rates.requests), active: peak(p => p.gauges.active), latency: peak(p => p.gauges.latency_ms ?? p.latencyFromCounters),
            cpuAvg: avg(p => p.gauges.cpu_percent), cpuPeak: peak(p => p.gauges.cpu_percent), memory: peak(p => p.gauges.memory_bytes),
            rx: peak(p => p.gauges.rx_bytes_per_second), tx: peak(p => p.gauges.tx_bytes_per_second), containers: peak(p => p.gauges.active),
            seconds: grid.points.length * grid.step };
    }
    function kpis(type, current, previous) {
        const delta = (a, b, mode = "relative") => {
            if (!previous || a === null || b === null || !Number.isFinite(a) || !Number.isFinite(b)) return null;
            if (mode === "points") return Math.abs(a - b) < 0.05 ? "0 pp" : `${a - b >= 0 ? "+" : "−"}${fmt(Math.abs(a - b), 1)} pp`;
            if (b === 0) return a === 0 ? "0 %" : null;
            const change = (a - b) / b * 100;
            return `${change >= 0 ? "+" : "−"}${fmt(Math.abs(change), 1)} %`;
        };
        const errorRate = x => x.requests > 0 ? x.errors / x.requests * 100 : null;
        const p = previous || {};
        const ratioOf = x => hitRatio(x.hits ?? null, x.misses ?? null);
        const cacheTiles = [
            [tr("metricsHistoryHitRatio", "Hit ratio"), percent(ratioOf(current)), delta(ratioOf(current), ratioOf(p), "points")],
            ["HIT", count(current.hits ?? null), delta(current.hits, p.hits)],
            ["MISS", count(current.misses ?? null), delta(current.misses, p.misses)],
            ["BYPASS", count(current.bypasses ?? null), delta(current.bypasses, p.bypasses)],
            [tr("metricsHistoryCacheSaved", "Saved by cache"), size(current.saved ?? null), delta(current.saved, p.saved)],
        ];
        if (type === "cache_domain") return [[tr("metricsHistoryCacheDecisions", "Cache decisions"), count(current.requests), delta(current.requests, p.requests)], ...cacheTiles];
        const extra = [
            ...(current.cache ? cacheTiles.slice(0, 1).concat([cacheTiles[4]]) : []),
            ...(current.transform ? [[tr("metricsHistoryTransformSaved", "Saved by transformations"), size(current.transformSaved ?? null), delta(current.transformSaved, p.transformSaved)]] : []),
        ];
        return [
            [tr("metricsHistoryRequests", "Requests"), count(current.requests), delta(current.requests, p.requests)],
            [tr("metricsHistoryAverage", "Average"), rate(current.seconds ? current.requests / current.seconds : null), delta(current.requests, p.requests)],
            [tr("metricsHistoryPeak", "Peak"), rate(current.peakRate), delta(current.peakRate, p.peakRate)],
            [tr("metricsHistoryErrorRate", "Errors"), percent(errorRate(current)), delta(errorRate(current), errorRate(p), "points")],
            [type === "web" ? tr("metricsHistoryBody", "Body bytes") : tr("metricsHistoryOut", "Traffic out"), size(current.out), delta(current.out, p.out)],
            [type === "backend" ? tr("metricsHistoryProbe", "Probe latency peak") : type === "web" ? tr("metricsHistoryHeaders", "Time to headers peak") : tr("metricsHistoryP95", "p95 peak"),
                current.latency === null ? "-" : `${fmt(current.latency, current.latency < 10 ? 1 : 0)} ms`, delta(current.latency, p.latency)],
            ...extra,
        ];
    }

    function renderRanges() {
        const target = byId("mh-ranges"); if (!target) return;
        const options = availableRanges();
        if (!options.includes(state.range)) state.range = options.filter(value => value <= state.range).at(-1) || options[0];
        target.replaceChildren(...options.map(value => {
            const button = el("button", duration(value), "mh-range"); button.type = "button"; button.dataset.uiIconName = "none";
            button.setAttribute("aria-pressed", String(value === state.range));
            button.addEventListener("click", () => { if (state.range === value) return; state.range = value; save(); void reload(); });
            return button;
        }));
        const compare = byId("mh-compare-previous");
        if (compare) { compare.checked = state.comparePrevious; compare.disabled = state.range * 2 > retention(); }
    }
    function renderFilters() {
        const target = byId("mh-filters"); if (!target) return;
        const objects = allObjects();
        const available = filters.filter(filter => filter.id === "all" || collecting(filter.kind));
        if (!available.some(filter => filter.id === state.filter)) state.filter = "all";
        target.replaceChildren(...available.map(filter => {
            const button = el("button", undefined, "mh-filter"); button.type = "button"; button.dataset.uiIconName = "none";
            button.setAttribute("aria-pressed", String(filter.id === state.filter));
            button.append(document.createTextNode(tr(...filter.label)), el("b", String(objects.filter(object => matchesFilter(object, filter.id)).length)));
            button.addEventListener("click", () => { state.filter = filter.id; save(); renderExplorer(); renderTop(); });
            return button;
        }));
    }
    function renderExplorer() {
        renderFilters();
        const list = byId("mh-list"); if (!list) return;
        const objects = visibleObjects();
        const groups = new Map();
        for (const object of objects) {
            const group = object.removed ? tr("entityHistoryGroupRemoved", "Removed") : tr(...typeLabel[object.type]);
            if (!groups.has(group)) groups.set(group, []);
            groups.get(group).push(object);
        }
        const nodes = [];
        for (const [group, items] of groups) {
            nodes.push(el("div", group, "mh-group small-label"));
            for (const object of items.sort((a, b) => (b.item.requests ?? 0) - (a.item.requests ?? 0) || a.label.localeCompare(b.label))) {
                const button = el("button", undefined, "mh-object"); button.type = "button"; button.dataset.uiIconName = "none";
                button.setAttribute("aria-pressed", String(object.key === state.selected));
                const text = el("span", undefined, "mh-object-text");
                text.append(el("b", object.label), el("small", object.kind === "cache_domain" ? object.owner : object.id));
                if (state.compared.includes(object.key)) button.classList.add("is-compared");
                button.append(text, sparkSvg(object.spark), el("span", object.value, "mh-object-value"));
                button.addEventListener("click", () => select(object.key));
                nodes.push(button);
            }
        }
        if (!nodes.length) nodes.push(el("p", tr("metricsHistoryNoObjects", "No stored activity in this range."), "fine mh-list-empty"));
        list.replaceChildren(...nodes);
        const disabled = kinds.filter(kind => !collecting(kind));
        const note = byId("mh-disabled");
        if (note) {
            note.hidden = disabled.length === 0;
            note.replaceChildren();
            if (disabled.length) {
                const names = disabled.map(kind => tr(...({ vhost: ["localMetricsEntityVhosts", "Vhost traffic"], backend: ["localMetricsEntityBackends", "Backend pools"], web: ["localMetricsEntityWeb", "Web Services"], cache_domain: ["localMetricsEntityCacheDomains", "Cache per domain"] }[kind]))).join(", ");
                const link = el("button", tr("metricsHistoryEnable", "Enable in settings"), "quiet mh-link"); link.type = "button";
                link.addEventListener("click", openSettings);
                note.append(document.createTextNode(`${tr("metricsHistoryNotCollected", "Not collected")}: ${names}. `), link);
            }
        }
    }
    function renderTop() {
        const body = byId("mh-top-body"); if (!body) return;
        const sortKey = state.topSort;
        const value = object => sortKey === "errors" ? object.item.errors ?? -1 : sortKey === "out" ? object.item.bytes_out ?? -1 : object.item.requests ?? -1;
        const rows = allObjects().filter(object => matchesFilter(object)).sort((a, b) => value(b) - value(a)).slice(0, 10);
        body.replaceChildren(...rows.map(object => {
            const row = el("tr"); row.tabIndex = 0;
            if (object.key === state.selected) row.classList.add("is-selected");
            const nameCell = el("td"); const name = el("button", object.label, "mh-top-name"); name.type = "button"; name.dataset.uiIconName = "none";
            name.addEventListener("click", () => select(object.key)); nameCell.append(name);
            const errors = object.item.requests > 0 && object.item.errors !== null ? object.item.errors / object.item.requests * 100 : null;
            const trend = el("td"); trend.append(sparkSvg(object.spark, "mh-spark-accent"));
            row.append(nameCell, el("td", tr(...typeLabel[object.type]), "mh-muted"), el("td", count(object.item.requests ?? null), "mh-num"),
                el("td", percent(errors), "mh-num"), el("td", size(object.item.bytes_out ?? null), "mh-num"),
                el("td", high(object.item.active) === null ? "-" : fmt(high(object.item.active)), "mh-num"), trend);
            return row;
        }));
        byId("mh-top-empty").hidden = rows.length > 0;
    }
    function domainsOf(object) {
        if (!object) return [];
        const vhost = object.kind === "cache_domain" ? object.vhost : object.kind === "vhost" ? object.id : null;
        if (vhost === null) return [];
        return (state.summaries.get("cache_domain")?.objects || []).filter(item => item.vhost === vhost);
    }
    function renderDomains(object) {
        const card = byId("mh-domains"), body = byId("mh-domains-body");
        if (!card || !body) return;
        const domains = domainsOf(object);
        card.hidden = domains.length === 0;
        if (!domains.length) { body.replaceChildren(); return; }
        const title = byId("mh-domains-title");
        if (title) title.textContent = `${tr("metricsHistoryDomainsTitle", "Cache per domain")}: ${object.kind === "cache_domain" ? object.owner : object.label}`;
        body.replaceChildren(...domains.sort((a, b) => (b.item.requests ?? 0) - (a.item.requests ?? 0)).map(domain => {
            const item = domain.item;
            const row = el("tr"); if (domain.key === state.selected) row.classList.add("is-selected");
            const nameCell = el("td"); const name = el("button", domain.label, "mh-top-name"); name.type = "button"; name.dataset.uiIconName = "none";
            name.addEventListener("click", () => select(domain.key)); nameCell.append(name);
            const trend = el("td"); trend.append(sparkSvg(domain.spark, "mh-spark-accent"));
            row.append(nameCell, el("td", count(finite(item.requests)), "mh-num"), el("td", count(finite(item.cache_hits)), "mh-num"),
                el("td", count(finite(item.cache_misses)), "mh-num"), el("td", count(finite(item.cache_bypasses)), "mh-num"),
                el("td", percent(hitRatio(finite(item.cache_hits), finite(item.cache_misses))), "mh-num"), el("td", size(finite(item.cache_saved_bytes)), "mh-num"), trend);
            return row;
        }));
    }
    function renderHead(object) {
        byId("mh-title").textContent = object ? object.label : tr("metricsHistoryPick", "Select an object");
        const type = byId("mh-type"); type.hidden = !object; if (object) type.textContent = tr(...typeLabel[object.type]);
        byId("mh-sub").textContent = object ? `${object.kind === "cache_domain" ? `${object.owner} / ${object.domain}` : object.id} / ${tr("metricsHistoryDataFrom", "data from")} ${new Date(object.item.first_at * 1000).toLocaleString(typeof locale === "function" ? locale() : undefined, { dateStyle: "short", timeStyle: "short" })}` : "";
        byId("mh-open-tab").disabled = !object;
        const add = byId("mh-add-compare");
        add.disabled = !object || state.compared.length >= maxCompared - 1;
        const chips = byId("mh-compare-chips");
        chips.hidden = state.compared.length === 0;
        chips.replaceChildren(...state.compared.map((key, index) => {
            const other = find(key);
            const chip = el("span", undefined, `mh-chip local-panel-history-series-${index + 1}`);
            const remove = el("button", "×", "quiet"); remove.type = "button";
            remove.setAttribute("aria-label", `${tr("metricsHistoryRemoveCompare", "Remove from comparison")}: ${other?.label || key}`);
            remove.addEventListener("click", () => { state.compared = state.compared.filter(item => item !== key); void loadDetail(); });
            chip.append(el("i"), document.createTextNode(other?.label || key), remove);
            return chip;
        }));
    }
    async function loadDetail() {
        const object = find(state.selected);
        state.compared = state.compared.filter(key => { const other = find(key); return other && object && other.kind === object.kind && key !== object.key; });
        renderHead(object);
        renderExplorer();
        renderTop();
        const kpiTarget = byId("mh-kpis"), charts = byId("mh-charts");
        if (!object) { kpiTarget.replaceChildren(); charts.replaceChildren(); renderDomains(null); return; }
        const token = ++state.generation;
        state.controller?.abort();
        const controller = new AbortController(); state.controller = controller;
        const end = now(), start = end - state.range;
        try {
            const compared = [...state.compared];
            const series = await fetchSeries(object, compared, start, end, controller.signal);
            if (token !== state.generation) return;
            const mainGrid = series[0].grid, previous = series[0].previous;
            const current = totals(mainGrid), before = previous ? totals(previous) : null;
            for (const name of ["requests", "errors"]) if (finite(object.item[name]) !== null) current[name] = object.item[name];
            if (finite(object.item.bytes_out) !== null) current.out = object.item.bytes_out;
            if (finite(object.item.bytes_in) !== null) current.in = object.item.bytes_in;
            for (const [key, name] of [["hits", "cache_hits"], ["misses", "cache_misses"], ["bypasses", "cache_bypasses"], ["saved", "cache_saved_bytes"], ["transformApplied", "transform_applied"], ["transformSaved", "transform_saved_bytes"]])
                if (finite(object.item[name]) !== null) current[key] = object.item[name];
            current.cache = hasCache(object.item); current.transform = hasTransform(object.item);
            renderDomains(object);
            kpiTarget.replaceChildren(...kpis(object.type, current, before).map(([label, value, change]) => {
                const tile = el("div", undefined, "mh-kpi");
                tile.append(el("span", label), el("strong", value));
                if (change !== null) { const small = el("small", `${change} ${tr("metricsHistoryVsPrevious", "vs previous")}`); tile.append(small); }
                return tile;
            }));
            const context = [object.label, ...compared.map(key => find(key)?.label).filter(Boolean)].join(" / ");
            const plots = buildPlots(series).map((plot, index) => ({
                ...plot, start, end, step: mainGrid.step, context: `${context} / ${duration(state.range)}`,
                load: async (view, signal) => {
                    const detail = await fetchSeries(object, compared, view.start, view.end, signal, view.step, view.end);
                    return { rows: buildPlots(detail)[index].rows, step: detail[0].grid.step };
                },
            }));
            window.rustProxyLocalPanelHistory?.renderPlots(charts, plots, state.range);
            byId("mh-status").textContent = `${tr("localMetricsHistoryStep", "step")} ${duration(mainGrid.step)} / ${mainGrid.points.length} ${tr("localMetricsPoints", "points")} / ${new Date().toLocaleTimeString(typeof locale === "function" ? locale() : undefined, { hour: "2-digit", minute: "2-digit" })}`;
        } catch (error) {
            if (controller.signal.aborted || token !== state.generation) return;
            charts.replaceChildren(el("p", `${tr("localMetricsLoadError", "Cannot read saved history")}: ${error.message}`, "fine"));
            if (error.status === 401 && typeof lock === "function") lock();
        } finally {
            if (state.controller === controller) state.controller = null;
        }
    }
    function currentTab() { return state.tab || (anyCollecting() ? "objects" : "proxy"); }
    function renderTabs() {
        const tab = currentTab();
        for (const button of document.querySelectorAll("#mh-tabs [data-mh-tab]")) {
            const selected = button.dataset.mhTab === tab;
            button.setAttribute("aria-selected", String(selected)); button.tabIndex = selected ? 0 : -1;
        }
        byId("mh-series").hidden = tab !== "proxy" && tab !== "servers";
        byId("mh-explorer").hidden = tab !== "explorer";
        if (tab !== "objects") { byId("mh-layout").hidden = true; byId("mh-empty").hidden = true; }
        return tab;
    }
    function selectTab(tab) {
        if (currentTab() === tab) return;
        state.tab = tab; save();
        state.generation++; state.controller?.abort();
        void window.rustProxyRefresh?.manual?.("metrics-history");
    }
    function select(key) {
        if (state.selected === key) return;
        const object = find(key), previous = find(state.selected);
        if (previous && object && previous.kind !== object.kind) state.compared = [];
        state.selected = key; save();
        void loadDetail();
    }
    async function reload({ signal } = {}) {
        if (!isActive()) return;
        renderRanges();
        const empty = byId("mh-empty"), layout = byId("mh-layout");
        const tab = renderTabs();
        if (seriesTabs.includes(tab)) {
            empty.hidden = true; layout.hidden = true;
            const token = ++state.generation;
            state.controller?.abort();
            const controller = new AbortController(); state.controller = controller;
            signal?.addEventListener("abort", () => controller.abort(), { once: true });
            try {
                await window.rustProxyMetricsSeries?.render(tab, {
                    range: state.range, comparePrevious: state.comparePrevious && state.range * 2 <= retention(),
                    signal: controller.signal, current: () => token === state.generation,
                    status: text => { if (token === state.generation) byId("mh-status").textContent = text; },
                });
            } finally {
                if (state.controller === controller) state.controller = null;
            }
            return;
        }
        if (!anyCollecting()) { empty.hidden = false; layout.hidden = true; return; }
        empty.hidden = true; layout.hidden = false;
        try {
            await loadSummaries(signal);
        } catch (error) {
            if (signal?.aborted) return;
            throw error;
        }
        if (!find(state.selected)) {
            const first = allObjects().filter(object => matchesFilter(object)).sort((a, b) => (b.item.requests ?? 0) - (a.item.requests ?? 0))[0];
            state.selected = first?.key || null;
        }
        await loadDetail();
    }
    const isActive = () => typeof authenticated !== "undefined" && authenticated && typeof currentPanel !== "undefined" && currentPanel === "metrics-history";
    function openSettings() {
        setPanel("settings"); window.rustProxySettings?.select?.("local-metrics");
    }
    function openInTab() {
        const object = find(state.selected); if (!object) return;
        const target = object.kind === "web" ? ["web-server", "web-service-search"] : object.docker ? ["docker-vhosts", "docker-search"] : ["vhosts", "vhost-search"];
        setPanel(target[0]);
        const input = byId(target[1]);
        if (!input) return;
        input.value = object.kind === "cache_domain" ? object.vhost : object.docker ? object.hosts[0] || object.id : object.id;
        input.dispatchEvent(new Event("input", { bubbles: true }));
    }
    function renumberNav() {
        let index = 0;
        for (const item of document.querySelectorAll(".nav[data-panel]")) {
            if (item.hidden) continue;
            index++;
            const number = item.querySelector(":scope > span");
            if (number) number.textContent = String(index).padStart(2, "0");
        }
    }
    function sync() {
        const on = enabled();
        const nav = document.querySelector('.nav[data-panel="metrics-history"]');
        if (nav && nav.hidden === on) { nav.hidden = !on; }
        renumberNav();
        for (const [id, filter] of [["vhosts", "vhost"], ["web", "web"], ["docker", "service"]]) {
            const button = byId(`${id}-entity-history-button`);
            const kind = filters.find(item => item.id === filter).kind;
            if (button) button.hidden = id === "docker" ? !on : !collecting(kind);
        }
        for (const id of ["cache-metrics-button", "transform-metrics-button"]) { const button = byId(id); if (button) button.hidden = !on; }
        const loaded = typeof envelope !== "undefined" && envelope;
        if (loaded && !on && typeof currentPanel !== "undefined" && currentPanel === "metrics-history") setPanel("overview");
        window.rustProxyRefresh?.sync?.();
    }
    function openTab(tab, section = null) {
        if (!enabled() || !tabs.includes(tab)) return;
        state.tab = tab; save();
        if (section) window.rustProxyMetricsSeries?.focus?.(section);
        setPanel("metrics-history");
        renderTabs();
        void window.rustProxyRefresh?.manual?.("metrics-history");
    }
    function open(filter) {
        if (!enabled()) return;
        if (filter && filters.some(item => item.id === filter)) { state.filter = filter; state.tab = "objects"; }
        const object = find(state.selected);
        if (object && !matchesFilter(object)) state.selected = null;
        save();
        setPanel("metrics-history");
        renderTabs(); renderExplorer(); renderTop(); renderHead(find(state.selected));
        void window.rustProxyRefresh?.manual?.("metrics-history");
    }
    function init() {
        if (location.pathname === "/metrics-history" && /^[a-hjkmnp-z2-9]{8}$/.test(new URLSearchParams(location.search).get("v") || "")) state.tab = "explorer";
        byId("mh-search")?.addEventListener("input", event => { state.search = event.target.value; renderExplorer(); });
        byId("mh-compare-previous")?.addEventListener("change", event => {
            state.comparePrevious = event.target.checked; save();
            if (currentTab() === "objects") void loadDetail(); else void window.rustProxyRefresh?.manual?.("metrics-history");
        });
        for (const button of document.querySelectorAll("#mh-tabs [data-mh-tab]")) button.addEventListener("click", () => selectTab(button.dataset.mhTab));
        byId("mh-tabs")?.addEventListener("keydown", event => {
            if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") return;
            const index = tabs.indexOf(currentTab());
            const next = tabs[(index + (event.key === "ArrowRight" ? 1 : tabs.length - 1)) % tabs.length];
            selectTab(next); byId(`mh-tab-${next}`)?.focus(); event.preventDefault();
        });
        byId("mh-refresh")?.addEventListener("click", () => void window.rustProxyRefresh?.manual?.("metrics-history"));
        byId("mh-open-tab")?.addEventListener("click", openInTab);
        byId("mh-empty-settings")?.addEventListener("click", openSettings);
        byId("mh-add-compare")?.addEventListener("click", () => {
            const object = find(state.selected); if (!object) return;
            const candidates = allObjects().filter(other => other.kind === object.kind && other.key !== object.key && !state.compared.includes(other.key));
            const select = byId("mh-compare-pick");
            select.replaceChildren(...[el("option", tr("metricsHistoryComparePick", "Choose an object…")), ...candidates.map(other => {
                const option = el("option", other.label); option.value = other.key; return option; })]);
            select.firstChild.value = "";
            select.hidden = false; select.focus();
        });
        byId("mh-compare-pick")?.addEventListener("change", event => {
            const key = event.target.value; event.target.hidden = true;
            if (key && state.compared.length < maxCompared - 1) { state.compared.push(key); void loadDetail(); }
        });
        byId("mh-top-sort")?.addEventListener("change", event => { state.topSort = event.target.value; renderTop(); });
        for (const [id, filter] of [["vhosts", "vhost"], ["web", "web"], ["docker", "service"]])
            byId(`${id}-entity-history-button`)?.addEventListener("click", () => id === "docker" && !collecting("vhost") ? openTab("servers") : open(filter));
        byId("cache-metrics-button")?.addEventListener("click", () => openTab("proxy", "cache"));
        byId("transform-metrics-button")?.addEventListener("click", () => openTab("proxy", "transform"));
        window.rustProxyRefresh?.register?.("metrics-history", {
            interval: () => Math.max(60, Math.min(300, Math.round(state.range / 240))),
            active: () => isActive() && enabled(),
            run: async ({ signal }) => { await reload({ signal }); },
            onError: error => { if (error?.status !== 401) console.warn("Metrics history refresh failed:", error); },
        });
        sync();
    }
    if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", init, { once: true });
    else init();
    const helpers = { count, size, percent, rate, duration, finite, tr,
        tiles: (target, items) => target.replaceChildren(...items.map(([name, value, change]) => {
            const tile = el("div", undefined, "mh-kpi");
            tile.append(el("span", name), el("strong", value));
            if (change) tile.append(el("small", `${change} ${tr("metricsHistoryVsPrevious", "vs previous")}`));
            return tile;
        })),
        change: (a, b) => a === null || b === null || a === undefined || b === undefined ? null : b === 0 ? (a === 0 ? "0 %" : null) : `${(a - b) / b >= 0 ? "+" : "−"}${fmt(Math.abs((a - b) / b * 100), 1)} %`,
        stamp: () => new Date().toLocaleTimeString(typeof locale === "function" ? locale() : undefined, { hour: "2-digit", minute: "2-digit" }),
        save, collecting, range: () => state.range,
        setRange: seconds => {
            const options = availableRanges();
            const next = options.includes(seconds) ? seconds : options.filter(value => value <= seconds).at(-1) || options[0];
            if (next === state.range) return false;
            state.range = next; save(); renderRanges(); return true;
        } };
    return { sync, open, openTab, reload, helpers };
})();
