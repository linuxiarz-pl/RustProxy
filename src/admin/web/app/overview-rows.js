window.rustProxyOverviewRows = (() => {
    const grid = document.getElementById("dashboard-overview-grid");
    const MAX_ROWS = 32, ROW_DIVISIONS = 2, FALLBACK_STAT = 84, MIN_INTERVAL_MS = 1500, SHRINK_CONFIRMATIONS = 3;
    const MIN_CARD_WIDTH = { value: 150, value_chart: 210, chart: 300, panel: 340, table: 640 };
    const noop = { schedule() { }, flush() { }, setHeights() { }, setAutoFit() { }, reveal() { }, dataReady() { }, rowsFor() { return null; }, fitFor() { return null; } };
    if (!grid) return noop;
    let heights = null, frame = 0, lastRun = 0, lastWidth = 0, autoFit = true, positions = null, lastGeometry = null;
    const state = new Map();
    const shrinkVotes = new Map();
    const cards = () => [...grid.children].filter(node => node.dataset.dashboardWidget);

    function enabled() {
        if (grid.dataset.overviewLayoutMode !== "custom") return false;
        return getComputedStyle(grid).getPropertyValue("--overview-row-units").trim() !== "off";
    }
    function clear() {
        grid.classList.remove("has-row-units");
        grid.style.removeProperty("--overview-row-unit");
        for (const node of cards()) { node.style.removeProperty("--overview-rows"); delete node.dataset.dashboardRows; }
        clearFit();
        state.clear(); shrinkVotes.clear();
    }
    function clearFit() {
        grid.classList.remove("has-auto-placement");
        for (const node of cards()) {
            for (const name of ["--overview-col", "--overview-cols", "--overview-row"]) node.style.removeProperty(name);
        }
        for (const node of cards()) {
            if (node.dataset.dashboardFit === undefined) continue;
            node.style.removeProperty("--overview-widget-placement");
            delete node.dataset.dashboardFit;
        }
    }
    function setSpan(node, span, columns) {
        node.style.setProperty("--overview-widget-placement", span >= columns ? "1/-1" : `auto/span ${span}`);
        node.dataset.dashboardFit = String(Math.min(span, columns));
    }
    const spanOf = card => card.last - card.first + 1;
    function widgetType(node) {
        return typeof dashboardWidgetType === "function" ? dashboardWidgetType(node.dataset.dashboardWidget) : "value";
    }
    function widenToMinimum(items, geometry) {
        const columns = geometry.starts.length;
        const column = geometry.starts.length > 1 ? geometry.starts[1] - geometry.starts[0] : 0;
        if (!column) return;
        const columnGap = column - geometry.tracks[0];
        for (const node of items) {
            const card = place(node, geometry);
            const minimum = MIN_CARD_WIDTH[widgetType(node)] ?? MIN_CARD_WIDTH.value;
            const needed = Math.min(columns, Math.ceil((minimum + columnGap) / column - 0.02));
            if (needed > spanOf(card)) setSpan(node, needed, columns);
        }
    }
    // Measuring forces a layout of the whole document. While Overview is
    // hidden there is nothing to measure; remember it and re-run once the
    // grid is shown again (the ResizeObserver below fires on that change).
    let hiddenPending = false;
    function apply() {
        frame = 0;
        if (grid.closest(".panel")?.hidden) { hiddenPending = true; return; }
        if (!grid.getClientRects().length || grid.classList.contains("is-overview-sorting") || grid.classList.contains("is-manual-dragging")) return;
        if (!enabled()) { if (grid.classList.contains("has-row-units")) clear(); return; }
        lastRun = performance.now();
        lastWidth = grid.clientWidth;
        const items = cards().filter(node => !node.hidden && node.getClientRects().length);
        if (!items.length) return;
        clearFit();
        const editing = grid.classList.contains("is-unlocked");
        if (editing) grid.classList.remove("is-unlocked");
        grid.classList.add("has-row-units", "is-measuring-rows");
        const zoom = zoomOf();
        if (autoFit) {
            const preliminary = gridGeometry(1, zoom);
            if (preliminary) widenToMinimum(items, preliminary);
        }
        const natural = items.map(node => node.getBoundingClientRect().height / zoom);
        grid.classList.remove("is-measuring-rows");
        if (editing) grid.classList.add("is-unlocked");
        const gap = parseFloat(getComputedStyle(grid).rowGap) || 0;
        const isStat = node => node.classList.contains("stat");
        const stats = natural.filter((_, index) => isStat(items[index]) && natural[index] > 0);
        const statHeight = stats.length ? Math.min(...stats) : FALLBACK_STAT;
        const unit = Math.max(16, (statHeight - gap * (ROW_DIVISIONS - 1)) / ROW_DIVISIONS);
        grid.style.setProperty("--overview-row-unit", `${unit}px`);
        const seen = new Set();
        items.forEach((node, index) => {
            const id = node.dataset.dashboardWidget;
            seen.add(id);
            let min = Math.max(1, Math.ceil((natural[index] + gap) / (unit + gap) - 0.04));
            const previous = state.get(id);
            if (previous && min < previous.min) {
                const votes = (shrinkVotes.get(id) || 0) + 1;
                if (votes < SHRINK_CONFIRMATIONS) { shrinkVotes.set(id, votes); min = previous.min; }
                else shrinkVotes.delete(id);
            } else shrinkVotes.delete(id);
            const span = Math.max(min, Math.min(MAX_ROWS, heights?.[id] ?? 0));
            setRows(node, span);
            state.set(id, { span, min });
        });
        for (const id of [...state.keys()]) if (!seen.has(id)) state.delete(id);
        grid.classList.add("has-row-units");
        const geometry = gridGeometry(unit + gap, zoom);
        if (!geometry) return;
        lastGeometry = geometry;
        if (autoFit) { packCards(items, geometry, isStat); return; }
        if (positions && positions.columns === geometry.starts.length) { pinCards(items, geometry); return; }
        equalizeStatRows(items.filter(isStat), geometry);
        alignBottom(items, geometry);
    }
    function packCards(items, geometry, isStat) {
        const columns = geometry.starts.length;
        const cardsModel = items.map(node => {
            const flow = place(node, geometry);
            const w = Math.min(columns, spanOf(flow));
            return { node, stat: isStat(node), w, base: w, design: spanOf(flow), h: rowsOf(node), r: 0, c: 0 };
        });
        let occupancy = [];
        const free = (r, c, w, h) => {
            for (let y = r; y < r + h; y++) {
                const row = occupancy[y];
                if (!row) continue;
                for (let x = c; x < c + w; x++) if (row[x]) return false;
            }
            return true;
        };
        const mark = (r, c, w, h, value = 1) => {
            for (let y = r; y < r + h; y++) {
                const row = occupancy[y] || (occupancy[y] = new Uint8Array(columns));
                for (let x = c; x < c + w; x++) row[x] = value;
            }
        };
        const stripFree = (x, r, h) => {
            for (let y = r; y < r + h; y++) if (occupancy[y]?.[x]) return false;
            return true;
        };
        const pack = () => {
            occupancy = [];
            cardsModel.forEach((card, index) => {
                card.w = card.base;
                let placed = false;
                for (let r = 0; !placed; r++) {
                    for (let c = 0; c + card.w <= columns; c++) {
                        if (free(r, c, card.w, card.h)) { card.r = r; card.c = c; mark(r, c, card.w, card.h); placed = true; break; }
                    }
                }
                let narrowest = Infinity;
                for (let next = index + 1; next < cardsModel.length; next++) narrowest = Math.min(narrowest, cardsModel[next].base);
                let right = 0;
                while (card.c + card.w + right < columns && stripFree(card.c + card.w + right, card.r, card.h)) right++;
                if (right > 0 && right < narrowest) { mark(card.r, card.c + card.w, right, card.h); card.w += right; }
                let left = 0;
                while (card.c - left - 1 >= 0 && stripFree(card.c - left - 1, card.r, card.h)) left++;
                if (left > 0 && left < narrowest) { card.c -= left; card.w += left; mark(card.r, card.c, left, card.h); }
            });
        };

        const settle = () => {
            for (let pass = 0; pass < 6; pass++) {
                pack();
                const tallest = new Map();
                for (const card of cardsModel) if (card.stat) tallest.set(card.r, Math.max(tallest.get(card.r) || 0, card.h));
                let changed = false;
                for (const card of cardsModel) {
                    const target = card.stat ? tallest.get(card.r) : card.h;
                    if (target !== card.h) { card.h = target; changed = true; }
                }
                if (!changed) break;
            }
            return Math.max(...cardsModel.map(card => card.r + card.h));
        };
        let total = settle();
        const snap = ROW_DIVISIONS, budget = total + ROW_DIVISIONS * 2;
        for (let attempt = 0; attempt < cardsModel.length; attempt++) {
            const candidates = [];
            for (const card of cardsModel) {
                const end = card.r + card.h;
                let best = end;
                for (const other of cardsModel) {
                    const touching = other.c === card.c + card.w || other.c + other.w === card.c;
                    const otherEnd = other.r + other.h;
                    if (touching && other.r < end && otherEnd > end && otherEnd - end <= snap) best = Math.max(best, otherEnd);
                }
                if (best !== end && !card.snapTried) candidates.push([card, best - card.r]);
            }
            if (!candidates.length) break;
            const [card, height] = candidates[0];
            card.snapTried = true;
            const saved = cardsModel.map(item => item.h), previous = card.h;
            card.h = height;
            const next = settle();
            if (next > budget) { cardsModel.forEach((item, index) => { item.h = saved[index]; }); card.h = previous; total = settle(); }
            else total = next;
        }
        const order = [...cardsModel].sort((a, b) => a.r - b.r || a.c - b.c);
        const columnFree = (x, r, h) => {
            for (let y = r; y < r + h; y++) if (occupancy[y]?.[x]) return false;
            return true;
        };
        for (const card of order) {
            while (card.c + card.w < columns && columnFree(card.c + card.w, card.r, card.h)) { mark(card.r, card.c + card.w, 1, card.h); card.w++; }
            while (card.c > 0 && columnFree(card.c - 1, card.r, card.h)) { card.c--; card.w++; mark(card.r, card.c, 1, card.h); }
        }
        const rowFree = (y, c, w) => {
            if (y < 0) return false;
            for (let x = c; x < c + w; x++) if (occupancy[y]?.[x]) return false;
            return true;
        };
        for (const card of order) {
            let up = 0;
            while (up < Math.max(ROW_DIVISIONS * 2, card.h) && rowFree(card.r - up - 1, card.c, card.w)) up++;
            if (up) { mark(card.r - up, card.c, card.w, up); card.r -= up; card.h += up; }
        }

        const bottom = Math.max(...cardsModel.map(card => card.r + card.h));
        for (const card of order) {
            const end = card.r + card.h;
            let next = bottom;
            for (const other of cardsModel) {
                if (other !== card && other.c < card.c + card.w && other.c + other.w > card.c && other.r >= end) next = Math.min(next, other.r);
            }
            const extra = next - end;
            const limit = next === bottom && !card.stat ? Infinity : Math.max(ROW_DIVISIONS * 2, card.h);
            if (extra > 0 && extra <= limit) { mark(end, card.c, card.w, extra); card.h += extra; }
        }
        for (const card of cardsModel) {
            card.node.style.setProperty("--overview-col", String(card.c + 1));
            card.node.style.setProperty("--overview-cols", String(card.w));
            card.node.style.setProperty("--overview-row", String(card.r + 1));
            setRows(card.node, card.h);
            if (card.w !== card.design) card.node.dataset.dashboardFit = String(card.w);
        }
        grid.classList.add("has-auto-placement");
    }
    function pinCards(items, geometry) {
        const columns = geometry.starts.length, occupancy = [];
        const free = (r, c, w, h) => {
            for (let y = r; y < r + h; y++) for (let x = c; x < c + w; x++) if (occupancy[y]?.[x]) return false;
            return true;
        };
        const mark = (r, c, w, h) => {
            for (let y = r; y < r + h; y++) { const row = occupancy[y] || (occupancy[y] = new Uint8Array(columns)); for (let x = c; x < c + w; x++) row[x] = 1; }
        };
        const model = items.map((node, index) => {
            const flow = place(node, geometry), w = Math.min(columns, spanOf(flow)), cell = positions.items[node.dataset.dashboardWidget];
            return { node, w, h: rowsOf(node), index, cell, first: node.dataset.dashboardWidget === positions.first };
        });
        const pinned = model.filter(card => card.cell).sort((a, b) => (b.first - a.first) || a.cell[1] - b.cell[1] || a.cell[0] - b.cell[0] || a.index - b.index);
        for (const card of pinned) {
            card.c = Math.max(0, Math.min(columns - card.w, card.cell[0]));
            card.r = card.cell[1];
            while (!free(card.r, card.c, card.w, card.h)) card.r++;
            mark(card.r, card.c, card.w, card.h);
        }
        for (const card of model.filter(card => !card.cell)) {
            let placed = false;
            for (let r = 0; !placed; r++) for (let c = 0; c + card.w <= columns && !placed; c++) if (free(r, c, card.w, card.h)) { card.r = r; card.c = c; placed = true; }
            mark(card.r, card.c, card.w, card.h);
        }
        for (const card of model) {
            card.node.style.setProperty("--overview-col", String(card.c + 1));
            card.node.style.setProperty("--overview-cols", String(card.w));
            card.node.style.setProperty("--overview-row", String(card.r + 1));
        }
        grid.classList.add("has-auto-placement");
    }
    function currentPositions() {
        const geometry = lastGeometry || gridGeometry(1, zoomOf());
        if (!geometry) return null;
        const items = {};
        for (const node of cards().filter(item => !item.hidden && item.getClientRects().length)) {
            const col = Number(node.style.getPropertyValue("--overview-col")), row = Number(node.style.getPropertyValue("--overview-row"));
            if (grid.classList.contains("has-auto-placement") && col && row) { items[node.dataset.dashboardWidget] = [col - 1, row - 1]; continue; }
            const flow = place(node, geometry);
            items[node.dataset.dashboardWidget] = [flow.first, flow.row];
        }
        return { columns: geometry.starts.length, items };
    }
    function cellAt(clientX, clientY) {
        const geometry = lastGeometry;
        if (!geometry) return null;
        const box = grid.getBoundingClientRect();
        const x = (clientX - box.left) / geometry.zoom - geometry.left, y = (clientY - box.top) / geometry.zoom - geometry.top;
        const column = geometry.starts.reduce((best, start, index) => Math.abs(start - x) < Math.abs(geometry.starts[best] - x) ? index : best, 0);
        return { column, row: Math.max(0, Math.round(y / geometry.step)), columns: geometry.starts.length, step: geometry.step };
    }
    function cellBox(column, row, span, rows) {
        const geometry = lastGeometry;
        if (!geometry) return null;
        const box = grid.getBoundingClientRect(), columns = geometry.starts.length;
        const first = Math.max(0, Math.min(columns - 1, column)), last = Math.max(first, Math.min(columns - 1, first + span - 1));
        const left = box.left + (geometry.left + geometry.starts[first]) * geometry.zoom;
        const right = box.left + (geometry.left + geometry.starts[last] + geometry.tracks[last]) * geometry.zoom;
        const top = box.top + (geometry.top + row * geometry.step) * geometry.zoom;
        return { left, top, width: right - left, height: Math.max(1, rows * geometry.step - (geometry.step - (parseFloat(getComputedStyle(grid).getPropertyValue("--overview-row-unit")) || geometry.step))) * geometry.zoom };
    }
    function setPositions(value) {
        positions = value && typeof value === "object" && value.items ? value : null;
        grid.classList.toggle("has-pinned-layout", !!positions);
        schedule(true);
    }
    function setRows(node, rows) {
        if (node.dataset.dashboardRows === String(rows)) return;
        node.style.setProperty("--overview-rows", String(rows));
        node.dataset.dashboardRows = String(rows);
    }
    const rowsOf = node => Number(node.dataset.dashboardRows) || 1;
    function zoomOf() {
        const css = parseFloat(getComputedStyle(grid).width);
        const visual = grid.getBoundingClientRect().width;
        return css > 0 && visual > 0 ? visual / css : 1;
    }
    function gridGeometry(step, zoom) {
        const style = getComputedStyle(grid);
        const tracks = style.gridTemplateColumns.split(" ").map(parseFloat).filter(Number.isFinite);
        if (tracks.length < 2) return null;
        const columnGap = parseFloat(style.columnGap) || 0;
        const starts = [];
        tracks.reduce((x, width) => { starts.push(x); return x + width + columnGap; }, 0);
        return {
            starts, step, zoom, tracks,
            left: (parseFloat(style.borderLeftWidth) || 0) + (parseFloat(style.paddingLeft) || 0),
            top: (parseFloat(style.borderTopWidth) || 0) + (parseFloat(style.paddingTop) || 0),
        };
    }
    function place(node, geometry) {
        const box = grid.getBoundingClientRect(), rect = node.getBoundingClientRect();
        const { starts, zoom } = geometry;
        const left = (rect.left - box.left) / zoom - geometry.left;
        const right = (rect.right - box.left) / zoom - geometry.left;
        const top = (rect.top - box.top) / zoom - geometry.top;
        const first = starts.reduce((best, start, index) => Math.abs(start - left) < Math.abs(starts[best] - left) ? index : best, 0);
        let last = first;
        while (last + 1 < starts.length && starts[last + 1] < right - 1) last++;
        const row = Math.max(0, Math.round(top / geometry.step));
        return { node, first, last, row, end: row + rowsOf(node) };
    }
    function equalizeStatRows(stats, geometry) {
        for (let pass = 0; pass < 6; pass++) {
            const groups = new Map();
            for (const node of stats) {
                const { row } = place(node, geometry);
                if (!groups.has(row)) groups.set(row, []);
                groups.get(row).push(node);
            }
            let changed = false;
            for (const group of groups.values()) {
                const target = Math.max(...group.map(rowsOf));
                for (const node of group) if (rowsOf(node) !== target) { setRows(node, target); changed = true; }
            }
            if (!changed) return;
        }
    }
    function alignBottom(items, geometry) {
        const cards = items.map(node => place(node, geometry));
        const bottom = Math.max(...cards.map(card => card.end));
        for (const card of cards) {
            const next = cards.reduce((limit, other) => other !== card && other.first <= card.last
                && other.last >= card.first && other.row >= card.end ? Math.min(limit, other.row) : limit, bottom);
            const rows = card.end - card.row, extra = next - card.end;
            if (extra > 0 && extra <= Math.max(ROW_DIVISIONS * 2, Math.ceil(rows / 2))) setRows(card.node, rows + extra);
        }
    }
    function schedule(force = false) {
        if (frame) return;
        const wait = force ? 0 : Math.max(0, MIN_INTERVAL_MS - (performance.now() - lastRun));
        if (wait > 0) { frame = setTimeout(() => { frame = 0; schedule(true); }, wait); return; }
        frame = requestAnimationFrame(apply);
    }
    function flush() {
        if (frame) { cancelAnimationFrame(frame); clearTimeout(frame); frame = 0; }
        shrinkVotes.clear();
        state.forEach(entry => { entry.min = 1; });
        apply();
    }
    function setHeights(value) {
        heights = value && typeof value === "object" ? { ...value } : null;
        schedule(true);
    }
    let layoutReady = false, contentReady = false;
    function show() {
        if (!layoutReady || !contentReady || !grid.classList.contains("is-layout-pending")) return;
        flush();
        grid.classList.remove("is-layout-pending");
    }
    function reveal() { layoutReady = true; show(); }
    function dataReady() { contentReady = true; show(); }
    setTimeout(() => grid.classList.contains("is-layout-pending") && grid.classList.remove("is-layout-pending"), 4000);
    function setAutoFit(value) {
        const next = value !== false;
        if (next === autoFit) return;
        autoFit = next;
        grid.dataset.overviewAutoFit = String(autoFit);
        schedule(true);
    }
    if (typeof ResizeObserver === "function") {
        new ResizeObserver(() => {
            if (grid.clientWidth && (grid.clientWidth !== lastWidth || hiddenPending)) { hiddenPending = false; shrinkVotes.clear(); schedule(true); }
        }).observe(grid);
    }
    document.fonts?.ready?.then(() => schedule(true));
    return {
        schedule,
        flush,
        setHeights,
        setPositions,
        currentPositions,
        cellAt,
        cellBox,
        setAutoFit,
        reveal,
        dataReady,
        fitFor(id) {
            const node = cards().find(item => item.dataset.dashboardWidget === id);
            return node?.dataset.dashboardFit ? Number(node.dataset.dashboardFit) : null;
        },
        rowsFor(id) {
            return grid.classList.contains("has-row-units") ? state.get(id) || null : null;
        },
    };
})();
