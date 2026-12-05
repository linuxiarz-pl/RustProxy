window.rustProxyMetricsHistory = (() => {
    "use strict";
    const ranges = [3600, 21600, 86400, 604800, 2592000];
    const kinds = ["vhost", "backend", "web", "docker"];
    const settingKey = { vhost: "vhosts", backend: "backends", web: "web", docker: "docker" };
    const filters = [
        { id: "all", label: ["metricsHistoryFilterAll", "All"] },
        { id: "vhost", label: ["metricsHistoryFilterVhosts", "Vhosts"], kind: "vhost", docker: false },
        { id: "service", label: ["metricsHistoryFilterServices", "Docker services"], kind: "vhost", docker: true },
        { id: "web", label: ["metricsHistoryFilterWeb", "Web Services"], kind: "web" },
        { id: "backend", label: ["metricsHistoryFilterBackends", "Backends"], kind: "backend" },
        { id: "host", label: ["metricsHistoryFilterHosts", "Docker hosts"], kind: "docker" },
    ];
    const typeLabel = {
        vhost: ["metricsHistoryTypeVhost", "Vhost"], service: ["metricsHistoryTypeService", "Docker service"],
        web: ["metricsHistoryTypeWeb", "Web Service"], backend: ["metricsHistoryTypeBackend", "Backend pool"],
        host: ["metricsHistoryTypeHost", "Docker host"],
    };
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
        if (saved.tab === "objects" || saved.tab === "proxy") state.tab = saved.tab;
    } catch { }
    const save = () => {
        try {
            localStorage.setItem(storageKey, JSON.stringify({ range: state.range, selected: state.selected,
                comparePrevious: state.comparePrevious, filter: state.filter, tab: state.tab }));
        } catch { }
    };
    const duration = value => window.rustProxyLocalPanelHistory?.duration?.(value) || `${value} s`;
    const retention = () => Math.min(2592000, (Number(settings()?.retention_hours) || 24) * 3600);
    const availableRanges = () => {
        const limit = retention();
        return [...new Set([...ranges.filter(value => value <= limit), limit])].sort((a, b) => a - b);
    };
    const rate = value => value === null ? "—" : `${fmt(value, value < 10 ? 2 : 1)}/s`;
    const count = value => value === null ? "—" : value >= 1e6 ? `${fmt(value / 1e6, 2)} M` : value >= 1e4 ? `${fmt(value / 1e3, 1)} k` : fmt(value);
    const size = value => value === null ? "—" : bytes(value);
    const percent = value => value === null ? "—" : `${fmt(value, 1)} %`;

    function objectsFrom(kind, data) {
        const config = typeof envelope !== "undefined" ? envelope?.config : null;
        const catalog = new Map((data?.catalog || []).map(entry => [entry.id, entry]));
        const names = new Map();
        if (kind === "web") for (const service of config?.web_services || []) names.set(service.id, service.name || service.id);
        if (kind === "docker") for (const agent of config?.docker_agents?.agents || []) names.set(agent.id, agent.name || agent.id);
        return (data?.items || []).map(item => {
            const entry = catalog.get(item.id);
            const docker = kind === "vhost" || kind === "backend" ? entry ? entry.docker === true : item.id.startsWith("docker-") : false;
            const type = kind === "vhost" ? docker ? "service" : "vhost" : kind === "docker" ? "host" : kind;
            const removed = (kind === "vhost" || kind === "backend") && !entry && catalog.size > 0;
            const label = entry?.label || names.get(item.id) || item.id;
            const spark = sparkValues(kind, item.spark || [], data.spark_step_seconds || 3600);
            return { key: `${kind}:${item.id}`, kind, id: item.id, docker, type, removed, label, item, spark, hosts: entry?.hosts || [],
                value: kind === "docker" ? percent(finite(item.cpu_percent)) : count(finite(item.requests)) };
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
        if (!filter || filter.id === "all") return true;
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
        state.summaries = new Map(results.filter(([, data]) => data).map(([kind, data]) => [kind, { data, objects: objectsFrom(kind, data) }]));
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
        const counters = ["requests", "errors", "bytes_in", "bytes_out", "duration_us"];
        const gauges = ["active", "latency_ms", "cpu_percent", "memory_bytes", "rx_bytes_per_second", "tx_bytes_per_second"];
        const buckets = new Map();
        for (const row of result.rows || []) {
            const key = Math.floor(row[0] / step);
            const bucket = buckets.get(key) || {};
            for (const name of counters) { const v = finite(row[column(name)]); if (v !== null) bucket[name] = v; }
            for (const name of gauges) { const v = finite(row[column(name)]); if (v !== null) bucket[name] = Math.max(bucket[name] ?? v, v); }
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
    function chartDefinitions(type) {
        if (type === "host") return [
            { title: ["entityHistoryCpu", "CPU (peak)"], kind: "percent", values: [["CPU", p => p.gauges.cpu_percent]] },
            { title: ["entityHistoryMemory", "Memory used (peak)"], kind: "bytes", values: [["RAM", p => p.gauges.memory_bytes]] },
            { title: ["entityHistoryNetwork", "Network RX / TX (peak)"], kind: "bytes-rate", values: [["RX", p => p.gauges.rx_bytes_per_second], ["TX", p => p.gauges.tx_bytes_per_second]] },
            { title: ["entityHistoryServiceRequests", "Requests to published services"], kind: "rate", values: [[tr("metricsHistoryRequests", "Requests"), p => p.rates.requests], [tr("metricsHistoryErrors", "Errors"), p => p.rates.errors]] },
        ];
        if (type === "web") return [
            { title: ["entityHistoryRequests5xx", "Requests / 5xx per second"], kind: "rate", values: [[tr("metricsHistoryRequests", "Requests"), p => p.rates.requests], ["5xx", p => p.rates.errors]] },
            { title: ["entityHistoryBody", "Response body bytes"], kind: "bytes-rate", values: [["OUT", p => p.rates.bytes_out]] },
            { title: ["entityHistoryHeaderLatency", "Average time to headers"], kind: "ms", values: [["ms", p => p.latencyFromCounters]] },
            { title: ["entityHistoryActiveHeaders", "Waiting for headers (peak)"], kind: "count", values: [[tr("metricsHistoryActive", "Active"), p => p.gauges.active]] },
        ];
        return [
            { title: ["entityHistoryRequests", "Requests / errors per second"], kind: "rate", values: [[tr("metricsHistoryRequests", "Requests"), p => p.rates.requests], [tr("metricsHistoryErrors", "Errors"), p => p.rates.errors]] },
            { title: ["entityHistoryTraffic", "Traffic in / out"], kind: "bytes-rate", values: [["IN", p => p.rates.bytes_in], ["OUT", p => p.rates.bytes_out]] },
            { title: ["entityHistoryActive", "Active requests (peak)"], kind: "count", values: [[tr("metricsHistoryActive", "Active"), p => p.gauges.active]] },
            { title: type === "backend" ? ["entityHistoryLatencyProbe", "Probe latency (peak)"] : ["entityHistoryLatencyP95", "Latency p95 (peak)"], kind: "ms", values: [["ms", p => p.gauges.latency_ms]] },
        ];
    }
    function buildPlots(series) {
        const [main, ...others] = series;
        const definitions = chartDefinitions(main.object.type);
        return definitions.map(definition => {
            const title = tr(...definition.title);
            if (others.length) {
                const pick = definition.kind === "bytes-rate" && definition.values.length > 1 ? definition.values[1][1] : definition.values[0][1];
                return { title, fallback: title, kind: definition.kind, names: series.map(entry => entry.object.label),
                    rows: main.grid.points.map((point, index) => ({ at: point.at, values: series.map(entry => {
                        const other = entry.grid.points[index]; return other ? finite(pick(other)) : null; }) })) };
            }
            const names = definition.values.map(([name]) => name);
            const rows = main.grid.points.map((point, index) => {
                const values = definition.values.map(([, pick]) => finite(pick(point)));
                if (main.previous) values.push(finite(definition.values[0][1](main.previous.points[index] || {})));
                return { at: point.at, values };
            });
            if (main.previous) names.push(`${definition.values[0][0]} · ${tr("metricsHistoryPrevious", "previous period")}`);
            return { title, fallback: title, kind: definition.kind, names, rows, dashed: main.previous ? [names.length - 1] : [] };
        });
    }
    function totals(grid) {
        const sum = name => grid.points.reduce((total, point) => total + (point.rates[name] ?? 0) * grid.step, 0);
        const max = pick => grid.points.reduce((peak, point) => Math.max(peak, pick(point) ?? -Infinity), -Infinity);
        const has = pick => grid.points.some(point => pick(point) != null);
        const peak = pick => has(pick) ? max(pick) : null;
        const avg = pick => { const values = grid.points.map(pick).filter(value => value != null); return values.length ? values.reduce((a, b) => a + b, 0) / values.length : null; };
        const requests = sum("requests");
        return { requests, errors: sum("errors"), out: sum("bytes_out"), in: sum("bytes_in"),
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
        if (type === "host") return [
            [tr("metricsHistoryCpu", "CPU avg / peak"), `${percent(current.cpuAvg)} / ${percent(current.cpuPeak)}`, delta(current.cpuPeak, p.cpuPeak)],
            [tr("metricsHistoryMemory", "Memory peak"), size(current.memory), delta(current.memory, p.memory)],
            [tr("metricsHistoryContainers", "Containers (peak)"), count(current.containers), delta(current.containers, p.containers)],
            [tr("metricsHistoryRx", "RX peak"), current.rx === null ? "—" : `${size(current.rx)}/s`, delta(current.rx, p.rx)],
            [tr("metricsHistoryTx", "TX peak"), current.tx === null ? "—" : `${size(current.tx)}/s`, delta(current.tx, p.tx)],
            [tr("metricsHistoryServiceRequests", "Requests to services"), count(current.requests), delta(current.requests, p.requests)],
        ];
        return [
            [tr("metricsHistoryRequests", "Requests"), count(current.requests), delta(current.requests, p.requests)],
            [tr("metricsHistoryAverage", "Average"), rate(current.seconds ? current.requests / current.seconds : null), delta(current.requests, p.requests)],
            [tr("metricsHistoryPeak", "Peak"), rate(current.peakRate), delta(current.peakRate, p.peakRate)],
            [tr("metricsHistoryErrorRate", "Errors"), percent(errorRate(current)), delta(errorRate(current), errorRate(p), "points")],
            [type === "web" ? tr("metricsHistoryBody", "Body bytes") : tr("metricsHistoryOut", "Traffic out"), size(current.out), delta(current.out, p.out)],
            [type === "backend" ? tr("metricsHistoryProbe", "Probe latency peak") : type === "web" ? tr("metricsHistoryHeaders", "Time to headers peak") : tr("metricsHistoryP95", "p95 peak"),
                current.latency === null ? "—" : `${fmt(current.latency, current.latency < 10 ? 1 : 0)} ms`, delta(current.latency, p.latency)],
        ];
    }

    function renderRanges() {
        const target = byId("mh-ranges"); if (!target) return;
        const options = availableRanges();
        if (!options.includes(state.range)) state.range = options.filter(value => value <= state.range).at(-1) || options[0];
        target.replaceChildren(...options.map(value => {
            const button = el("button", duration(value), "mh-range"); button.type = "button";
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
            const button = el("button", undefined, "mh-filter"); button.type = "button";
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
                const button = el("button", undefined, "mh-object"); button.type = "button";
                button.setAttribute("aria-pressed", String(object.key === state.selected));
                const text = el("span", undefined, "mh-object-text");
                text.append(el("b", object.label), el("small", object.type === "host" ? object.id : `${object.id}`));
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
                const names = disabled.map(kind => tr(...({ vhost: ["localMetricsEntityVhosts", "Vhost traffic"], backend: ["localMetricsEntityBackends", "Backend pools"], web: ["localMetricsEntityWeb", "Web Services"], docker: ["localMetricsEntityDocker", "Docker hosts"] }[kind]))).join(", ");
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
            const nameCell = el("td"); const name = el("button", object.label, "mh-top-name"); name.type = "button";
            name.addEventListener("click", () => select(object.key)); nameCell.append(name);
            const errors = object.item.requests > 0 && object.item.errors !== null ? object.item.errors / object.item.requests * 100 : null;
            const trend = el("td"); trend.append(sparkSvg(object.spark, "mh-spark-accent"));
            row.append(nameCell, el("td", tr(...typeLabel[object.type]), "mh-muted"), el("td", count(object.item.requests ?? null), "mh-num"),
                el("td", percent(errors), "mh-num"), el("td", size(object.item.bytes_out ?? null), "mh-num"),
                el("td", object.item.active === null || object.item.active === undefined ? "—" : fmt(object.item.active), "mh-num"), trend);
            return row;
        }));
        byId("mh-top-empty").hidden = rows.length > 0;
    }
    function renderHead(object) {
        byId("mh-title").textContent = object ? object.label : tr("metricsHistoryPick", "Select an object");
        const type = byId("mh-type"); type.hidden = !object; if (object) type.textContent = tr(...typeLabel[object.type]);
        byId("mh-sub").textContent = object ? `${object.id} · ${tr("metricsHistoryDataFrom", "data from")} ${new Date(object.item.first_at * 1000).toLocaleString(typeof locale === "function" ? locale() : undefined, { dateStyle: "short", timeStyle: "short" })}` : "";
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
        if (!object) { kpiTarget.replaceChildren(); charts.replaceChildren(); return; }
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
            kpiTarget.replaceChildren(...kpis(object.type, current, before).map(([label, value, change]) => {
                const tile = el("div", undefined, "mh-kpi");
                tile.append(el("span", label), el("strong", value));
                if (change !== null) { const small = el("small", `${change} ${tr("metricsHistoryVsPrevious", "vs previous")}`); tile.append(small); }
                return tile;
            }));
            const context = [object.label, ...compared.map(key => find(key)?.label).filter(Boolean)].join(" · ");
            const plots = buildPlots(series).map((plot, index) => ({
                ...plot, start, end, step: mainGrid.step, context: `${context} · ${duration(state.range)}`,
                load: async (view, signal) => {
                    const detail = await fetchSeries(object, compared, view.start, view.end, signal, view.step, view.end);
                    return { rows: buildPlots(detail)[index].rows, step: detail[0].grid.step };
                },
            }));
            window.rustProxyLocalPanelHistory?.renderPlots(charts, plots, state.range);
            byId("mh-status").textContent = `${tr("localMetricsHistoryStep", "step")} ${duration(mainGrid.step)} · ${mainGrid.points.length} ${tr("localMetricsPoints", "points")} · ${new Date().toLocaleTimeString(typeof locale === "function" ? locale() : undefined, { hour: "2-digit", minute: "2-digit" })}`;
        } catch (error) {
            if (controller.signal.aborted || token !== state.generation) return;
            charts.replaceChildren(el("p", `${tr("localMetricsLoadError", "Cannot read saved history")}: ${error.message}`, "fine"));
            if (error.status === 401 && typeof lock === "function") lock();
        } finally {
            if (state.controller === controller) state.controller = null;
        }
    }
    const proxyGroups = [
        { title: ["metricsHistoryGroupTraffic", "Traffic"], charts: [
            { title: ["entityHistoryRequests", "Requests / errors per second"], kind: "rate", values: [[["metricsHistoryRequests", "Requests"], p => p.rate("metrics", "requests")], [["metricsHistoryErrors", "Errors"], p => p.rate("metrics", "errors")]] },
            { title: ["entityHistoryTraffic", "Traffic in / out"], kind: "bytes-rate", values: [["IN", p => p.rate("metrics", "bytes_in")], ["OUT", p => p.rate("metrics", "bytes_out")]] },
            { title: ["metricsHistoryActiveRequests", "Active requests / WebSocket (peak)"], kind: "count", values: [[["metricsHistoryActive", "Active"], p => p.gauge("metrics", "active")], ["WebSocket", p => p.gauge("metrics", "websocket_active")]] },
            { title: ["metricsHistoryProtocols", "Requests by protocol per second"], kind: "rate", values: [["HTTP/1", p => p.rate("metrics", "http1_requests")], ["HTTP/2", p => p.rate("metrics", "http2_requests")], ["HTTP/3", p => p.rate("metrics", "http3_requests")]] },
        ] },
        { title: ["metricsHistoryGroupConnections", "Connections"], charts: [
            { title: ["metricsHistoryNewConnections", "New connections per second"], kind: "rate", values: [[["metricsHistoryAll", "All"], p => p.rate("metrics", "connections")], ["TLS", p => p.rate("metrics", "tls_connections")], [["metricsHistoryTlsErrors", "TLS errors"], p => p.rate("metrics", "tls_handshake_errors")]] },
            { title: ["metricsHistoryOpenConnections", "Open connections (peak)"], kind: "count", values: [[["metricsHistoryAll", "All"], p => p.gauge("metrics", "active_connections")], ["HTTP/2", p => p.gauge("metrics", "http2_active_connections")], ["HTTP/3", p => p.gauge("metrics", "http3_active_connections")]] },
            { title: ["metricsHistoryRejected", "Rejected per second"], kind: "rate", values: [[["metricsHistoryConnections", "Connections"], p => p.rate("metrics", "rejected_connections")], [["metricsHistoryRequests", "Requests"], p => p.rate("metrics", "rejected_requests")]] },
        ] },
        { title: ["metricsHistoryGroupCache", "Cache and transformations"], charts: [
            { title: ["localHistoryCacheRates", "HIT / MISS / BYPASS per second"], kind: "rate", values: [["HIT", p => p.rate("cache", "hits")], ["MISS", p => p.rate("cache", "misses")], ["BYPASS", p => p.rate("cache", "bypasses")]] },
            { title: ["localHistoryCacheMemory", "Cache memory / disk"], kind: "bytes", values: [["HOT", p => p.gauge("cache", "resident_bytes")], ["COLD", p => p.gauge("cache", "cold_bytes")]] },
            { title: ["localHistoryTransformRates", "Applied / cache HIT / skipped / errors per second"], kind: "rate", values: [["Applied", p => p.rate("transform_metrics", "applied")], ["Cache HIT", p => p.rate("transform_metrics", "cache_hits")], ["Skipped", p => p.rate("transform_metrics", "skipped")], ["Errors", p => p.rate("transform_metrics", "errors")]] },
            { title: ["metricsHistoryCompression", "Compressed responses per second"], kind: "rate", values: [["br", p => p.rate("metrics", "compression_br")], ["gzip", p => p.rate("metrics", "compression_gzip")], ["zstd", p => p.rate("metrics", "compression_zstd")]] },
        ] },
        { title: ["metricsHistoryGroupSystem", "Server resources"], charts: [
            { title: ["localHistorySystemCpu", "CPU usage"], kind: "percent", values: [["Host", p => p.gauge("live_system", "cpu_percent") ?? p.gauge("system", "cpu_percent")], ["RustProxy", p => p.gauge("live_system", "process_cpu_percent") ?? p.gauge("system", "process_cpu_percent")]] },
            { title: ["localHistorySystemMemory", "Memory usage"], kind: "bytes", values: [["Host", p => p.gauge("system", "memory_used_bytes")], ["RustProxy RSS", p => p.gauge("live_system", "process_rss_bytes") ?? p.gauge("system", "process_rss_bytes")], ["Heap", p => p.gauge("memory_allocator", "in_use_bytes")]] },
            { title: ["localHistorySystemNetwork", "Network RX / TX"], kind: "bytes-rate", values: [["RX", p => p.gauge("live_system", "network_rx_bytes_per_second") ?? p.gauge("system", "network_rx_bytes_per_second")], ["TX", p => p.gauge("live_system", "network_tx_bytes_per_second") ?? p.gauge("system", "network_tx_bytes_per_second")]] },
            { title: ["metricsHistoryFiles", "Open files / threads"], kind: "count", values: [[["metricsHistoryOpenFiles", "Open files"], p => p.gauge("live_system", "open_fds") ?? p.gauge("system", "open_fds")], [["metricsHistoryThreads", "Threads"], p => p.gauge("live_system", "process_threads") ?? p.gauge("system", "process_threads")]] },
        ] },
    ];
    const label = value => Array.isArray(value) ? tr(...value) : value;
    async function loadProxySamples(seconds, signal, step = 0, until = null) {
        const query = new URLSearchParams({ seconds: String(Math.max(60, seconds)), step: String(step), view: "proxy" });
        if (until !== null) query.set("until", String(until));
        const result = await api(`/api/metrics/local/history?${query}`, { signal });
        const samples = (Array.isArray(result.samples) ? result.samples : []).filter(row => Number.isSafeInteger(row?.at) && row.status).sort((a, b) => a.at - b.at);
        return { step: Number(result.step_seconds) || step || 60, samples };
    }
    function gapLimit(samples, step) {
        const spacing = samples.slice(1).map((sample, index) => sample.at - samples[index].at).sort((a, b) => a - b);
        return 3 * Math.max(step, spacing[Math.floor(spacing.length / 2)] || 0);
    }
    function proxyPoints(samples, step, shift = 0) {
        const limit = gapLimit(samples, step);
        let previous = null;
        return samples.map(sample => {
            const before = previous; previous = sample;
            const elapsed = before ? sample.at - before.at : 0;
            const raw = (section, field) => finite(sample.status?.[section]?.[field]);
            const increase = (section, field) => {
                if (!before || elapsed <= 0) return null;
                const a = finite(before.status?.[section]?.[field]), b = raw(section, field);
                return a === null || b === null ? null : b >= a ? b - a : b;
            };
            return { at: sample.at + shift, elapsed, gap: elapsed > limit, increase,
                rate: (section, field) => { const value = increase(section, field); return value === null || elapsed > limit ? null : value / elapsed; },
                gauge: (section, field) => finite(sample.peaks?.[`${section}.${field}`]) ?? raw(section, field) };
        });
    }
    async function fetchProxy(start, end, signal, step = 0, until = null) {
        const seconds = end - start;
        const main = await loadProxySamples(seconds, signal, step, until);
        let previous = null;
        if (state.comparePrevious && state.range * 2 <= retention()) {
            const before = await loadProxySamples(seconds + main.step, signal, main.step, end - state.range);
            previous = proxyPoints(before.samples, main.step, state.range).filter(point => point.at >= start);
        }
        return { step: main.step, points: proxyPoints(main.samples, main.step).filter(point => point.at >= start), previous };
    }
    function proxyCharts(data) {
        const lookup = new Map((data.previous || []).map(point => [Math.floor(point.at / data.step), point]));
        return proxyGroups.map(group => ({ title: label(group.title), plots: group.charts.map(chart => {
            const title = label(chart.title);
            const names = chart.values.map(([name]) => label(name));
            const rows = [];
            let last = null;
            for (const point of data.points) {
                const values = chart.values.map(([, pick]) => finite(pick(point)));
                if (data.previous) { const other = lookup.get(Math.floor(point.at / data.step)); values.push(other ? finite(chart.values[0][1](other)) : null); }
                if (last !== null && point.gap) rows.push({ at: last + data.step, values: values.map(() => null) });
                rows.push({ at: point.at, values });
                last = point.at;
            }
            if (data.previous) names.push(`${names[0]} · ${tr("metricsHistoryPrevious", "previous period")}`);
            return { title, fallback: title, kind: chart.kind, names, rows, dashed: data.previous ? [names.length - 1] : [] };
        }) }));
    }
    function proxyTotals(points) {
        if (!points) return null;
        const sum = (section, field) => points.reduce((total, point) => total + (point.increase(section, field) ?? 0), 0);
        const peak = pick => { const values = points.map(pick).filter(value => value !== null); return values.length ? Math.max(...values) : null; };
        const seconds = points.reduce((total, point) => total + (point.increase("metrics", "requests") !== null ? point.elapsed : 0), 0);
        return { requests: sum("metrics", "requests"), errors: sum("metrics", "errors"), out: sum("metrics", "bytes_out"), seconds,
            peakRate: peak(point => point.rate("metrics", "requests")), connections: peak(point => point.gauge("metrics", "active_connections")),
            cpu: peak(point => point.gauge("live_system", "process_cpu_percent") ?? point.gauge("system", "process_cpu_percent")),
            rss: peak(point => point.gauge("live_system", "process_rss_bytes") ?? point.gauge("system", "process_rss_bytes")) };
    }
    function proxyKpis(current, previous) {
        const base = kpis("vhost", current, previous).slice(0, 5);
        const p = previous || {};
        const delta = (a, b) => !previous || a === null || b === null ? null : b === 0 ? (a === 0 ? "0 %" : null) : `${(a - b) / b >= 0 ? "+" : "−"}${fmt(Math.abs((a - b) / b * 100), 1)} %`;
        return [...base,
            [tr("metricsHistoryConnectionsPeak", "Open connections peak"), count(current.connections), delta(current.connections, p.connections)],
            [tr("metricsHistoryProcessCpu", "RustProxy CPU peak"), percent(current.cpu), delta(current.cpu, p.cpu)],
            [tr("metricsHistoryRssPeak", "RustProxy RSS peak"), size(current.rss), delta(current.rss, p.rss)]];
    }
    async function loadProxy(signal) {
        const token = ++state.generation;
        state.controller?.abort();
        const controller = new AbortController(); state.controller = controller;
        signal?.addEventListener("abort", () => controller.abort(), { once: true });
        const end = now(), start = end - state.range;
        const target = byId("mh-proxy-groups"), kpiTarget = byId("mh-proxy-kpis");
        try {
            const data = await fetchProxy(start, end, controller.signal);
            if (token !== state.generation) return;
            const current = proxyTotals(data.points), before = data.previous ? proxyTotals(data.previous) : null;
            kpiTarget.replaceChildren(...proxyKpis(current, before).map(([name, value, change]) => {
                const tile = el("div", undefined, "mh-kpi");
                tile.append(el("span", name), el("strong", value));
                if (change !== null) tile.append(el("small", `${change} ${tr("metricsHistoryVsPrevious", "vs previous")}`));
                return tile;
            }));
            let offset = 0;
            const sections = proxyCharts(data).map(group => {
                const first = offset; offset += group.plots.length;
                const plots = group.plots.map((plot, index) => ({ ...plot, index: first + index }))
                    .filter(plot => plot.rows.some(row => row.values.some(value => value !== null)));
                if (!plots.length) return null;
                const section = el("section", undefined, "mh-proxy-group");
                const charts = el("div", undefined, "mh-charts");
                section.append(el("h3", group.title, "small-label"), charts);
                return [section, charts, plots];
            }).filter(Boolean);
            target.replaceChildren(...sections.map(([section]) => section));
            if (!sections.length) target.replaceChildren(el("p", tr("localMetricsNoData", "No saved history yet"), "card fine mh-list-empty"));
            for (const [, charts, plots] of sections) {
                window.rustProxyLocalPanelHistory?.renderPlots(charts, plots.map(plot => ({
                    ...plot, start, end, step: data.step, context: `RustProxy · ${duration(state.range)}`,
                    load: async (view, signal) => {
                        const detail = await fetchProxy(view.start, view.end, signal, view.step, view.end);
                        return { rows: proxyCharts(detail).flatMap(group => group.plots)[plot.index].rows, step: detail.step };
                    },
                })), state.range);
            }
            byId("mh-status").textContent = `${tr("localMetricsHistoryStep", "step")} ${duration(data.step)} · ${data.points.length} ${tr("localMetricsPoints", "points")} · ${new Date().toLocaleTimeString(typeof locale === "function" ? locale() : undefined, { hour: "2-digit", minute: "2-digit" })}`;
        } catch (error) {
            if (controller.signal.aborted || token !== state.generation) return;
            target.replaceChildren(el("p", `${tr("localMetricsLoadError", "Cannot read saved history")}: ${error.message}`, "card fine"));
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
        byId("mh-proxy").hidden = tab !== "proxy";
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
        if (renderTabs() === "proxy") { empty.hidden = true; layout.hidden = true; await loadProxy(signal); return; }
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
        const target = object.kind === "web" ? ["web-server", "web-service-search"] : object.kind === "docker" || object.docker ? ["docker-vhosts", "docker-search"] : ["vhosts", "vhost-search"];
        setPanel(target[0]);
        const input = byId(target[1]);
        if (!input) return;
        input.value = object.kind === "docker" ? object.label : object.docker ? object.hosts[0] || object.id : object.id;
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
            if (button) button.hidden = !collecting(kind) && !(id === "docker" && collecting("docker"));
        }
        const loaded = typeof envelope !== "undefined" && envelope;
        if (loaded && !on && typeof currentPanel !== "undefined" && currentPanel === "metrics-history") setPanel("overview");
        window.rustProxyRefresh?.sync?.();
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
        byId("mh-search")?.addEventListener("input", event => { state.search = event.target.value; renderExplorer(); });
        byId("mh-compare-previous")?.addEventListener("change", event => {
            state.comparePrevious = event.target.checked; save();
            if (currentTab() === "proxy") void loadProxy(); else void loadDetail();
        });
        for (const button of document.querySelectorAll("#mh-tabs [data-mh-tab]")) button.addEventListener("click", () => selectTab(button.dataset.mhTab));
        byId("mh-tabs")?.addEventListener("keydown", event => {
            if (event.key !== "ArrowLeft" && event.key !== "ArrowRight") return;
            const next = currentTab() === "objects" ? "proxy" : "objects";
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
            byId(`${id}-entity-history-button`)?.addEventListener("click", () => open(id === "docker" && !collecting("vhost") ? "host" : filter));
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
    return { sync, open, reload };
})();
