window.rustProxyLocalPanelHistory = (() => {
    "use strict";
    const ranges = [3600, 21600, 86400, 172800, 604800, 2592000];
    const settings = () => typeof envelope !== "undefined" ? envelope?.config?.local_metrics : null;
    const enabled = () => settings()?.enabled === true;
    const tr = (key, fallback) => typeof t === "function" ? t(key) : fallback;
    const byId = id => document.getElementById(id);
    const duration = value => value >= 86400 && value % 86400 === 0 ? `${value / 86400} d`
        : value >= 3600 && value % 3600 === 0 ? `${value / 3600} h`
            : value >= 60 ? `${Math.round(value / 60)} min` : `${value} s`;
    const common = {
        cache: {
            scope: "cache-scope", target: "cache", groups: [
                {
                    title: "localHistoryCacheRates", fallback: "HIT / MISS / BYPASS per second", kind: "rate", fields: [
                        ["cache", "hits", "HIT"], ["cache", "misses", "MISS"], ["cache", "bypasses", "BYPASS"]]
                },
                {
                    title: "localHistoryCacheMemory", fallback: "Cache memory / disk", kind: "bytes", fields: [
                        ["cache", "resident_bytes", "HOT"], ["cache", "cold_bytes", "COLD"]]
                }
            ]
        },
        transform: {
            scope: "transform-scope", target: "transform", groups: [
                {
                    title: "localHistoryTransformRates", fallback: "Applied / cache HIT / skipped / errors per second", kind: "rate", fields: [
                        ["transform_metrics", "applied", "Applied"], ["transform_metrics", "cache_hits", "Cache HIT"],
                        ["transform_metrics", "skipped", "Skipped"], ["transform_metrics", "errors", "Errors"]]
                }
            ]
        },
        system: {
            target: "system-info", groups: [
                {
                    title: "localHistorySystemCpu", fallback: "CPU usage", kind: "percent", fields: [
                        ["system", "cpu_percent", "Host"], ["system", "process_cpu_percent", "RustProxy"]]
                },
                {
                    title: "localHistorySystemMemory", fallback: "Memory usage", kind: "bytes", fields: [
                        ["system", "memory_used_bytes", "Host"], ["system", "process_rss_bytes", "RustProxy RSS"]]
                },
                {
                    title: "localHistorySystemNetwork", fallback: "Network RX / TX", kind: "bytes-rate", fields: [
                        ["system", "network_rx_bytes_per_second", "RX"], ["system", "network_tx_bytes_per_second", "TX"]]
                }
            ]
        }
    };
    const state = Object.fromEntries(Object.keys(common).map(id => [id, {
        shown: false, generation: 0, controller: null, range: 86400
    }]));
    const numeric = v => typeof v === "number" && Number.isFinite(v) && v >= 0 ? v : null;
    const get = (status, [section, field]) => numeric(status?.[section]?.[field]);
    function rateRows(entries, fields) {
        let last = null;
        return entries.map(entry => {
            const current = fields.map(field => get(entry.status, field));
            const delta = Number(entry.at) - Number(last?.at);
            const values = last && Number.isFinite(delta) && delta > 0
                ? current.map((value, i) => value === null || last.values[i] === null || value < last.values[i]
                    ? null : (value - last.values[i]) / delta)
                : current.map(() => null);
            last = { at: entry.at, values: current };
            return { at: Number(entry.at), values };
        });
    }
    function gaugeRows(entries, fields) {
        return entries.map(entry => ({ at: Number(entry.at), values: fields.map(field => get(entry.status, field)) }));
    }
    const format = (kind, value) => kind === "percent" ? `${value.toFixed(1)}%`
        : kind === "rate" ? `${value.toFixed(2)}/s`
            : kind === "count" ? fmt(value)
                : kind === "ms" ? `${value.toFixed(1)} ms`
                    : kind === "bytes-rate" ? `${bytes(value)}/s` : bytes(value);
    const svgNS = "http://www.w3.org/2000/svg";
    function makePlot(group, rows) {
        const figure = document.createElement("figure"); figure.className = "local-panel-history-plot";
        const head = document.createElement("figcaption");
        head.textContent = tr(group.title, group.fallback); figure.append(head);
        const valid = rows.filter(row => Number.isSafeInteger(row.at) && row.at > 0);
        const start = valid[0]?.at, end = valid.at(-1)?.at;
        if (valid.length < 2 || end <= start || !valid.some(row => row.values.some(value => value !== null))) {
            const empty = document.createElement("p"); empty.className = "fine";
            empty.textContent = tr("localMetricsNoData", "No saved history yet"); figure.append(empty); return figure;
        }
        const max = group.kind === "percent" ? Math.max(100, ...valid.flatMap(row => row.values.filter(v => v !== null)))
            : Math.max(1e-9, ...valid.flatMap(row => row.values.filter(v => v !== null)));
        const svg = document.createElementNS(svgNS, "svg");
        svg.setAttribute("viewBox", "0 0 900 180"); svg.setAttribute("preserveAspectRatio", "none");
        svg.setAttribute("role", "img"); svg.setAttribute("aria-label", head.textContent);
        svg.classList.add("local-panel-history-svg");
        svg.historyPlot = {
            rows: valid, names: group.fields.map(field => field[2]), peak: max,
            unit: group.kind === "bytes-rate" ? "bytes/s" : group.kind,
        };
        const grid = document.createElementNS(svgNS, "path"); grid.setAttribute("class", "chart-grid");
        grid.setAttribute("d", "M0 50H900 M0 90H900 M0 130H900"); svg.append(grid);
        group.fields.forEach((field, index) => {
            let path = "", drawing = false;
            for (const row of valid) {
                const value = row.values[index];
                if (value === null) { drawing = false; continue; }
                const x = ((row.at - start) / (end - start) * 900).toFixed(2);
                const y = (170 - value / max * 155).toFixed(2);
                path += `${drawing ? " L" : " M"}${x},${y}`; drawing = true;
            }
            const line = document.createElementNS(svgNS, "path");
            line.setAttribute("d", path.trim());
            line.setAttribute("class", `local-panel-history-line local-panel-history-series-${index}`);
            svg.append(line);
        });
        figure.append(svg);
        const footer = document.createElement("div"); footer.className = "local-panel-history-footer";
        const dates = document.createElement("small");
        dates.textContent = `${new Date(start * 1000).toLocaleString()} — ${new Date(end * 1000).toLocaleString()}`;
        footer.append(dates);
        const legend = document.createElement("div"); legend.className = "local-panel-history-legend";
        group.fields.forEach((field, index) => {
            const entry = document.createElement("span"); entry.className = `local-panel-history-series-${index}`;
            const mark = document.createElement("i"); const values = valid.map(row => row.values[index]);
            const recent = values.findLast(value => value !== null);
            entry.append(mark, document.createTextNode(`${field[2]}: ${recent === undefined ? "—" : format(group.kind, recent)}`));
            legend.append(entry);
        });
        footer.append(legend); figure.append(footer);
        return figure;
    }
    function renderPlots(area, plots, rangeSeconds) {
        area.replaceChildren(...plots.map(plot => {
            const figure = makePlot({
                title: plot.title, fallback: plot.fallback, kind: plot.kind,
                fields: plot.names.map(name => [null, null, name]),
            }, plot.rows);
            for (const index of plot.dashed || []) {
                figure.querySelectorAll(".local-panel-history-line")[index]?.classList.add("is-ghost");
                figure.querySelectorAll(".local-panel-history-legend>span")[index]?.classList.add("is-ghost");
            }
            return figure;
        }));
        for (const svg of area.querySelectorAll("svg.local-panel-history-svg")) {
            const plot = svg.historyPlot;
            window.rustProxyChartScale?.axes(svg, plot.peak, plot.unit, plot.rows.length, {
                top: 15 / 180, bottom: 170 / 180,
                historyRows: plot.rows, historyNames: plot.names, historyRangeSeconds: rangeSeconds,
            });
            delete svg.historyPlot;
        }
    }
    function active(id) {
        if (typeof authenticated === "undefined" || !authenticated || !enabled()) return false;
        if (id === "system") return currentPanel === "settings" && window.rustProxySettings?.current?.() === "system-info";
        return currentPanel === id;
    }
    function clear(id) {
        const current = state[id]; current.generation++;
        current.controller?.abort(); current.controller = null;
        current.shown = false;
        const panel = byId(`${common[id].target}-db-history`);
        if (panel) panel.hidden = true;
        const button = byId(`${common[id].target}-db-history-button`);
        if (button) button.setAttribute("aria-expanded", "false");
    }
    function sync() {
        for (const [id, definition] of Object.entries(common)) {
            const button = byId(`${definition.target}-db-history-button`);
            if (!button) continue;
            const allowed = enabled() && (!definition.scope || byId(definition.scope)?.value === "*");
            button.hidden = !enabled(); button.disabled = !allowed;
            if (definition.scope) button.title = allowed ? "" : tr("localHistoryGlobalOnly", "Database history is available only for all Vhosts.");
            if (!allowed && state[id].shown) clear(id);
            const select = byId(`${definition.target}-db-history-range`);
            if (select && enabled()) {
                const retention = Math.min(2592000, (Number(settings().retention_hours) || 24) * 3600);
                const options = [...new Set([...ranges.filter(value => value <= retention), retention])].sort((a, b) => a - b);
                const key = options.join(",");
                if (select.dataset.optionsKey !== key) {
                    const choice = Number(select.value) || state[id].range;
                    select.replaceChildren(...options.map(value => {
                        const option = document.createElement("option"); option.value = String(value); option.textContent = duration(value); return option;
                    }));
                    state[id].range = options.includes(choice) ? choice : options.filter(value => value <= choice).at(-1) || options[0];
                    select.value = String(state[id].range);
                    select.dataset.optionsKey = key;
                }
            }
        }
    }
    async function load(id) {
        const definition = common[id], current = state[id];
        if (!current.shown || !active(id) || definition.scope && byId(definition.scope)?.value !== "*") return;
        const token = ++current.generation;
        current.controller?.abort();
        const controller = new AbortController(); current.controller = controller;
        const status = byId(`${definition.target}-db-history-status`);
        const button = byId(`${definition.target}-db-history-button`);
        const area = byId(`${definition.target}-db-history-plots`);
        if (status) status.textContent = tr("localMetricsLoading", "Loading saved history…");
        if (button) button.disabled = true;
        try {
            const result = await api(`/api/metrics/local/history?seconds=${current.range}&view=${id}`, { signal: controller.signal });
            if (token !== current.generation || !active(id) || !current.shown) return;
            const entries = Array.isArray(result.samples) ? result.samples
                .filter(row => Number.isSafeInteger(row?.at) && row.status).sort((a, b) => a.at - b.at) : [];
            if (area) {
                area.replaceChildren(...definition.groups.map(group => {
                    const rows = group.kind === "rate" ? rateRows(entries, group.fields) : gaugeRows(entries, group.fields);
                    return makePlot(group, rows);
                }));
                // Attach the same axis/hover machinery used by the live plots,
                // after the SVGs have entered the document.
                for (const svg of area.querySelectorAll("svg.local-panel-history-svg")) {
                    const plot = svg.historyPlot;
                    window.rustProxyChartScale?.axes(svg, plot.peak, plot.unit, plot.rows.length, {
                        top: 15 / 180, bottom: 170 / 180,
                        historyRows: plot.rows, historyNames: plot.names, historyRangeSeconds: current.range,
                    });
                    delete svg.historyPlot;
                }
            }
            if (status) status.textContent = entries.length
                ? `${entries.length} ${tr("localMetricsPoints", "points")} · ${duration(Number(result.step_seconds) || 0)}`
                : tr("localMetricsNoData", "No saved history yet");
        } catch (error) {
            if (token !== current.generation || controller.signal.aborted) return;
            if (status) status.textContent = `${tr("localMetricsLoadError", "Cannot read saved history")}: ${error.message}`;
            if (error.status === 401 && typeof lock === "function") lock();
        } finally {
            if (current.controller === controller) current.controller = null;
            if (token === current.generation) sync();
        }
    }
    function init() {
        for (const [id, definition] of Object.entries(common)) {
            const button = byId(`${definition.target}-db-history-button`);
            const panel = byId(`${definition.target}-db-history`);
            button?.addEventListener("click", () => {
                if (!enabled()) return;
                if (state[id].shown) { clear(id); sync(); return; }
                state[id].shown = true;
                panel.hidden = false;
                button.setAttribute("aria-expanded", "true");
                void load(id);
            });
            byId(`${definition.target}-db-history-range`)?.addEventListener("change", event => {
                state[id].range = Number(event.target.value);
                if (state[id].shown) void load(id);
            });
            if (definition.scope) byId(definition.scope)?.addEventListener("change", sync);
        }
        sync();
    }
    if (document.readyState === "loading") document.addEventListener("DOMContentLoaded", init, { once: true });
    else init();
    return { sync, clear, rateRows, gaugeRows, renderPlots, duration };
})();
