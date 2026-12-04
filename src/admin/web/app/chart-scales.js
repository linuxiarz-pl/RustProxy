
window.rustProxyChartScale = (() => {
    const floors = { rate: 100, count: 10, ms: 100, bytes: 64 * 1024 * 1024, "bytes/s": 64 * 1024 };
    const ceilings = new Map();
    function peak(key, unit, series) {
        if (unit === "percent") return 100;
        const floor = floors[unit] ?? 1;
        let maximum = floor;
        for (const values of series) for (const value of values) {
            if (typeof value === "number" && Number.isFinite(value) && value >= 0)
                maximum = Math.max(maximum, value);
        }
        const magnitude = 10 ** Math.floor(Math.log10(maximum));
        const tick = [1, 2, 5, 10].find(n => n * magnitude >= maximum) ?? 10;
        const result = Math.max(ceilings.get(key) ?? 0, tick * magnitude);
        ceilings.set(key, result);
        return result;
    }

    function liveRate(values) {
        const samples = (Array.isArray(values) ? values : []).map(value =>
            typeof value === "number" && Number.isFinite(value) && value > 0 ? value : 0);
        const maximum = Math.max(0, ...samples);
        const recent = samples.slice(-24).sort((a, b) => a - b);
        const typical = recent.length ? recent[Math.floor((recent.length - 1) * 0.85)] : 0;
        const scale = Math.max(1, typical * 1.25);
        const points = samples.map((value, index) => {
            const x = index * 320 / Math.max(1, samples.length - 1);
            const y = 50 - Math.min(value / scale, 1) * 44;
            return `${x},${y}`;
        }).join(" ");
        return { points, peak: maximum, scale, clipped: maximum > scale };
    }
    function reset(prefix) {
        for (const key of ceilings.keys()) if (key.startsWith(prefix)) ceilings.delete(key);
    }

    function axisValue(value, unit) {
        if (value === 0) return "0";
        const n = Number(value);
        const digits = v => v < 1 ? 3 : v < 10 ? 2 : 1;
        const format = v => typeof formatNumber === "function" ? formatNumber(v, digits(v)) : v.toLocaleString(undefined, { maximumFractionDigits: digits(v) });
        if (unit === "bytes" || unit === "bytes/s") {
            let magnitude = n, suffix = "B";
            for (const next of ["KiB", "MiB", "GiB", "TiB"]) {
                if (magnitude < 1024) break;
                magnitude /= 1024; suffix = next;
            }
            return `${format(magnitude)} ${suffix}${unit === "bytes/s" ? "/s" : ""}`;
        }
        return `${format(n)}${unit === "percent" ? "%" : unit === "ms" ? " ms" : unit === "rate" ? "/s" : ""}`;
    }
    function lineSeries(svg) {
        const box = svg.viewBox?.baseVal, height = box?.height || svg.clientHeight || 1;
        return [...svg.querySelectorAll("polyline, path")].filter(node => !node.classList.contains("chart-grid") && !node.closest(".rp-chart-crosshair")).map(node => {
            const style = getComputedStyle(node);
            if (style.display === "none" || style.visibility === "hidden" || style.stroke === "none" || Number(style.strokeOpacity) === 0) return null;
            const numbers = (node.getAttribute(node.tagName.toLowerCase() === "polyline" ? "points" : "d") || "").match(/-?\d*\.?\d+(?:e[-+]?\d+)?/gi) || [];
            const points = []; for (let i = 0; i + 1 < numbers.length; i += 2) points.push([Number(numbers[i]), Number(numbers[i + 1])]);
            return points.length ? { node, points, color: style.stroke, height } : null;
        }).filter(Boolean);
    }
    function legendItems(svg) {
        const card = svg.closest(".card, .stat, .mini-live-chart, .vhost-chart, .docker-service-metrics, article") || svg.parentElement?.parentElement;
        if (!card) return [];
        const swatch = item => {
            const key = item.querySelector(":scope > i");
            for (const [node, pseudo] of [[key, null], [item, "::before"], [key, "::before"]]) {
                if (!node) continue;
                const style = getComputedStyle(node, pseudo), visible = value => value && value !== "rgba(0, 0, 0, 0)" && value !== "transparent";
                if (visible(style.backgroundColor)) return style.backgroundColor;
                for (const side of ["Top", "Left", "Bottom"]) if (parseFloat(style[`border${side}Width`]) > 0 && visible(style[`border${side}Color`])) return style[`border${side}Color`];
            }
            return "";
        };
        return [...card.querySelectorAll("[class*=legend] > span, [class*=legend] > *[class*=key], [class*=-key]")].filter(item => !item.closest("svg, .rp-chart-axis-host") && (item.querySelector(":scope > i") || /(^|\s)\S*(key|legend-)\S*/.test(item.className))).map(item => {
            const label = [...item.childNodes].filter(node => node.nodeType === 3 || (node.nodeType === 1 && !["B", "STRONG", "I"].includes(node.tagName))).map(node => node.textContent).join(" ").replace(/\s+/g, " ").trim();
            return label ? { label, color: swatch(item) } : null;
        }).filter(Boolean);
    }
    function seriesName(svg, series, index, legend, scales, total) {
        if (total < 2) return "";
        if (scales?.[index]) return scales[index][0];
        const byColor = legend.filter(item => item.color === series.color);
        if (byColor.length === 1) return byColor[0].label;
        if (legend.length === total) return legend[index].label;
        const token = `${series.node.id || ""} ${series.node.getAttribute("class") || ""}`.match(/(?:-|^)(h1|h2|h3|total|transform|hit|miss|bypass|open|exchange|rx|tx|[a-z0-9_]+?)-(?:line|sparkline)\b/i)?.[1];
        return token ? token.replace(/_/g, " ").toUpperCase() : "";
    }
    const hasHistoricTime = svg => Boolean(svg?.closest("#panel-overview") &&
        !window.rustProxyLocalHistory?.isReplaying?.() &&
        window.rustProxyOverviewSamples?.isHistory?.() &&
        window.rustProxyLocalHistory?.timestampAt?.(svg.rustProxyAxisData?.count || 0, 1) != null);
    function sampleTime(count, sample) {
        return window.rustProxyLocalHistory?.timestampAt?.(count, sample) ?? null;
    }
    function formatTimestamp(milliseconds, full = false, rangeOverride = null) {
        if (!Number.isFinite(milliseconds)) return "";
        const range = rangeOverride ?? window.rustProxyOverviewSamples?.getRange?.() ?? 600;
        const options = full
            ? { year: "numeric", month: "2-digit", day: "2-digit", hour: "2-digit", minute: "2-digit", second: "2-digit" }
            : range >= 86400
                ? { day: "2-digit", month: "2-digit", hour: "2-digit", minute: "2-digit" }
                : range <= 3600
                    ? { hour: "2-digit", minute: "2-digit", second: "2-digit" }
                    : { hour: "2-digit", minute: "2-digit" };
        return new Intl.DateTimeFormat(typeof locale === "function" ? locale() : undefined, options)
            .format(new Date(milliseconds));
    }
    // The following history plots show the bucket maximum rather than the last
    // gauge observation; their tooltips must explicitly identify that semantic.
    const historicPeakGaugeByChart = {
        "system-chart": "live_system.cpu_percent",
        "process-cpu-sparkline": "live_system.process_cpu_percent",
        "process-rss-sparkline": "live_system.process_rss_bytes",
        "cache-memory-sparkline": "cache.resident_bytes",
        "cache-transient-sparkline": "cache.transient_bytes",
        "cache-cold-sparkline": "cache.cold_bytes",
    };
    function crosshairValues(svg, event) {
        const data = svg.rustProxyAxisData, box = svg.getBoundingClientRect();
        if (!data || !box.width || !box.height) return null;
        const fx = Math.min(1, Math.max(0, (event.clientX - box.left) / box.width));
        const fy = Math.min(1, Math.max(0, (event.clientY - box.top) / box.height));
        const span = data.bottom - data.top || 1, ratio = y => Math.max(0, (data.bottom - y) / span);
        // Stored panel charts know the original samples. Use their exact values
        // and timestamps instead of attempting to infer them from SVG paths
        // (which may contain gaps for missing/reset counters).
        if (data.historyRows?.length) {
            const entries = data.historyRows, start = entries[0].at, end = entries.at(-1).at;
            const target = start + fx * (end - start);
            let index = 0;
            for (let i = 1; i < entries.length; i++) {
                if (Math.abs(entries[i].at - target) < Math.abs(entries[index].at - target)) index = i;
            }
            const selected = entries[index];
            const strokes = [...svg.querySelectorAll(".local-panel-history-line")].map(line => getComputedStyle(line).stroke);
            const rows = selected.values.flatMap((value, i) =>
                typeof value === "number" && Number.isFinite(value) ? [{
                    name: data.historyNames?.[i] || "",
                    color: strokes[i] || "currentColor",
                    value: axisValue(value, data.unit),
                    fy: data.bottom - Math.max(0, Math.min(1, value / data.peak)) * span,
                }] : []);
            return {
                box, fx, fy, snap: end > start ? (selected.at - start) / (end - start) : fx,
                y: `Y ${axisValue(data.peak * ratio(fy), data.unit)}`,
                sample: index + 1, count: entries.length, rows,
                historicPeak: false, timestamp: selected.at * 1000,
            };
        }
        const scales = Array.isArray(data.seriesScales) && data.seriesScales.length ? data.seriesScales : null;
        const series = lineSeries(svg), width = svg.viewBox?.baseVal?.width || box.width;
        let snap = fx, sample = data.count > 1 ? Math.round(fx * (data.count - 1)) + 1 : data.count;
        const rows = [];
        if (series.length) {
            const xs = series[0].points.map(([x]) => x), target = fx * width;
            let index = 0; for (let i = 1; i < xs.length; i++) if (Math.abs(xs[i] - target) < Math.abs(xs[index] - target)) index = i;
            snap = xs[index] / width;
            sample = data.count ? Math.min(data.count, Math.max(1, data.count - (xs.length - 1 - index))) : index + 1;
            const legend = legendItems(svg);
            series.forEach((line, i) => {
                const point = line.points.reduce((best, current) => Math.abs(current[0] - xs[index]) < Math.abs(best[0] - xs[index]) ? current : best, line.points[0]);
                const peak = scales?.[i]?.[1] ?? data.peak, fraction = point[1] / line.height;
                rows.push({ name: seriesName(svg, line, i, legend, scales, series.length), color: line.color, value: axisValue(peak * ratio(fraction), data.unit), fy: fraction });
            });
        }
        const y = scales ? "" : `Y ${axisValue(data.peak * ratio(fy), data.unit)}`;
        const sampleWindow = hasHistoricTime(svg)
            ? window.rustProxyLocalHistory?.sampleWindowAt?.(data.count, sample) : null;
        const peakGauge = historicPeakGaugeByChart[svg.id];
        return { box, fx, fy, snap, y, sample, count: data.count, rows,
            historicPeak: Boolean(peakGauge && sampleWindow?.gauges?.[peakGauge]),
            timestamp: hasHistoricTime(svg) ? sampleTime(data.count, sample) : null };
    }
    let activeCrosshair = null;
    function attachCrosshair(host, svg) {
        const cross = document.createElement("div"); cross.className = "rp-chart-crosshair"; cross.hidden = true; cross.setAttribute("aria-hidden", "true");
        const vertical = document.createElement("i"), horizontal = document.createElement("i"), yLabel = document.createElement("span"), dots = document.createElement("div"), tip = document.createElement("div");
        vertical.className = "rp-chart-crosshair-v"; horizontal.className = "rp-chart-crosshair-h"; yLabel.className = "rp-chart-crosshair-y"; dots.className = "rp-chart-crosshair-dots"; tip.className = "rp-chart-tooltip";
        cross.append(vertical, horizontal, yLabel, dots, tip); host.append(cross);
        let frame = 0, last = null;
        const draw = () => {
            frame = 0; if (!last || !host.isConnected) return;
            const values = crosshairValues(svg, last); if (!values) { cross.hidden = true; return; }
            const hostBox = host.getBoundingClientRect(), scale = host.offsetWidth ? hostBox.width / host.offsetWidth : 1;
            const left = (values.box.left - hostBox.left) / scale, top = (values.box.top - hostBox.top) / scale, width = values.box.width / scale, height = values.box.height / scale;
            const x = left + values.snap * width, y = top + values.fy * height, pointerX = left + values.fx * width;
            cross.style.setProperty("--rp-cross-left", `${left}px`); cross.style.setProperty("--rp-cross-top", `${top}px`);
            cross.style.setProperty("--rp-cross-width", `${width}px`); cross.style.setProperty("--rp-cross-height", `${height}px`);
            cross.style.setProperty("--rp-cross-x", `${x}px`); cross.style.setProperty("--rp-cross-y", `${y}px`);
            yLabel.textContent = values.y; yLabel.hidden = !values.y;
            dots.replaceChildren(...values.rows.map(row => { const dot = document.createElement("i"); dot.style.left = `${x}px`; dot.style.top = `${top + row.fy * height}px`; dot.style.background = row.color; return dot; }));
            const head = document.createElement("b");
            head.textContent = values.timestamp != null
                ? `${formatTimestamp(values.timestamp, true)} · ${t("chartAxisSample")} ${values.sample}/${values.count}`
                : values.count ? `${t("chartAxisSample")} ${values.sample}/${values.count}` : "–";
            if (values.historicPeak) {
                head.textContent += " · max";
                head.title = typeof t === "function" ? t("chartAxisHistoricPeak") : "Peak during saved sampling interval";
            } else head.removeAttribute("title");
            tip.replaceChildren(head, ...values.rows.map(row => {
                const line = document.createElement("span"), key = document.createElement("i"), name = document.createElement("span"), value = document.createElement("strong");
                key.style.background = row.color; name.textContent = row.name; value.textContent = row.value; line.append(key, name, value); return line;
            }));
            tip.hidden = !values.rows.length && values.timestamp == null; cross.hidden = false;
            if (activeCrosshair && activeCrosshair !== cross) activeCrosshair.hidden = true; activeCrosshair = cross;
            const hostWidth = host.offsetWidth, tipWidth = tip.offsetWidth || 160, tipHeight = tip.offsetHeight || 40;
            const tipLeft = pointerX + 14 + tipWidth > hostWidth ? Math.max(0, pointerX - 14 - tipWidth) : pointerX + 14;
            tip.style.left = `${tipLeft}px`; tip.style.top = `${Math.max(0, Math.min(top + height - tipHeight, y - tipHeight / 2))}px`;
        };
        const move = event => { if (!tooltipsOn() || event.target.closest?.(".rp-chart-axis-x, .rp-chart-axis-series")) { cross.hidden = true; return; } last = event; if (!frame) frame = requestAnimationFrame(draw); };
        const leave = () => { last = null; cross.hidden = true; };
        host.addEventListener("pointermove", move); host.addEventListener("pointerdown", move);
        host.addEventListener("pointerleave", leave); host.addEventListener("pointercancel", leave);
    }
    function setAxisText(node, value) {
        if (node.textContent !== value) node.textContent = value;
    }
    const axesOn = () => document.documentElement.dataset.chartAxes === "true";
    const tooltipsOn = () => document.documentElement.dataset.chartTooltips === "true";
    const axesWanted = svg => axesOn() || tooltipsOn() || hasHistoricTime(svg) || Boolean(svg?.rustProxyAxisData?.historyRows?.length);
    function renderAxes(svg) {
        if (!svg?.isConnected || !svg.rustProxyAxisData) return;
        let host = svg.parentElement;
        if (!host?.classList.contains("rp-chart-axis-host")) {
            host = document.createElement("div");
            host.className = "rp-chart-axis-host";
            svg.before(host);
            host.append(svg);
            const overlay = document.createElement("div");
            overlay.className = "rp-chart-axis-y";
            overlay.setAttribute("aria-hidden", "true");
            for (const name of ["top", "middle", "bottom"]) {
                const tick = document.createElement("span");
                tick.className = `rp-chart-axis-${name}`;
                overlay.append(tick);
            }
            const perSeries = document.createElement("div");
            perSeries.className = "rp-chart-axis-series";
            perSeries.hidden = true;
            const x = document.createElement("div");
            x.className = "rp-chart-axis-x";
            x.setAttribute("aria-label", "X");
            for (const name of ["start", "caption", "end"]) {
                const tick = document.createElement("span");
                tick.className = `rp-chart-axis-${name}`;
                x.append(tick);
            }
            host.append(overlay, perSeries, x);
            attachCrosshair(host, svg);
        }
        const { peak: maximum, unit, count, top, bottom, clipped, seriesScales, historyRows, historyRangeSeconds } = svg.rustProxyAxisData;
        const panelTime = Array.isArray(historyRows) && historyRows.length > 0;
        const timeAxis = panelTime || hasHistoricTime(svg);
        const timeAt = index => panelTime ? historyRows[index]?.at * 1000 : sampleTime(count, index + 1);
        const timeLabel = index => formatTimestamp(timeAt(index), false, panelTime ? historyRangeSeconds : null);
        host.classList.toggle("rp-chart-axis-off", !axesOn() && !timeAxis);
        host.classList.toggle("rp-chart-axis-time-only", !axesOn() && timeAxis);
        const compact = svg.closest(".stat-chart") !== null;
        host.classList.toggle("rp-chart-axis-compact", compact);
        const multi = Array.isArray(seriesScales) && seriesScales.length > 0;
        host.classList.toggle("rp-chart-axis-multiple", multi);
        const perSeries = host.querySelector(".rp-chart-axis-series");
        perSeries.hidden = !multi;
        if (multi) {
            const values = seriesScales.map(([name, value]) => `${name}: 0–${axisValue(value, unit)}`);
            if (perSeries.dataset.values !== values.join("|")) {
                perSeries.replaceChildren(...values.map(value => {
                    const label = document.createElement("span");
                    label.textContent = value;
                    return label;
                }));
                perSeries.dataset.values = values.join("|");
            }
        }
        host.style.setProperty("--rp-axis-top", `${Math.round(top * 1000) / 10}%`);
        host.style.setProperty("--rp-axis-bottom", `${Math.round(bottom * 1000) / 10}%`);
        setAxisText(host.querySelector(".rp-chart-axis-top"), `Y ${axisValue(maximum, unit)}${clipped ? " ↑" : ""}`);
        setAxisText(host.querySelector(".rp-chart-axis-middle"), axisValue(maximum / 2, unit));
        setAxisText(host.querySelector(".rp-chart-axis-bottom"), "0");
        setAxisText(host.querySelector(".rp-chart-axis-start"), timeAxis
            ? timeLabel(0)
            : compact && !multi ? `Y 0–${axisValue(maximum, unit)}` : count ? "1" : "–");
        setAxisText(host.querySelector(".rp-chart-axis-caption"), timeAxis
            ? (typeof t === "function" ? t("chartAxisTime") : "sample times")
            : `X · ${typeof t === "function" ? t("chartAxisSamples") : "samples"}`);
        setAxisText(host.querySelector(".rp-chart-axis-end"), timeAxis
            ? timeLabel(count - 1)
            : count ? (compact ? `1–${count}` : String(count)) : "–");
        host.querySelector(".rp-chart-axis-x").title = timeAxis
            ? (typeof t === "function" ? t("chartAxisTimeHint") : "Actual sample timestamps")
            : (typeof t === "function" ? t("chartAxisSamplesHint") : "Sample indices, not elapsed time");
    }
    function axes(target, peakValue, unit, count,
        { top = 0.08, bottom = 0.92, clipped = false, seriesScales = null,
            historyRows = null, historyNames = null, historyRangeSeconds = null } = {}) {
        const node = typeof target === "string" ? document.getElementById(target) : target;
        const svg = node?.tagName?.toLowerCase() === "svg" ? node : node?.ownerSVGElement;
        if (!svg || svg.classList.contains("ui-icon")) return;
        svg.rustProxyAxisData = {
            peak: Number.isFinite(peakValue) && peakValue > 0 ? peakValue : 1,
            unit, count: Number.isInteger(count) && count > 0 ? count : 0,
            top: Math.min(1, Math.max(0, top)), bottom: Math.min(1, Math.max(0, bottom)), clipped: clipped === true,
            seriesScales: Array.isArray(seriesScales) ? seriesScales.filter(row =>
                Array.isArray(row) && typeof row[0] === "string" && Number.isFinite(row[1]) && row[1] >= 0) : null,
            historyRows: Array.isArray(historyRows) ? historyRows : null,
            historyNames: Array.isArray(historyNames) ? historyNames : null,
            historyRangeSeconds: Number.isFinite(historyRangeSeconds) ? historyRangeSeconds : null,
        };
        if (axesWanted(svg)) renderAxes(svg);
        else if (svg.parentElement?.classList.contains("rp-chart-axis-host")) {
            const host = svg.parentElement;
            host.before(svg); host.remove();
        }
    }
    function refreshAxes() {
        for (const svg of document.querySelectorAll("svg:not(.ui-icon)")) {
            if (axesWanted(svg) && svg.rustProxyAxisData) renderAxes(svg);
            else if (!axesWanted(svg) && svg.parentElement?.classList.contains("rp-chart-axis-host")) {
                const host = svg.parentElement;
                host.before(svg);
                host.remove();
            }
        }
    }
    return { peak, liveRate, reset, axes, refreshAxes, axisValue, formatTimestamp };
})();
