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
        return entries.map(entry => ({ at: Number(entry.at), values: fields.map(field => {
            const stats = entry.gauges?.[`${field[0]}.${field[1]}`];
            return stats && Number.isFinite(stats.avg) ? { min: stats.min, avg: stats.avg, max: stats.max } : get(entry.status, field);
        }) }));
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
    const statChoices = [["avg", "historyStatMean", "Mean"], ["max", "historyStatMax", "Max"], ["min", "historyStatMin", "Min"]];
    const statLabel = id => { const choice = statChoices.find(([value]) => value === id); return choice ? tr(choice[1], choice[2]) : id; };
    const statStorageKey = "rustproxy.historyChartStats";
    const statStore = (() => { try { const value = JSON.parse(localStorage.getItem(statStorageKey) || "{}"); return value && typeof value === "object" ? value : {}; } catch { return {}; } })();
    const statsFor = key => {
        const list = statStore[key];
        return Array.isArray(list) && list.length && list.every(id => statChoices.some(([value]) => value === id)) ? list : ["avg"];
    };
    function setStats(key, list) {
        if (list.length === 1 && list[0] === "avg") delete statStore[key]; else statStore[key] = list;
        try { localStorage.setItem(statStorageKey, JSON.stringify(statStore)); } catch { }
    }
    const barKinds = new Set(["rate", "bytes-rate"]);
    const barStorageKey = "rustproxy.historyChartBars";
    const barStore = (() => { try { const value = JSON.parse(localStorage.getItem(barStorageKey) || "[]"); return new Set(Array.isArray(value) ? value.filter(item => typeof item === "string") : []); } catch { return new Set(); } })();
    function setBars(key, on) {
        if (on) barStore.add(key); else barStore.delete(key);
        try { localStorage.setItem(barStorageKey, JSON.stringify([...barStore])); } catch { }
    }
    function barControl(on, change) {
        const button = document.createElement("button"); button.type = "button"; button.dataset.uiIconName = "none";
        button.className = "local-panel-history-bars";
        const label = tr(on ? "overviewChartAsLines" : "overviewChartAsBars", on ? "Show as lines" : "Show as bars");
        button.title = label; button.setAttribute("aria-label", label); button.setAttribute("aria-pressed", String(on));
        const icon = document.createElementNS(svgNS, "svg"); icon.setAttribute("viewBox", "0 0 16 16"); icon.setAttribute("aria-hidden", "true");
        const path = document.createElementNS(svgNS, "path");
        path.setAttribute("d", on ? "M1 12 L5 6 L9 9 L15 3" : "M2 14V8 M6 14V4 M10 14V9 M14 14V6");
        icon.append(path); button.append(icon);
        button.addEventListener("click", () => change(!on));
        return button;
    }
    const periodChoices = [
        ["second", "historyPeriodSecond", "Per second", 1], ["minute", "historyPeriodMinute", "Per minute", 60],
        ["hour", "historyPeriodHour", "Per hour", 3600], ["day", "historyPeriodDay", "Per day", 86400],
        ["week", "historyPeriodWeek", "Per week", 604800], ["month", "historyPeriodMonth", "Per month", 2592000],
    ];
    const periodStorageKey = "rustproxy.historyChartPeriods";
    const periodStore = (() => { try { const value = JSON.parse(localStorage.getItem(periodStorageKey) || "{}"); return value && typeof value === "object" ? value : {}; } catch { return {}; } })();
    function setPeriod(key, period) {
        if (period === "second") delete periodStore[key]; else periodStore[key] = period;
        try { localStorage.setItem(periodStorageKey, JSON.stringify(periodStore)); } catch { }
    }
    function medianGap(times) {
        const gaps = times.slice(1).map((at, index) => at - times[index]).filter(gap => gap > 0).sort((a, b) => a - b);
        return gaps[Math.floor(gaps.length / 2)] || 0;
    }
    function periodOptions(plot) {
        if (!barKinds.has(plot.kind)) return [];
        const times = plot.rows.map(row => row.at).filter(Number.isFinite);
        if (times.length < 2) return [];
        const span = times.at(-1) - times[0], step = medianGap(times);
        const options = periodChoices.filter(([id, , , seconds]) => id === "second" || (seconds >= step && seconds <= span && span / seconds <= 400));
        return options.length > 1 ? options : [];
    }
    function periodBounds(seconds, period) {
        const date = new Date(seconds * 1000);
        if (period === "minute") date.setSeconds(0, 0);
        else if (period === "hour") date.setMinutes(0, 0, 0);
        else {
            date.setHours(0, 0, 0, 0);
            if (period === "week") date.setDate(date.getDate() - (date.getDay() + 6) % 7);
            if (period === "month") date.setDate(1);
        }
        const start = date.getTime() / 1000;
        if (period === "minute") return [start, start + 60];
        if (period === "hour") return [start, start + 3600];
        if (period === "day") date.setDate(date.getDate() + 1);
        else if (period === "week") date.setDate(date.getDate() + 7);
        else date.setMonth(date.getMonth() + 1);
        return [start, date.getTime() / 1000];
    }
    function totalsPlot(plot, period) {
        const rows = plot.rows.filter(row => Number.isFinite(row.at)).sort((a, b) => a.at - b.at);
        const limit = 3 * medianGap(rows.map(row => row.at));
        const first = rows[0].at, last = rows.at(-1).at;
        const buckets = new Map();
        for (let index = 1; index < rows.length; index++) {
            const elapsed = rows[index].at - rows[index - 1].at;
            if (elapsed <= 0 || elapsed > limit) continue;
            const [start, end] = periodBounds(rows[index].at - elapsed / 2, period);
            const bucket = buckets.get(start) || { start, end, values: plot.names.map(() => null) };
            rows[index].values.forEach((value, series) => {
                const rate = statValue(value, "avg");
                if (rate !== null) bucket.values[series] = (bucket.values[series] ?? 0) + rate * elapsed;
            });
            buckets.set(start, bucket);
        }
        const list = [...buckets.values()].sort((a, b) => a.start - b.start);
        const amount = kind => kind === "bytes-rate" ? "bytes" : "count";
        const title = String(plot.title).replace(/\s*\((?:per second|na sekundę|bytes\/s|bajty\/s)\)$/i, "").replace(/\s+(?:per second|na sekundę)$/i, "");
        return {
            ...plot, title, fallback: title,
            kind: amount(plot.kind), kinds: plot.kinds?.map(amount),
            range: list.length ? { start: list[0].start, end: list.at(-1).end } : null,
            rows: list.map(bucket => ({ at: (bucket.start + bucket.end) / 2, span: bucket.end - bucket.start,
                partial: bucket.start < first || bucket.end > last, values: bucket.values })),
        };
    }
    function periodControl(options, value, change) {
        const select = document.createElement("select"); select.className = "local-panel-history-period";
        select.setAttribute("aria-label", tr("historyPeriodLabel", "Values per"));
        select.title = tr("historyPeriodHint", "Show the rate per second or the total for each calendar period");
        for (const [id, key, fallback] of options) { const option = document.createElement("option"); option.value = id; option.textContent = tr(key, fallback); select.append(option); }
        select.value = value;
        select.addEventListener("change", () => change(select.value));
        return select;
    }
    const isStat = value => value !== null && typeof value === "object";
    const statValue = (value, stat) => {
        const number = isStat(value) ? value[stat] : value;
        return typeof number === "number" && Number.isFinite(number) ? number : null;
    };
    function expandStats(plot) {
        const capable = plot.names.map((_, index) => plot.rows.some(row => isStat(row.values[index])));
        if (!capable.some(Boolean)) return { display: plot, stats: null };
        const key = plot.statKey || plot.title;
        const selected = statsFor(key);
        const series = plot.names.flatMap((_, index) => capable[index] ? selected.map(stat => ({ source: index, stat })) : [{ source: index, stat: null }]);
        const marked = selected.length > 1 || selected[0] !== "avg";
        return {
            stats: { key, selected },
            display: {
                ...plot,
                names: series.map(item => item.stat && marked ? `${plot.names[item.source]} · ${statLabel(item.stat)}` : plot.names[item.source]),
                rows: plot.rows.map(row => ({ at: row.at, values: series.map(item => statValue(row.values[item.source], item.stat || "avg")) })),
                colors: series.map(item => plot.colors?.[item.source] ?? item.source),
                kinds: plot.kinds && series.map(item => plot.kinds[item.source]),
                dashed: series.map((item, index) => (plot.dashed || []).includes(item.source) ? index : -1).filter(index => index >= 0),
                styles: series.map(item => item.stat && selected.length > 1 && item.stat !== "avg" ? item.stat : null),
            },
        };
    }
    function statControl(stats) {
        const group = document.createElement("div"); group.className = "local-panel-history-stats";
        group.setAttribute("role", "group"); group.setAttribute("aria-label", tr("historyStatLabel", "Statistic per step"));
        group.title = tr("historyStatHint", "Value shown for each step: mean, highest or lowest reading");
        for (const [id] of statChoices) {
            const button = document.createElement("button"); button.type = "button"; button.dataset.uiIconName = "none";
            const on = stats.selected.includes(id);
            button.textContent = statLabel(id); button.setAttribute("aria-pressed", String(on));
            button.disabled = on && stats.selected.length === 1;
            button.addEventListener("click", () => {
                const next = on ? stats.selected.filter(value => value !== id) : statChoices.map(([value]) => value).filter(value => value === id || stats.selected.includes(value));
                stats.onChange(next);
            });
            group.append(button);
        }
        return group;
    }
    function legendTable(group, valid, hidden, shown) {
        const table = document.createElement("table"); table.className = "local-panel-history-legend";
        const head = document.createElement("thead"), headRow = document.createElement("tr");
        const columns = group.totals ? [["", ""], ["historyStatSum", "Sum"], ["historyStatMean", "Mean"], ["historyStatMax", "Max"], ["historyStatLast", "Last"]]
            : [["", ""], ["historyStatMean", "Mean"], ["historyStatMin", "Min"], ["historyStatMax", "Max"], ["historyStatLast", "Last"]];
        for (const [key, fallback] of columns) {
            const cell = document.createElement("th"); cell.textContent = key ? tr(key, fallback) : ""; if (!key) cell.className = "is-name"; headRow.append(cell);
        }
        head.append(headRow); table.append(head);
        const body = document.createElement("tbody");
        const toggle = typeof group.onToggle === "function" && group.fields.length > 1;
        group.fields.forEach((field, index) => {
            const row = document.createElement("tr"); row.className = `local-panel-history-series-${group.colors?.[index] ?? index}`;
            if (group.styles?.[index]) row.classList.add(`is-stat-${group.styles[index]}`);
            const values = valid.map(item => item.values[index]).filter(value => value !== null);
            const kind = group.kinds?.[index] || group.kind;
            const show = value => value === null || value === undefined ? "—" : format(kind, value);
            const name = document.createElement("td"); name.className = "is-name";
            const entry = document.createElement(toggle ? "button" : "span");
            const text = document.createElement("span"); text.textContent = field[2]; text.title = field[2];
            entry.append(document.createElement("i"), text);
            if (toggle) {
                const off = hidden.has(index);
                entry.type = "button"; entry.dataset.uiIconName = "none";
                row.classList.toggle("is-off", off);
                entry.setAttribute("aria-pressed", String(!off));
                entry.title = tr("historySeriesToggle", "Show or hide this series");
                entry.disabled = !off && shown.length === 1;
                entry.addEventListener("click", () => group.onToggle(index));
            }
            name.append(entry); row.append(name);
            const total = values.length ? values.reduce((a, b) => a + b, 0) : null;
            const mean = values.length ? total / values.length : null;
            const cells = group.totals ? [total, mean, values.length ? Math.max(...values) : null, values.at(-1) ?? null]
                : [mean, values.length ? Math.min(...values) : null, values.length ? Math.max(...values) : null, values.at(-1) ?? null];
            for (const value of cells) {
                const cell = document.createElement("td"); cell.textContent = show(value); row.append(cell);
            }
            body.append(row);
        });
        table.append(body);
        return table;
    }
    function makePlot(group, rows) {
        const figure = document.createElement("figure"); figure.className = "local-panel-history-plot";
        const head = document.createElement("figcaption");
        const title = document.createElement("span"); title.className = "local-panel-history-title";
        title.textContent = tr(group.title, group.fallback); head.append(title); figure.append(head);
        const valid = rows.filter(row => Number.isFinite(row.at) && row.at > 0);
        const start = group.range?.start ?? valid[0]?.at, end = group.range?.end ?? valid.at(-1)?.at;
        if (valid.length < (group.range ? 1 : 2) || end <= start || !valid.some(row => row.values.some(value => value !== null))) {
            const empty = document.createElement("p"); empty.className = "fine";
            empty.textContent = tr("localMetricsNoData", "No saved history yet"); figure.append(empty); return figure;
        }
        figure.dataset.start = String(start); figure.dataset.end = String(end);
        if (group.period) head.append(periodControl(group.period.options, group.period.value, group.period.onChange));
        if (group.bars) head.append(barControl(group.bars.on, group.bars.onChange));
        if (group.stats) head.append(statControl(group.stats));
        const hidden = group.hidden || new Set();
        const shown = group.fields.map((_, index) => index).filter(index => !hidden.has(index));
        const peakOf = indexes => valid.flatMap(row => indexes.map(index => row.values[index]).filter(v => v !== null));
        const visible = peakOf(shown).length ? peakOf(shown) : peakOf(group.fields.map((_, index) => index));
        const max = Math.max(group.kind === "percent" ? 100 : 1e-9, ...visible);
        const svg = document.createElementNS(svgNS, "svg");
        svg.setAttribute("viewBox", "0 0 900 180"); svg.setAttribute("preserveAspectRatio", "none");
        svg.setAttribute("role", "img"); svg.setAttribute("aria-label", title.textContent);
        svg.classList.add("local-panel-history-svg");
        svg.historyPlot = {
            rows: valid, names: group.fields.map(field => field[2]), peak: max,
            unit: group.kind === "bytes-rate" ? "bytes/s" : group.kind,
        };
        const grid = document.createElementNS(svgNS, "path"); grid.setAttribute("class", "chart-grid");
        grid.setAttribute("d", "M0 50H900 M0 90H900 M0 130H900"); svg.append(grid);
        const ghosts = new Set(group.ghosts || []);
        const barred = group.bars?.on || group.totals ? shown.filter(index => !ghosts.has(index)) : [];
        const spacing = 900 / Math.max(1, valid.length - 1), slot = Math.min(450, spacing * 0.86);
        const barWidth = slot / Math.max(1, barred.length), barScale = (900 - slot) / 900;
        group.fields.forEach((field, index) => {
            const slotIndex = barred.indexOf(index);
            if (slotIndex >= 0) {
                const full = [], partial = [];
                let width = barWidth;
                for (const row of valid) {
                    const value = row.values[index];
                    if (value === null) continue;
                    let x;
                    if (row.span) {
                        const periodSlot = row.span / (end - start) * 900, inner = periodSlot * 0.86 / barred.length;
                        width = Math.min(width, inner);
                        x = (row.at - row.span / 2 - start) / (end - start) * 900 + periodSlot * 0.07 + inner * (slotIndex + 0.5);
                    } else x = ((row.at - start) / (end - start) * 900) * barScale + barWidth * (slotIndex + 0.5);
                    (row.partial ? partial : full).push(`M${x.toFixed(2)} 170V${Math.min(169.5, 170 - value / max * 155).toFixed(2)}`);
                }
                for (const [segments, extra] of [[full, ""], [partial, " is-partial"]]) {
                    if (!segments.length && extra) continue;
                    const line = document.createElementNS(svgNS, "path");
                    line.setAttribute("d", segments.join(""));
                    line.setAttribute("class", `local-panel-history-line is-bar${extra} local-panel-history-series-${group.colors?.[index] ?? index}`);
                    line.style.setProperty("stroke-width", String(Math.max(0.5, width * 0.9)), "important");
                    svg.append(line);
                }
                return;
            }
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
            if (group.styles?.[index]) line.classList.add(`is-stat-${group.styles[index]}`);
            if (hidden.has(index)) line.classList.add("is-off");
            svg.append(line);
        });
        figure.append(svg);
        const footer = document.createElement("div"); footer.className = "local-panel-history-footer";
        const dates = document.createElement("small");
        dates.textContent = `${new Date(start * 1000).toLocaleString()} — ${new Date(end * 1000).toLocaleString()}`;
        footer.append(dates, legendTable(group, valid, hidden, shown));
        figure.append(footer);
        return figure;
    }
    function toggleSeries(plot, index, total) {
        plot.hidden ||= new Set();
        if (plot.hidden.has(index)) plot.hidden.delete(index);
        else if (total - plot.hidden.size > 1) plot.hidden.add(index);
    }
    const focusSeries = (root, index) => root?.querySelectorAll(".local-panel-history-legend tbody button")[index]?.focus();
    function plotFigure(plot, handlers = {}) {
        const key = plot.statKey || plot.title;
        const options = handlers.period ? periodOptions(plot) : [];
        const period = options.some(([id]) => id === periodStore[key]) ? periodStore[key] : "second";
        const totals = period !== "second";
        const { display, stats } = totals ? { display: totalsPlot(plot, period), stats: null } : expandStats(plot);
        const figure = makePlot({
            period: options.length ? { options, value: period, onChange: value => handlers.period(key, value) } : null,
            bars: !totals && barKinds.has(plot.kind) && handlers.bars ? { on: barStore.has(key), onChange: on => handlers.bars(key, on) } : null,
            totals, range: display.range || null,
            ghosts: display.dashed || [],
            title: display.title, fallback: display.fallback, kind: display.kind, hidden: plot.hidden, colors: display.colors, kinds: display.kinds, styles: display.styles,
            onToggle: handlers.toggle && (index => handlers.toggle(index, display.names.length)),
            stats: stats && handlers.stats ? { selected: stats.selected, onChange: list => handlers.stats(stats.key, list) } : null,
            fields: display.names.map(name => [null, null, name]),
        }, display.rows);
        for (const index of display.dashed || []) {
            figure.querySelectorAll(".local-panel-history-line")[index]?.classList.add("is-ghost");
            figure.querySelectorAll(".local-panel-history-legend tbody tr")[index]?.classList.add("is-ghost");
        }
        return figure;
    }
    function expandable(figure, spec) {
        const caption = figure.querySelector("figcaption");
        if (!caption || !figure.querySelector("svg")) return figure;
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
        caption.append(button);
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
        const figure = plotFigure({ ...spec, rows: view.rows }, {
            toggle: (index, total) => {
                toggleSeries(spec, index, total); drawModal(); spec.refresh?.();
                focusSeries(byId("history-chart-body"), index);
            },
            stats: (key, list) => { setStats(key, list); spec.hidden = new Set(); drawModal(); spec.refresh?.(); },
            bars: (key, on) => { setBars(key, on); drawModal(); spec.refresh?.(); },
            period: (key, value) => { setPeriod(key, value); spec.hidden = new Set(); drawModal(); spec.refresh?.(); },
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
        const bounds = windowOf(rows);
        const start = Number(figure.dataset.start) || bounds.start, end = Number(figure.dataset.end) || bounds.end;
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
            const figure = expandable(plotFigure(plot, {
                toggle: (index, total) => { toggleSeries(plot, index, total); focusSeries(plot.refresh(), index); },
                stats: (key, list) => { setStats(key, list); plot.hidden = new Set(); plot.refresh(); },
                bars: (key, on) => { setBars(key, on); plot.refresh(); },
                period: (key, value) => { setPeriod(key, value); plot.hidden = new Set(); plot.refresh(); },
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
