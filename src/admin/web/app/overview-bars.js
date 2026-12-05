window.rustProxyOverviewBars = (() => {
    "use strict";
    const svgNS = "http://www.w3.org/2000/svg";
    const baselines = { 60: 55, 130: 120, 150: 137 };
    const observed = new WeakMap();
    const pending = new Set();
    let frame = 0;
    const eligible = id => ADMIN_DASHBOARD_BY_ID.get(id)?.bars === true;
    const chosen = () => new Set(window.rustProxyInlineLayout?.currentDraft?.()?.bars
        ?? window.rustProxyPreferences?.current?.()?.dashboard_bar_widgets ?? []);
    const baseline = svg => baselines[svg.viewBox?.baseVal?.height];
    const lines = svg => [...svg.children].filter(node => (node.tagName === "polyline" || node.tagName === "path")
        && !node.classList.contains("chart-grid") && !node.classList.contains("overview-bar"));
    function charts(card) {
        const marked = card.querySelectorAll("svg[data-bars]");
        return [...(marked.length ? marked : card.querySelectorAll("svg"))]
            .filter(svg => !svg.classList.contains("ui-icon") && baseline(svg) !== undefined && lines(svg).length);
    }
    function coordinates(node) {
        const raw = node.getAttribute(node.tagName === "polyline" ? "points" : "d") || "";
        const numbers = raw.match(/-?\d+(?:\.\d+)?/g)?.map(Number) || [];
        const output = [];
        for (let i = 0; i + 1 < numbers.length; i += 2) output.push([numbers[i], numbers[i + 1]]);
        return output;
    }
    function paint(svg) {
        const base = baseline(svg), width = svg.viewBox.baseVal.width;
        const series = lines(svg).map(node => ({ node, points: coordinates(node), visible: getComputedStyle(node).display !== "none" }));
        const shown = series.filter(item => item.visible && item.points.length);
        const xs = [...new Set(shown.flatMap(item => item.points.map(([x]) => x)))].sort((a, b) => a - b);
        const gaps = xs.slice(1).map((x, i) => x - xs[i]).filter(gap => gap > 0).sort((a, b) => a - b);
        const spacing = gaps[Math.floor(gaps.length / 2)] || width / Math.max(1, xs.length);
        const slot = Math.min(width / 2, spacing * 0.86);
        const bar = slot / Math.max(1, shown.length);
        const scale = width > slot ? (width - slot) / width : 1;
        for (const item of series) {
            let target = item.node.nextElementSibling;
            if (!target?.classList.contains("overview-bar")) {
                target = document.createElementNS(svgNS, "path");
                target.setAttribute("class", "overview-bar");
                item.node.after(target);
            }
            const index = shown.indexOf(item);
            if (index < 0) { target.setAttribute("d", ""); continue; }
            target.style.stroke = getComputedStyle(item.node).stroke;
            target.style.setProperty("stroke-width", String(Math.max(0.5, bar * 0.9)), "important");
            target.setAttribute("d", item.points.map(([x, y]) => {
                const center = x * scale + bar * (index + 0.5);
                return `M${center.toFixed(2)} ${base}V${Math.min(base - 0.5, y).toFixed(2)}`;
            }).join(""));
        }
    }
    function schedule(svg) {
        pending.add(svg);
        if (frame) return;
        frame = requestAnimationFrame(() => {
            frame = 0;
            for (const item of pending) if (item.classList.contains("is-bar-chart")) paint(item);
            pending.clear();
        });
    }
    function enable(svg) {
        svg.classList.add("is-bar-chart");
        if (!observed.has(svg)) {
            const observer = new MutationObserver(records => {
                if (records.some(record => !record.target.classList?.contains("overview-bar"))) schedule(svg);
            });
            observer.observe(svg, { subtree: true, attributes: true, attributeFilter: ["points", "d"], childList: true });
            observed.set(svg, observer);
        }
        schedule(svg);
    }
    function disable(svg) {
        svg.classList.remove("is-bar-chart");
        observed.get(svg)?.disconnect(); observed.delete(svg);
        for (const node of svg.querySelectorAll(".overview-bar")) node.remove();
    }
    function sync() {
        const selected = chosen();
        for (const card of document.querySelectorAll("[data-dashboard-widget]")) {
            const id = card.dataset.dashboardWidget;
            if (!eligible(id)) continue;
            const svgs = charts(card);
            if (!svgs.length) continue;
            const on = selected.has(id);
            for (const svg of svgs) if (on) { if (!svg.classList.contains("is-bar-chart")) enable(svg); } else if (svg.classList.contains("is-bar-chart")) disable(svg);
        }
    }
    return { sync };
})();
