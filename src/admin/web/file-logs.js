(() => {
    let inventory = null, offset = 0, lastTotal = 0, busy = false;
    let currentEntries = [], selectedIndex = null;
    let preferencesLoaded = false, preferenceSaveRunning = false, preferenceSaveQueued = false;
    let searchTimer = null, aggregateField = "", activeView = "entries";
    const defaultColumnIds = ["time", "event", "status", "client_ip", "vhost", "record", "source"];
    const specialLabels = new Map([
        ["time", "time"], ["event", "fileLogsEvent"], ["status", "status"],
        ["client_ip", "clientIp"], ["vhost", "vhost"], ["record", "fileLogsRecord"],
        ["source", "fileLogsSource"],
    ]);
    let availableColumns = new Set(defaultColumnIds);
    let visibleColumns = new Set(defaultColumnIds);
    let sortBy = "time", sortDescending = true, pendingRefresh = false;

    const CONSOLIDATION_STORAGE_KEY = "rp-file-logs-consolidate-vhosts";
    const consolidationToggle = $("file-log-consolidate-vhosts");
    try {
        const saved = localStorage.getItem(CONSOLIDATION_STORAGE_KEY);
        if (consolidationToggle && (saved === "1" || saved === "0")) consolidationToggle.checked = saved === "1";
    } catch {  }

    const sourceSelect = () => $("file-log-source");
    function setView(view) {
        activeView = view === "counts" ? "counts" : "entries";
        for (const name of ["entries", "counts"]) {
            const selected = name === activeView;
            $("file-log-tab-" + name).classList.toggle("active", selected);
            $("file-log-tab-" + name).setAttribute("aria-selected", String(selected));
            $("file-log-tab-" + name).tabIndex = selected ? 0 : -1;
            $("file-log-view-" + name).hidden = !selected;
        }
        if (activeView === "counts" && aggregateField) void refresh(true);
    }

    function sourceOption(source) {
        const grouped = Number(source.member_count) > 1 ? ` · ${fmt(source.member_count)} ${t("fileLogsFiles")}` : "";
        const label = `${source.label}${grouped} · ${source.format} · ${bytes(Number(source.size) || 0)}`;
        const option = el("option", label); option.value = source.id; return option;
    }
    function displaySources(sources) {
        if (!$("file-log-consolidate-vhosts")?.checked) return sources;
        const output = [], groups = new Map();
        for (const source of sources) {
            if (!String(source.group_id || "").startsWith("vhost:")) { output.push(source); continue; }
            const id = source.group_id;
            let group = groups.get(id);
            if (!group) {
                group = { ...source, id, label: id.slice("vhost:".length), size: 0, member_count: 0, compressed: false };
                groups.set(id, group); output.push(group);
            }
            group.size += Number(source.size) || 0; group.member_count += 1;
            group.modified_ms = Math.max(Number(group.modified_ms) || 0, Number(source.modified_ms) || 0);
        }
        return output;
    }
    function renderInventory(value) {
        inventory = value;
        const select = sourceSelect();
        let selected = select.value || "all";
        const rawSources = Array.isArray(value?.sources) ? value.sources : [];
        if ($("file-log-consolidate-vhosts")?.checked && selected !== "all") {
            const member = rawSources.find(source => source.id === selected);
            if (member?.group_id?.startsWith("vhost:")) selected = member.group_id;
        }
        const sources = displaySources(rawSources);
        const options = [Object.assign(el("option", t("fileLogsAllSources")), { value: "all" }), ...sources.map(sourceOption)];
        select.replaceChildren(...options);
        select.value = sources.some(source => source.id === selected) ? selected : "all";
    }
    async function loadInventory() {
        const value = await api("/api/file-logs");
        renderInventory(value);
        return value;
    }

    const currentLimit = () => Math.max(1, Math.min(500, Number($("file-log-limit").value) || 100));
    async function copyText(value) {
        if (navigator.clipboard?.writeText) {
            try { await navigator.clipboard.writeText(value); toast(t("copied")); return; } catch { }
        }
        const area = document.createElement("textarea"); area.value = value; area.setAttribute("readonly", "");
        area.style.position = "fixed"; area.style.opacity = "0"; document.body.append(area); area.select(); document.execCommand("copy"); area.remove(); toast(t("copied"));
    }

    function entryTime(entry) {
        if (entry.time_ms) return formatDateTime(Number(entry.time_ms));
        if (entry.timestamp) return String(entry.timestamp);
        return "—";
    }
    function entrySummary(entry) {
        if (entry.reason || entry.protocol_error) return entry.reason || entry.protocol_error;
        if (entry.method || entry.path) return `${entry.method || ""} ${entry.host || entry.authority || ""}${entry.path || ""}`.trim();
        if (entry.error || entry.error_detail) return entry.error || entry.error_detail;
        if (entry.message) return entry.message;
        if (entry.raw) return entry.raw;
        return entry.outcome || "—";
    }
    function nestedValue(entry, path) {
        let value = entry;
        for (const part of path.split(".")) {
            if (!value || typeof value !== "object" || !Object.hasOwn(value, part)) return undefined;
            value = value[part];
        }
        return value;
    }
    function displayValue(value) {
        if (value === undefined || value === null || value === "") return "—";
        if (typeof value === "object") return JSON.stringify(value);
        return String(value);
    }
    function columnValue(entry, id) {
        if (id === "time") return entryTime(entry);
        if (id === "record") return entrySummary(entry);
        if (id === "source") return entry._source || "—";
        return displayValue(nestedValue(entry, id));
    }
    function columnLabel(id) {
        const key = specialLabels.get(id);
        return key ? t(key) : id;
    }
    function normalizedField(field) {
        if (field === "_source") return "source";
        if (field === "_source_kind" || field === "_source_format") return null;
        return field;
    }
    function orderedColumns() {
        const preferred = defaultColumnIds.filter(id => availableColumns.has(id));
        const rest = [...availableColumns].filter(id => !defaultColumnIds.includes(id)).sort((a, b) => a.localeCompare(b, locale(), { sensitivity: "base" }));
        return [...preferred, ...rest];
    }
    function applyFields(fields = []) {
        for (const field of fields) {
            if (typeof field !== "string") continue;
            const normalized = normalizedField(field);
            if (normalized) availableColumns.add(normalized);
        }
        for (const id of visibleColumns) availableColumns.add(id);
        const suggestions = $("file-log-field-suggestions");
        if (suggestions) {
            const names = new Set(["user_agent", "client_ip", "vhost", "host", "path", "method", "status", "country", "source", ...fields]);
            suggestions.replaceChildren(...[...names].filter(Boolean).sort().map(name => Object.assign(el("option"), { value: normalizedField(name) || name })));
        }
        syncColumnPicker(); syncHeaders();
    }
    function syncHeaders() {
        const row = $("file-logs-table-head").querySelector("tr");
        const headers = orderedColumns().filter(id => visibleColumns.has(id)).map(id => {
            const header = el("th"); header.dataset.fileLogColumn = id;
            header.setAttribute("aria-sort", sortBy === id ? (sortDescending ? "descending" : "ascending") : "none");
            const button = el("button", undefined, "file-log-sort-button"); button.type = "button";
            const caption = el("span", columnLabel(id));
            const key = specialLabels.get(id); if (key) caption.dataset.i18n = key;
            const arrow = el("span", sortBy === id ? (sortDescending ? "↓" : "↑") : "↕", "file-log-sort-indicator");
            arrow.setAttribute("aria-hidden", "true");
            const willDescend = sortBy === id ? !sortDescending : false;
            button.title = `${t(willDescend ? "fileLogsSortDescending" : "fileLogsSortAscending")}: ${columnLabel(id)}`;
            button.setAttribute("aria-label", button.title);
            button.addEventListener("click", () => {
                sortDescending = sortBy === id ? !sortDescending : false;
                sortBy = id; selectedIndex = null; offset = 0;
                syncHeaders(); void savePreferences(); void refresh(true);
            });
            button.append(caption, arrow); header.append(button);
            return header;
        });
        row.replaceChildren(...headers);
    }
    function syncColumnPicker() {
        const picker = $("file-log-column-options");
        picker.replaceChildren(...orderedColumns().map(id => {
            const label = el("label", undefined, "check log-column-option");
            const input = document.createElement("input"); input.type = "checkbox"; input.checked = visibleColumns.has(id); input.dataset.column = id;
            const text = el("span", columnLabel(id));
            const key = specialLabels.get(id); if (key) text.dataset.i18n = key;
            input.addEventListener("change", () => {
                if (!input.checked && visibleColumns.size === 1) { input.checked = true; toast(t("fileLogsColumnsRequired"), true); return; }
                if (input.checked) visibleColumns.add(id); else visibleColumns.delete(id);
                syncHeaders(); renderRows(); void savePreferences();
            });
            label.append(input, text); return label;
        }));
    }
    function applyPreferences(preferences) {
        const selected = Array.isArray(preferences?.file_log_columns)
            ? preferences.file_log_columns.filter(id => typeof id === "string" && id.length <= 128)
            : [];
        visibleColumns = new Set(selected.length ? selected : defaultColumnIds);
        sortBy = typeof preferences?.file_log_sort === "string" && /^[a-z0-9_.-]{1,128}$/i.test(preferences.file_log_sort) ? preferences.file_log_sort : "time";
        sortDescending = preferences?.file_log_descending !== false;
        for (const id of visibleColumns) availableColumns.add(id);
        preferencesLoaded = true;
        syncColumnPicker(); syncHeaders(); renderRows();
    }
    async function savePreferences() {
        if (!authenticated || !preferencesLoaded) return;
        if (preferenceSaveRunning) { preferenceSaveQueued = true; return; }
        preferenceSaveRunning = true;
        try {
            do {
                preferenceSaveQueued = false;
                const selected = orderedColumns().filter(id => visibleColumns.has(id));
                const preferences = await window.rustProxyPreferences.update({ file_log_columns: selected, file_log_sort: sortBy, file_log_descending: sortDescending });
                if (!preferenceSaveQueued) applyPreferences(preferences);
            } while (preferenceSaveQueued);
        } catch (error) { toast(error.message, true); }
        finally { preferenceSaveRunning = false; }
    }
    function flattenFields(value, prefix = "", output = []) {
        if (output.length >= 128) return output;
        if (value && typeof value === "object" && !Array.isArray(value)) {
            for (const [key, child] of Object.entries(value)) {
                if (key === "_source_kind") continue;
                const path = prefix ? `${prefix}.${key}` : key;
                if (child && typeof child === "object" && !Array.isArray(child)) flattenFields(child, path, output);
                else output.push([path, displayValue(child)]);
                if (output.length >= 128) break;
            }
        } else if (prefix) output.push([prefix, displayValue(value)]);
        return output;
    }
    function detailRow(entry) {
        const row = el("tr", undefined, "file-log-detail-row");
        const cell = el("td"); cell.colSpan = Math.max(1, visibleColumns.size);
        const detail = el("div", undefined, "file-log-inline-detail");
        const heading = el("strong", t("fileLogsParsedFields")); heading.dataset.i18n = "fileLogsParsedFields";
        const fields = el("div", undefined, "file-log-field-grid");
        for (const [key, value] of flattenFields(entry)) {
            const item = el("div", undefined, "file-log-field");
            item.append(el("code", key), el("span", value)); fields.append(item);
        }
        const raw = el("details", undefined, "file-log-raw-json");
        const summary = el("summary", t("fileLogsRawJson")); summary.dataset.i18n = "fileLogsRawJson";
        raw.append(summary, el("pre", JSON.stringify(entry, null, 2), "metrics-example"));
        detail.append(heading, fields, raw); cell.append(detail); row.append(cell); return row;
    }
    function renderAggregation(aggregation) {
        const rows = $("file-log-aggregate-rows"), empty = $("file-log-aggregate-empty"), state = $("file-log-aggregate-state");
        if (!rows || !empty || !state) return;
        const entries = Array.isArray(aggregation?.entries) ? aggregation.entries : [];
        rows.replaceChildren(...entries.map(item => {
            const row = el("tr"), value = String(item.value ?? ""), valueCell = el("td"), button = el("button", value, "quiet file-log-aggregate-copy");
            button.type = "button"; button.title = t("copyValue"); button.addEventListener("click", () => void copyText(value)); valueCell.append(button);
            row.append(valueCell, el("td", fmt(Number(item.count) || 0))); return row;
        }));
        empty.hidden = !aggregation || entries.length !== 0;
        state.textContent = aggregation ? `${aggregation.field} · ${entries.length}${aggregation.truncated ? ` · ${t("fileLogsAggregateTruncated")}` : ""}` : "";
    }

    function renderRows(entries = currentEntries) {
        currentEntries = entries;
        const ids = orderedColumns().filter(id => visibleColumns.has(id));
        const nodes = [];
        entries.forEach((entry, index) => {
            const row = el("tr"); row.tabIndex = 0; row.classList.toggle("selected", selectedIndex === index);
            row.setAttribute("aria-expanded", selectedIndex === index ? "true" : "false");
            row.setAttribute("aria-label", entrySummary(entry));
            for (const id of ids) {
                const value = columnValue(entry, id), cell = el("td", value); cell.title = value;
                cell.dataset.mobileColumn = id;
                const label = columnLabel(id);
                cell.dataset.mobileLabel = label;
                row.append(cell);
            }
            const select = () => { selectedIndex = selectedIndex === index ? null : index; renderRows(); };
            row.addEventListener("click", select);
            row.addEventListener("keydown", event => { if (event.key === "Enter" || event.key === " ") { event.preventDefault(); select(); } });
            nodes.push(row); if (selectedIndex === index) nodes.push(detailRow(entry));
        });
        $("file-log-rows").replaceChildren(...nodes);
        $("file-logs-empty").hidden = entries.length !== 0;
    }
    function queryString() {
        const params = new URLSearchParams();
        const source = sourceSelect().value || "all";
        if (source !== "all") params.set("source", source);
        const q = $("file-log-q").value.trim(); if (q) params.set("q", q);
        if ($("file-log-consolidate-vhosts")?.checked) params.set("consolidate_vhosts", "true");
        if (activeView === "counts" && aggregateField) {
            params.set("aggregate_field", aggregateField);
            params.set("aggregate_min_count", String(Math.max(2, Number($("file-log-aggregate-min")?.value) || 2)));
            params.set("aggregate_limit", String(Math.max(1, Number($("file-log-aggregate-limit")?.value) || 50)));
        }
        params.set("sort_by", sortBy); params.set("sort_descending", String(sortDescending));
        params.set("offset", String(offset)); params.set("limit", String(currentLimit()));
        return params.toString();
    }
    async function refresh(reset = false) {
        if (!authenticated) return;
        if (reset) offset = 0;
        if (busy) { pendingRefresh = true; return; }
        busy = true; $("file-logs-refresh").disabled = true;
        try {
            if (!inventory) await loadInventory();
            const value = await api(`/api/file-logs/query?${queryString()}`);
            lastTotal = Number(value.total) || 0; selectedIndex = null;
            applyFields(Array.isArray(value.fields) ? value.fields : []);
            renderRows(Array.isArray(value.entries) ? value.entries : []);
            renderAggregation(value.aggregation || null);
            const from = lastTotal ? offset + 1 : 0, to = Math.min(offset + currentLimit(), lastTotal);
            $("file-log-summary").textContent = t("fileLogsSummary")
                .replace("{from}", fmt(from)).replace("{to}", fmt(to)).replace("{total}", fmt(lastTotal))
                .replace("{bytes}", bytes(Number(value.scanned_bytes) || 0)).replace("{lines}", fmt(Number(value.scanned_lines) || 0))
                + (value.truncated ? ` · ${t("fileLogsTruncated")}` : "");
            $("file-logs-prev").disabled = offset === 0;
            $("file-logs-next").disabled = offset + currentLimit() >= lastTotal;
        } catch (error) { toast(error.message, true); }
        finally { busy = false; $("file-logs-refresh").disabled = false; if (pendingRefresh) { pendingRefresh = false; void refresh(); } }
    }
    function reset() {
        inventory = null; offset = 0; lastTotal = 0; currentEntries = []; selectedIndex = null; aggregateField = "";
        sortBy = "time"; sortDescending = true; pendingRefresh = false;
        preferencesLoaded = false; preferenceSaveRunning = false; preferenceSaveQueued = false;
        availableColumns = new Set(defaultColumnIds); visibleColumns = new Set(defaultColumnIds);
        sourceSelect().replaceChildren(Object.assign(el("option", t("fileLogsAllSources")), { value: "all" }));
        $("file-log-rows").replaceChildren(); $("file-log-aggregate-rows")?.replaceChildren(); renderAggregation(null); syncColumnPicker(); syncHeaders();
    }
    const fileLogTabs = [$("file-log-tab-entries"), $("file-log-tab-counts")];
    fileLogTabs.forEach((button, index) => {
        const view = index === 0 ? "entries" : "counts";
        button.addEventListener("click", () => setView(view));
        button.addEventListener("keydown", event => {
            let next;
            if (event.key === "ArrowRight" || event.key === "ArrowDown") next = (index + 1) % fileLogTabs.length;
            else if (event.key === "ArrowLeft" || event.key === "ArrowUp") next = (index + fileLogTabs.length - 1) % fileLogTabs.length;
            else if (event.key === "Home") next = 0; else if (event.key === "End") next = fileLogTabs.length - 1; else return;
            event.preventDefault(); setView(next === 0 ? "entries" : "counts"); fileLogTabs[next].focus();
        });
    });
    $("file-logs-open").addEventListener("click", () => { $("logs-menu").open = false; setPanel("filelogs"); });
    $("settings-file-logs-open").addEventListener("click", () => setPanel("filelogs"));
    $("file-logs-refresh").addEventListener("click", () => refresh(true));
    $("file-logs-filter").addEventListener("submit", event => { event.preventDefault(); void refresh(true); });
    $("file-log-q").addEventListener("input", () => { clearTimeout(searchTimer); searchTimer = setTimeout(() => void refresh(true), 250); });
    $("file-log-limit").addEventListener("change", () => refresh(true));
    sourceSelect().addEventListener("change", () => refresh(true));
    consolidationToggle?.addEventListener("change", () => {
        try { localStorage.setItem(CONSOLIDATION_STORAGE_KEY, consolidationToggle.checked ? "1" : "0"); } catch { }
        if (inventory) renderInventory(inventory);
        void refresh(true);
    });
    $("file-log-aggregate-form")?.addEventListener("submit", event => { event.preventDefault(); aggregateField = $("file-log-aggregate-field").value.trim().toLowerCase(); if (!aggregateField) { renderAggregation(null); return; } void refresh(true); });
    $("file-logs-prev").addEventListener("click", () => { offset = Math.max(0, offset - currentLimit()); void refresh(); });
    $("file-logs-next").addEventListener("click", () => { if (offset + currentLimit() < lastTotal) { offset += currentLimit(); void refresh(); } });
    syncColumnPicker(); syncHeaders();
    window.rustProxyFileLogs = { refresh: () => refresh(false), reset, inventory: loadInventory, applyPreferences };
})();
