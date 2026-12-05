window.rustProxyEntityHistory = (() => {
    "use strict";
    const ranges = [3600, 21600, 86400, 172800, 604800, 2592000];
    const tabs = {
        vhosts: { panel: "vhosts", kinds: ["vhost", "backend"] },
        web: { panel: "web-server", kinds: ["web"] },
        docker: { panel: "docker-vhosts", kinds: ["docker"] },
    };
    const settingKey = { vhost: "vhosts", backend: "backends", web: "web", docker: "docker" };
    const kindLabel = { vhost: ["entityHistoryVhost", "Vhost traffic"], backend: ["entityHistoryBackend", "Backend pool"],
        web: ["entityHistoryWeb", "Web Service"], docker: ["entityHistoryDocker", "Docker host"] };
    const tr = (key, fallback) => typeof t === "function" && t(key) !== key ? t(key) : fallback;
    const byId = id => document.getElementById(id);
    const settings = () => typeof envelope !== "undefined" ? envelope?.config?.local_metrics : null;
    const enabled = kind => settings()?.enabled === true && settings()?.entities?.[settingKey[kind]] === true;
    const state = Object.fromEntries(Object.keys(tabs).map(id => [id, {
        shown: false, generation: 0, controller: null, range: 86400, kind: null, object: null, stored: new Map(),
    }]));
    const panelHistory = () => window.rustProxyLocalPanelHistory;

    function labels(kind) {
        const config = typeof envelope !== "undefined" ? envelope?.config : null;
        const status = typeof latestStatus !== "undefined" ? latestStatus : null;
        const known = new Map();
        if (kind === "vhost" || kind === "backend") {
            for (const vhost of config?.vhosts || []) {
                const host = vhost.frontend?.hostnames?.[0];
                known.set(vhost.id, host && host !== vhost.id ? `${vhost.id} · ${host}` : vhost.id);
            }
            if (kind === "vhost") for (const id of Object.keys(status?.vhost_metrics || {})) if (!known.has(id)) known.set(id, id);
            if (kind === "backend") for (const pool of status?.backend_pools || []) if (pool?.id && !known.has(pool.id)) known.set(pool.id, pool.id);
        }
        if (kind === "web") for (const service of config?.web_services || []) known.set(service.id, service.name || service.id);
        if (kind === "docker") {
            for (const agent of config?.docker_agents?.agents || []) known.set(agent.id, agent.name || agent.id);
            for (const agent of status?.docker?.agents || []) if (agent?.id && !known.has(agent.id)) known.set(agent.id, agent.name || agent.id);
        }
        return known;
    }
    function fill(select, entries, current) {
        const key = entries.map(([value, text]) => `${value}=${text}`).join("|");
        if (select.dataset.optionsKey !== key) {
            select.replaceChildren(...entries.map(([value, text]) => {
                const option = document.createElement("option"); option.value = value; option.textContent = text; return option;
            }));
            select.dataset.optionsKey = key;
        }
        const values = entries.map(([value]) => value);
        const chosen = values.includes(current) ? current : values[0] ?? null;
        if (chosen !== null) select.value = chosen;
        return chosen;
    }
    function syncTab(id) {
        const tab = tabs[id], current = state[id];
        const kinds = tab.kinds.filter(enabled);
        const button = byId(`${id}-entity-history-button`);
        if (button) button.hidden = kinds.length === 0;
        if (!kinds.length) { if (current.shown) close(id); return; }
        const kindSelect = byId(`${id}-entity-history-kind`);
        if (kindSelect) {
            current.kind = fill(kindSelect, kinds.map(kind => [kind, tr(...kindLabel[kind])]), current.kind);
            kindSelect.closest("label").hidden = kinds.length < 2;
        }
        const known = labels(current.kind);
        for (const stored of current.stored.get(current.kind) || []) if (!known.has(stored)) known.set(stored, `${stored} · ${tr("entityHistoryRemoved", "removed")}`);
        const objectSelect = byId(`${id}-entity-history-object`);
        if (objectSelect) current.object = fill(objectSelect, [...known].sort((a, b) => a[1].localeCompare(b[1])), current.object);
        const rangeSelect = byId(`${id}-entity-history-range`);
        if (rangeSelect) {
            const retention = Math.min(2592000, (Number(settings()?.retention_hours) || 24) * 3600);
            const options = [...new Set([...ranges.filter(value => value <= retention), retention])].sort((a, b) => a - b);
            const duration = panelHistory()?.duration || (value => `${value / 3600} h`);
            current.range = Number(fill(rangeSelect, options.map(value => [String(value), duration(value)]), String(current.range)));
        }
    }
    function sync() { for (const id of Object.keys(tabs)) syncTab(id); }

    const column = (result, name) => result.columns.indexOf(name);
    function series(result, kind) {
        const rows = Array.isArray(result.rows) ? result.rows : [];
        const value = (row, name) => { const v = row[column(result, name)]; return typeof v === "number" && Number.isFinite(v) ? v : null; };
        const gauges = names => rows.map(row => ({ at: row[0], values: names.map(name => value(row, name)) }));
        const rates = names => {
            let last = null;
            return rows.map(row => {
                const current = names.map(name => value(row, name));
                const elapsed = last ? row[0] - last.at : 0;
                const values = current.map((v, i) => last && elapsed > 0 && v !== null && last.values[i] !== null && v >= last.values[i]
                    ? (v - last.values[i]) / elapsed : null);
                last = { at: row[0], values: current };
                return { at: row[0], values };
            });
        };
        const latencyFromCounters = () => {
            let last = null;
            return rows.map(row => {
                const requests = value(row, "requests"), micros = value(row, "duration_us");
                let ms = null;
                if (last && requests !== null && micros !== null && requests > last.requests && micros >= last.micros)
                    ms = (micros - last.micros) / (requests - last.requests) / 1000;
                if (requests !== null && micros !== null) last = { requests, micros };
                return { at: row[0], values: [ms] };
            });
        };
        const plot = (title, fallback, kind, names, data) => ({ title, fallback, kind, names, rows: data });
        const traffic = plot("entityHistoryTraffic", "Traffic in / out", "bytes-rate", ["IN", "OUT"], rates(["bytes_in", "bytes_out"]));
        if (kind === "vhost" || kind === "backend") return [
            plot("entityHistoryRequests", "Requests / errors per second", "rate", ["Requests", "Errors"], rates(["requests", "errors"])),
            traffic,
            plot("entityHistoryActive", "Active requests (peak)", "count", ["Active"], gauges(["active"])),
            plot(kind === "vhost" ? "entityHistoryLatencyP95" : "entityHistoryLatencyProbe",
                kind === "vhost" ? "Latency p95 (peak)" : "Probe latency (peak)", "ms", ["ms"], gauges(["latency_ms"])),
        ];
        if (kind === "web") return [
            plot("entityHistoryRequests5xx", "Requests / 5xx per second", "rate", ["Requests", "5xx"], rates(["requests", "errors"])),
            plot("entityHistoryBody", "Response body bytes", "bytes-rate", ["OUT"], rates(["bytes_out"])),
            plot("entityHistoryHeaderLatency", "Average time to headers", "ms", ["ms"], latencyFromCounters()),
            plot("entityHistoryActiveHeaders", "Waiting for headers (peak)", "count", ["Active"], gauges(["active"])),
        ];
        return [
            plot("entityHistoryCpu", "CPU (peak)", "percent", ["CPU"], gauges(["cpu_percent"])),
            plot("entityHistoryMemory", "Memory used (peak)", "bytes", ["RAM"], gauges(["memory_bytes"])),
            plot("entityHistoryNetwork", "Network RX / TX (peak)", "bytes-rate", ["RX", "TX"], gauges(["rx_bytes_per_second", "tx_bytes_per_second"])),
            plot("entityHistoryServiceRequests", "Requests to published services", "rate", ["Requests", "Errors"], rates(["requests", "errors"])),
            plot("entityHistoryContainers", "Running containers", "count", ["Running"], gauges(["active"])),
        ];
    }

    function active(id) {
        return typeof authenticated !== "undefined" && authenticated && typeof currentPanel !== "undefined"
            && currentPanel === tabs[id].panel && state[id].shown;
    }
    async function loadIds(id) {
        const current = state[id];
        if (!current.kind || current.stored.has(current.kind)) return;
        try {
            const result = await api(`/api/metrics/local/entities?kind=${current.kind}&seconds=${current.range}`);
            current.stored.set(current.kind, Array.isArray(result.ids) ? result.ids : []);
            syncTab(id);
        } catch { current.stored.set(current.kind, []); }
    }
    async function load(id) {
        const current = state[id];
        if (!active(id)) return;
        syncTab(id);
        await loadIds(id);
        if (!active(id) || !current.kind || !current.object) {
            const status = byId(`${id}-entity-history-status`);
            if (status) status.textContent = tr("localMetricsNoData", "No saved history yet");
            byId(`${id}-entity-history-plots`)?.replaceChildren();
            return;
        }
        const token = ++current.generation;
        current.controller?.abort();
        const controller = new AbortController(); current.controller = controller;
        const status = byId(`${id}-entity-history-status`), area = byId(`${id}-entity-history-plots`);
        if (status) status.textContent = tr("localMetricsLoading", "Loading saved history…");
        try {
            const query = new URLSearchParams({ kind: current.kind, id: current.object, seconds: String(current.range) });
            const result = await api(`/api/metrics/local/entities?${query}`, { signal: controller.signal });
            if (token !== current.generation || !active(id)) return;
            if (area) panelHistory()?.renderPlots(area, series(result, current.kind), current.range);
            const points = Array.isArray(result.rows) ? result.rows.length : 0;
            const duration = panelHistory()?.duration || (value => `${value} s`);
            if (status) status.textContent = points
                ? `${points} ${tr("localMetricsPoints", "points")} · ${duration(Number(result.step_seconds) || 0)}${result.collecting === false ? ` · ${tr("entityHistoryPaused", "collection is off")}` : ""}`
                : tr("entityHistoryEmpty", "No stored data for this object yet. Data is written only while it changes.");
        } catch (error) {
            if (token !== current.generation || controller.signal.aborted) return;
            if (status) status.textContent = `${tr("localMetricsLoadError", "Cannot read saved history")}: ${error.message}`;
            if (error.status === 401 && typeof lock === "function") lock();
        } finally {
            if (current.controller === controller) current.controller = null;
        }
    }
    function close(id) {
        const current = state[id];
        current.generation++; current.controller?.abort(); current.controller = null; current.shown = false;
        const panel = byId(`${id}-entity-history`); if (panel) panel.hidden = true;
        byId(`${id}-entity-history-button`)?.setAttribute("aria-expanded", "false");
    }
    function init() {
        for (const id of Object.keys(tabs)) {
            byId(`${id}-entity-history-button`)?.addEventListener("click", () => {
                if (state[id].shown) { close(id); return; }
                state[id].shown = true; state[id].stored.clear();
                byId(`${id}-entity-history`).hidden = false;
                byId(`${id}-entity-history-button`).setAttribute("aria-expanded", "true");
                void load(id);
            });
            byId(`${id}-entity-history-kind`)?.addEventListener("change", event => { state[id].kind = event.target.value; state[id].object = null; void load(id); });
            byId(`${id}-entity-history-object`)?.addEventListener("change", event => { state[id].object = event.target.value; void load(id); });
            byId(`${id}-entity-history-range`)?.addEventListener("change", event => { state[id].range = Number(event.target.value); state[id].stored.clear(); void load(id); });
        }
        sync();
    }
    if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", init, { once: true });
    else init();
    return { sync, close, series };
})();
