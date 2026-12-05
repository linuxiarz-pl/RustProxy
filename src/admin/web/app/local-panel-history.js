window.rustProxyLocalPanelHistory = (() => {
    "use strict";
    const ranges = [3600, 21600, 86400, 172800, 604800, 2592000, 7776000, 31536000];
    const settings = () => typeof envelope !== "undefined" ? envelope?.config?.local_metrics : null;
    const enabled = () => settings()?.enabled === true;
    const tr = (key, fallback) => typeof t === "function" ? t(key) : fallback;
    const byId = id => document.getElementById(id);
    const duration = value => value >= 86400 && value % 86400 === 0 ? `${value / 86400} d`
        : value >= 3600 && value % 3600 === 0 ? `${value / 3600} h`
            : value >= 60 ? `${Math.round(value / 60)} min` : `${value} s`;
    const common = {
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
                    : kind === "number" ? value.toFixed(2)
                    : kind === "bytes-rate" ? `${bytes(value)}/s` : bytes(value);
    const svgNS = "http://www.w3.org/2000/svg";
    const steps = [1, 2, 5, 10, 15, 30, 60, 120, 300, 600, 900, 1800, 3600, 7200, 10800, 14400, 21600, 28800, 43200, 86400];
    const fineStep = seconds => steps.find(value => value >= Math.ceil(seconds / 600)) || 86400;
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
        const hidden = group.hidden || new Set();
        const shown = group.fields.map((_, index) => index).filter(index => !hidden.has(index));
        const peakOf = indexes => valid.flatMap(row => indexes.map(index => row.values[index]).filter(v => v !== null));
        const visible = peakOf(shown).length ? peakOf(shown) : peakOf(group.fields.map((_, index) => index));
        const max = Math.max(group.kind === "percent" ? 100 : 1e-9, ...visible);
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
            for (const row of hidden.has(index) ? [] : valid) {
                const value = row.values[index];
                if (value === null) { drawing = false; continue; }
                const x = ((row.at - start) / (end - start) * 900).toFixed(2);
                const y = (170 - value / max * 155).toFixed(2);
                path += `${drawing ? " L" : " M"}${x},${y}`; drawing = true;
            }
            const line = document.createElementNS(svgNS, "path");
            line.setAttribute("d", path.trim());
            line.setAttribute("class", `local-panel-history-line local-panel-history-series-${group.colors?.[index] ?? index}`);
            if (hidden.has(index)) line.classList.add("is-off");
            svg.append(line);
        });
        figure.append(svg);
        const footer = document.createElement("div"); footer.className = "local-panel-history-footer";
        const dates = document.createElement("small");
        dates.textContent = `${new Date(start * 1000).toLocaleString()} — ${new Date(end * 1000).toLocaleString()}`;
        footer.append(dates);
        const legend = document.createElement("div"); legend.className = "local-panel-history-legend";
        group.fields.forEach((field, index) => {
            const toggle = typeof group.onToggle === "function" && group.fields.length > 1;
            const entry = document.createElement(toggle ? "button" : "span");
            entry.className = `local-panel-history-series-${group.colors?.[index] ?? index}`;
            const mark = document.createElement("i"); const values = valid.map(row => row.values[index]);
            const recent = values.findLast(value => value !== null);
            entry.append(mark, document.createTextNode(`${field[2]}: ${recent === undefined ? "—" : format(group.kinds?.[index] || group.kind, recent)}`));
            if (toggle) {
                const off = hidden.has(index);
                entry.type = "button"; entry.dataset.uiIconName = "none";
                entry.classList.toggle("is-off", off);
                entry.setAttribute("aria-pressed", String(!off));
                entry.title = tr("historySeriesToggle", "Show or hide this series");
                entry.disabled = !off && shown.length === 1;
                entry.addEventListener("click", () => group.onToggle(index));
            }
            legend.append(entry);
        });
        footer.append(legend); figure.append(footer);
        return figure;
    }
    function toggleSeries(plot, index) {
        plot.hidden ||= new Set();
        if (plot.hidden.has(index)) plot.hidden.delete(index);
        else if (plot.names.length - plot.hidden.size > 1) plot.hidden.add(index);
    }
    const focusSeries = (root, index) => root?.querySelectorAll(".local-panel-history-legend>button")[index]?.focus();
    function plotFigure(plot, onToggle) {
        const figure = makePlot({
            title: plot.title, fallback: plot.fallback, kind: plot.kind, hidden: plot.hidden, onToggle, colors: plot.colors, kinds: plot.kinds,
            fields: plot.names.map(name => [null, null, name]),
        }, plot.rows);
        for (const index of plot.dashed || []) {
            figure.querySelectorAll(".local-panel-history-line")[index]?.classList.add("is-ghost");
            figure.querySelectorAll(".local-panel-history-legend>*")[index]?.classList.add("is-ghost");
        }
        return figure;
    }
    function expandable(figure, spec) {
        const caption = figure.querySelector("figcaption");
        if (!caption || !figure.querySelector("svg")) return figure;
        const title = document.createElement("span"); title.textContent = caption.textContent;
        const button = document.createElement("button");
        const label = tr("historyChartOpen", "Enlarge chart");
        button.type = "button"; button.className = "rp-info-icon local-panel-history-expand";
        button.title = label; button.setAttribute("aria-label", label); button.dataset.uiIconName = "none";
        const icon = document.createElementNS(svgNS, "svg");
        icon.setAttribute("viewBox", "0 0 24 24"); icon.setAttribute("aria-hidden", "true");
        const path = document.createElementNS(svgNS, "path");
        path.setAttribute("d", "M15 3h6v6M9 21H3v-6M21 3l-7 7M3 21l7-7");
        icon.append(path); button.append(icon);
        button.addEventListener("click", () => openChart(spec));
        caption.replaceChildren(title, button);
        return figure;
    }
    const modal = { spec: null, stack: [], view: null, controller: null, token: 0 };
    const windowOf = rows => {
        const valid = rows.filter(row => Number.isSafeInteger(row.at) && row.at > 0);
        return { start: valid[0]?.at, end: valid.at(-1)?.at };
    };
    function modalStatus(text) { const node = byId("history-chart-status"); if (node) node.textContent = text; }
    function stepStatus(view) {
        const points = view.rows.filter(row => row.values.some(value => value !== null)).length;
        return view.step ? `${tr("localMetricsHistoryStep", "step")} ${duration(view.step)} · ${points} ${tr("localMetricsPoints", "points")}`
            : `${points} ${tr("localMetricsPoints", "points")}`;
    }
    function drawModal() {
        const body = byId("history-chart-body"), view = modal.view, spec = modal.spec;
        if (!body || !view || !spec) return;
        const figure = plotFigure({ ...spec, rows: view.rows }, index => {
            toggleSeries(spec, index); drawModal(); spec.refresh?.();
            focusSeries(byId("history-chart-body"), index);
        });
        figure.classList.add("is-large");
        body.replaceChildren(figure);
        const svg = figure.querySelector("svg.local-panel-history-svg");
        if (svg) {
            const plot = svg.historyPlot;
            window.rustProxyChartScale?.axes(svg, plot.peak, plot.unit, plot.rows.length, {
                top: 15 / 180, bottom: 170 / 180,
                historyRows: plot.rows, historyNames: plot.names, historyRangeSeconds: Math.max(1, view.end - view.start),
            });
            delete svg.historyPlot;
            attachZoom(figure, svg, view.rows);
        }
        byId("history-chart-back").hidden = !modal.stack.length;
        byId("history-chart-reset").hidden = modal.stack.length < 2;
    }
    async function fetchView(view) {
        if (!modal.spec?.load) { modalStatus(stepStatus(view)); return; }
        const token = ++modal.token;
        modal.controller?.abort();
        const controller = new AbortController(); modal.controller = controller;
        modalStatus(tr("localMetricsLoading", "Loading saved history…"));
        try {
            const result = await modal.spec.load({ start: view.start, end: view.end, step: fineStep(view.end - view.start) }, controller.signal);
            if (token !== modal.token || modal.view !== view) return;
            view.rows = result.rows; view.step = result.step;
            drawModal();
            modalStatus(stepStatus(view));
        } catch (error) {
            if (controller.signal.aborted || token !== modal.token) return;
            modalStatus(`${tr("localMetricsLoadError", "Cannot read saved history")}: ${error.message}`);
            if (error.status === 401 && typeof lock === "function") lock();
        } finally {
            if (modal.controller === controller) modal.controller = null;
        }
    }
    function zoomTo(start, end) {
        if (!modal.view || end - start < 60) return;
        modal.stack.push(modal.view);
        const view = { start, end, step: 0, rows: modal.view.rows.filter(row => row.at >= start && row.at <= end) };
        modal.view = view;
        drawModal();
        void fetchView(view);
    }
    function zoomBack(all) {
        if (!modal.stack.length) return;
        modal.view = all ? modal.stack[0] : modal.stack.pop();
        if (all) modal.stack = [];
        modal.token++; modal.controller?.abort();
        drawModal();
        modalStatus(stepStatus(modal.view));
    }
    function attachZoom(figure, svg, rows) {
        const { start, end } = windowOf(rows);
        if (!(end > start)) return;
        const band = document.createElement("div"); band.className = "local-panel-history-zoom"; band.hidden = true;
        figure.append(band);
        let drag = null;
        const paint = () => {
            const box = figure.getBoundingClientRect();
            const left = Math.max(drag.rect.left, Math.min(drag.origin, drag.current));
            const right = Math.min(drag.rect.right, Math.max(drag.origin, drag.current));
            Object.assign(band.style, {
                left: `${left - box.left}px`, width: `${Math.max(0, right - left)}px`,
                top: `${drag.rect.top - box.top}px`, height: `${drag.rect.height}px`,
            });
            band.hidden = false;
        };
        svg.addEventListener("pointerdown", event => {
            if (event.button !== 0) return;
            drag = { rect: svg.getBoundingClientRect(), origin: event.clientX, current: event.clientX };
            svg.setPointerCapture(event.pointerId);
            event.preventDefault();
        });
        svg.addEventListener("pointermove", event => { if (drag) { drag.current = event.clientX; paint(); } });
        const finish = event => {
            if (!drag) return;
            const { rect, origin } = drag; drag = null; band.hidden = true;
            if (svg.hasPointerCapture?.(event.pointerId)) svg.releasePointerCapture(event.pointerId);
            if (event.type !== "pointerup" || Math.abs(event.clientX - origin) < 8) return;
            const time = x => start + Math.min(1, Math.max(0, (x - rect.left) / rect.width)) * (end - start);
            zoomTo(Math.floor(time(Math.min(origin, event.clientX))), Math.ceil(time(Math.max(origin, event.clientX))));
        };
        svg.addEventListener("pointerup", finish);
        svg.addEventListener("pointercancel", finish);
        svg.addEventListener("dblclick", () => zoomBack(true));
    }
    function openChart(spec) {
        const dialog = byId("history-chart-dialog");
        if (!dialog) return;
        const bounds = windowOf(spec.rows);
        modal.spec = spec; modal.stack = []; modal.token++; modal.controller?.abort();
        modal.view = { start: spec.start ?? bounds.start, end: spec.end ?? bounds.end, step: spec.step || 0, rows: spec.rows };
        byId("history-chart-title").textContent = spec.title;
        byId("history-chart-context").textContent = spec.context || "";
        if (!dialog.open) dialog.showModal();
        drawModal();
        void fetchView(modal.view);
    }
    function mount(figure, rangeSeconds) {
        const svg = figure.querySelector("svg.local-panel-history-svg");
        const plot = svg?.historyPlot;
        if (!plot) return;
        window.rustProxyChartScale?.axes(svg, plot.peak, plot.unit, plot.rows.length, {
            top: 15 / 180, bottom: 170 / 180,
            historyRows: plot.rows, historyNames: plot.names, historyRangeSeconds: rangeSeconds,
        });
        delete svg.historyPlot;
    }
    function renderPlots(area, plots, rangeSeconds) {
        const build = plot => {
            const figure = expandable(plotFigure(plot, index => {
                toggleSeries(plot, index);
                focusSeries(plot.refresh(), index);
            }), plot);
            plot.refresh = () => {
                if (!figure.isConnected) return null;
                const next = build(plot);
                figure.replaceWith(next); mount(next, rangeSeconds);
                return next;
            };
            return figure;
        };
        const figures = plots.map(build);
        area.replaceChildren(...figures);
        for (const figure of figures) mount(figure, rangeSeconds);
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
                const retention = Math.min(31536000, (Number(settings().retention_hours) || 24) * 3600);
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
                const range = current.range, end = Math.floor(Date.now() / 1000);
                const rowsFor = (group, list) => group.kind === "rate" ? rateRows(list, group.fields) : gaugeRows(list, group.fields);
                renderPlots(area, definition.groups.map(group => {
                    const rows = rowsFor(group, entries);
                    return {
                        title: tr(group.title, group.fallback), fallback: group.fallback, kind: group.kind,
                        names: group.fields.map(field => field[2]), rows, start: end - range, end,
                        step: Number(result.step_seconds) || 0,
                        context: `${(id === "system" ? byId("settings-tab-system-info") : document.querySelector(`.nav[data-panel="${id}"] b`))?.textContent?.trim() || ""} · ${duration(range)}`,
                        load: async (view, signal) => {
                            const query = new URLSearchParams({ seconds: String(Math.max(60, view.end - view.start)), until: String(view.end), step: String(view.step), view: id });
                            const detail = await api(`/api/metrics/local/history?${query}`, { signal });
                            const list = (Array.isArray(detail.samples) ? detail.samples : [])
                                .filter(row => Number.isSafeInteger(row?.at) && row.status).sort((a, b) => a.at - b.at);
                            return { rows: rowsFor(group, list), step: Number(detail.step_seconds) || 0 };
                        },
                    };
                }), current.range);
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
        const dialog = byId("history-chart-dialog");
        byId("history-chart-close")?.addEventListener("click", () => dialog.close());
        byId("history-chart-back")?.addEventListener("click", () => zoomBack(false));
        byId("history-chart-reset")?.addEventListener("click", () => zoomBack(true));
        dialog?.addEventListener("close", () => {
            modal.token++; modal.controller?.abort(); modal.controller = null;
            modal.spec = null; modal.view = null; modal.stack = [];
            byId("history-chart-body")?.replaceChildren();
        });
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
    return { sync, clear, rateRows, gaugeRows, renderPlots, duration, openChart };
})();
