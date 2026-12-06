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
    let groups = new Map(), statusFilter = "", eventFilter = "";
    const SCOPE_ORDER = ["vhost", "redirect", "host404", "unmatched", "access", "error"];
    const sourceSelect = () => $("file-log-source");
    const fileSelect = () => $("file-log-file");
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
    function scopeOf(source) {
        if (source.scope) return source.scope;
        return String(source.group_id || "").startsWith("vhost:") ? "vhost" : source.kind || "access";
    }
    function groupLabel(group) {
        if (group.scope === "access") return t("fileLogsAccessLog");
        if (group.scope === "error") return t("fileLogsErrorLog");
        if (group.scope === "unmatched") return t("fileLogsUnmatched");
        const site = group.site || group.id.replace(/^vhost:/, "");
        return group.domains.length ? `${site} (${group.domains.join(", ")})` : site;
    }
    function fileLabel(source) {
        const rotation = Number(source.rotation) || 0;
        const name = rotation === 0 ? t("fileLogsCurrentFile") : rotation >= 4294967295 ? source.label : `.${rotation}${source.compressed ? ".gz" : ""}`;
        const when = Number(source.modified_ms) ? ` · ${formatDateTime(Number(source.modified_ms))}` : "";
        return `${name} · ${bytes(Number(source.size) || 0)}${when}`;
    }
    function buildGroups(sources) {
        const result = new Map();
        for (const source of sources) {
            const id = source.group_id || source.id;
            let group = result.get(id);
            if (!group) { group = { id, scope: scopeOf(source), site: source.site || "", domains: Array.isArray(source.domains) ? [...new Set(source.domains.filter(domain => typeof domain === "string" && domain))] : [], format: source.format, files: [], size: 0, modified_ms: 0 }; result.set(id, group); }
            group.files.push(source); group.size += Number(source.size) || 0;
            group.modified_ms = Math.max(group.modified_ms, Number(source.modified_ms) || 0);
        }
        for (const group of result.values()) group.files.sort((a, b) => (Number(a.rotation) || 0) - (Number(b.rotation) || 0) || (Number(b.modified_ms) || 0) - (Number(a.modified_ms) || 0));
        return result;
    }
    function renderInventory(value) {
        inventory = value;
        const select = sourceSelect(), previous = select.value || "all", previousFile = fileSelect().value || "all";
        groups = buildGroups(Array.isArray(value?.sources) ? value.sources : []);
        const options = [Object.assign(el("option", t("fileLogsAllSources")), { value: "all" })];
        for (const scope of SCOPE_ORDER) {
            const items = [...groups.values()].filter(group => group.scope === scope).sort((a, b) => compareText(groupLabel(a), groupLabel(b), false));
            if (!items.length) continue;
            const optgroup = document.createElement("optgroup"); optgroup.label = t(`fileLogsScope_${scope}`);
            for (const group of items) {
                const count = group.files.length > 1 ? ` · ${fmt(group.files.length)} ${t("fileLogsFiles")}` : "";
                const option = el("option", `${groupLabel(group)}${count} · ${bytes(group.size)}`); option.value = group.id; optgroup.append(option);
            }
            options.push(optgroup);
        }
        select.replaceChildren(...options);
        const owner = [...groups.values()].find(group => group.id === previous || group.files.some(file => file.id === previous));
        select.value = owner ? owner.id : "all";
        renderFiles(owner && owner.files.some(file => file.id === previousFile) ? previousFile : owner?.files.some(file => file.id === previous) ? previous : "all");
    }
    function renderFiles(selected = "all") {
        const group = groups.get(sourceSelect().value), files = fileSelect();
        const options = [Object.assign(el("option", t("fileLogsAllFiles")), { value: "all" })];
        if (group) for (const source of group.files) options.push(Object.assign(el("option", fileLabel(source)), { value: source.id }));
        files.replaceChildren(...options);
        files.value = group?.files.some(file => file.id === selected) ? selected : "all";
        files.disabled = !group || group.files.length < 2;
        files.closest("label").classList.toggle("is-disabled", files.disabled);
    }
    function sourceName(id) {
        for (const group of groups.values()) {
            const file = group.files.find(item => item.id === id);
            if (file) return (Number(file.rotation) || 0) === 0 ? groupLabel(group) : `${groupLabel(group)} · .${file.rotation}`;
        }
        return id || "-";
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
        return "-";
    }
    function entrySummary(entry) {
        if (entry.reason || entry.protocol_error) return entry.reason || entry.protocol_error;
        if (entry.method || entry.path) return `${entry.method || ""} ${entry.host || entry.authority || ""}${entry.path || ""}`.trim();
        if (entry.error || entry.error_detail) return entry.error || entry.error_detail;
        if (entry.message) return entry.message;
        if (entry.raw) return entry.raw;
        return entry.outcome || "-";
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
        if (value === undefined || value === null || value === "") return "-";
        if (typeof value === "object") return JSON.stringify(value);
        return String(value);
    }
    function columnValue(entry, id) {
        if (id === "time") return entryTime(entry);
        if (id === "record") return entrySummary(entry);
        if (id === "source") return sourceName(entry._source);
        if (id === "vhost" && !entry.vhost && (entry.redirect_host || entry.local_host)) return entry.redirect_host ? `↪ ${entry.redirect_host}` : `404 · ${entry.local_host}`;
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
        const rest = [...availableColumns].filter(id => !defaultColumnIds.includes(id)).sort((a, b) => compareText(a, b, false));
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
            let header = [...row.children].find(node => node.dataset.fileLogColumn === id);
            if (!header) {
                header = el("th"); header.dataset.fileLogColumn = id;
                const button = el("button", undefined, "file-log-sort-button"); button.type = "button";
                const caption = el("span");
                const key = specialLabels.get(id); if (key) caption.dataset.i18n = key;
                const arrow = el("span", undefined, "file-log-sort-indicator"); arrow.setAttribute("aria-hidden", "true");
                button.addEventListener("click", () => {
                    sortDescending = sortBy === id ? !sortDescending : false;
                    sortBy = id; selectedIndex = null; offset = 0;
                    syncHeaders(); void savePreferences(); void refresh(true);
                });
                button.append(caption, arrow); header.append(button);
            }
            header.setAttribute("aria-sort", sortBy === id ? (sortDescending ? "descending" : "ascending") : "none");
            const button = header.firstElementChild;
            const caption = button.firstElementChild, title = columnLabel(id);
            if (caption.textContent !== title) caption.textContent = title;
            const arrow = button.lastElementChild, symbol = sortBy === id ? (sortDescending ? "↓" : "↑") : "↕";
            if (arrow.textContent !== symbol) arrow.textContent = symbol;
            const willDescend = sortBy === id ? !sortDescending : false;
            button.title = `${t(willDescend ? "fileLogsSortDescending" : "fileLogsSortAscending")}: ${title}`;
            button.setAttribute("aria-label", button.title);
            return header;
        });
        let cursor = row.firstElementChild;
        for (const header of headers) {
            if (header === cursor) cursor = cursor.nextElementSibling;
            else row.insertBefore(header, cursor);
        }
        while (cursor) { const next = cursor.nextElementSibling; cursor.remove(); cursor = next; }
    }
    function syncColumnPicker() {
        const picker = $("file-log-column-options");
        const ordered = orderedColumns();
        for (const id of ordered) {
            let input = [...picker.querySelectorAll("input[data-column]")].find(node => node.dataset.column === id);
            if (!input) {
                const label = el("label", undefined, "check log-column-option");
                input = document.createElement("input"); input.type = "checkbox"; input.dataset.column = id;
                const text = el("span");
                const key = specialLabels.get(id); if (key) text.dataset.i18n = key;
                input.addEventListener("change", () => {
                    if (!input.checked && visibleColumns.size === 1) { input.checked = true; toast(t("fileLogsColumnsRequired"), true); return; }
                    if (input.checked) visibleColumns.add(id); else visibleColumns.delete(id);
                    syncHeaders(); renderRows(); void savePreferences();
                });
                label.append(input, text); picker.append(label);
            }
            input.checked = visibleColumns.has(id);
            const caption = input.nextElementSibling, text = columnLabel(id);
            if (caption.textContent !== text) caption.textContent = text;
        }


        let cursor = picker.firstElementChild;
        for (const id of ordered) {
            const label = [...picker.children].find(node => node.querySelector("input")?.dataset.column === id);
            if (label === cursor) cursor = cursor.nextElementSibling;
            else picker.insertBefore(label, cursor);
        }
        while (cursor) { const next = cursor.nextElementSibling; cursor.remove(); cursor = next; }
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
        const body = $("file-log-rows"), focusedRow = document.activeElement?.closest?.("tr[data-file-log-entry-index]");
        const focusedIndex = focusedRow && body.contains(focusedRow) ? Number(focusedRow.dataset.fileLogEntryIndex) : -1;
        const focusedEntry = focusedIndex >= 0 ? currentEntries[focusedIndex] : null;
        currentEntries = entries;
        const ids = orderedColumns().filter(id => visibleColumns.has(id));
        const nodes = [];
        entries.forEach((entry, index) => {
            const row = el("tr"); row.tabIndex = 0; row.dataset.fileLogEntryIndex = String(index); row.classList.toggle("selected", selectedIndex === index);
            const status = Number(entry.status) || 0; if (status >= 100) row.dataset.statusClass = `${Math.floor(status / 100)}xx`;
            if (entry.event && entry.event !== "request") row.dataset.event = entry.event;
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
        preserveScrollAnchor(() => body.replaceChildren(...nodes));

        if (focusedIndex >= 0 && entries[focusedIndex] === focusedEntry) {
            body.querySelector(`tr[data-file-log-entry-index="${focusedIndex}"]`)?.focus({ preventScroll: true });
        }
        $("file-logs-empty").hidden = entries.length !== 0;
    }
    function queryString() {
        const params = new URLSearchParams();
        const source = sourceSelect().value || "all", file = fileSelect().value || "all";
        if (source !== "all") {
            if (file !== "all") params.set("source", file);
            else { params.set("source", source); params.set("consolidate_vhosts", "true"); }
        }
        const q = $("file-log-q").value.trim(); if (q) params.set("q", q);
        const period = Number($("file-log-period").value) || 0;
        if (period > 0) params.set("since_ms", String(Date.now() - period * 1000));
        if (statusFilter) params.set("status_class", statusFilter);
        if (eventFilter) params.set("event", eventFilter);
        if (activeView === "counts" && aggregateField) {
            params.set("aggregate_field", aggregateField);
            params.set("aggregate_min_count", String(Math.max(2, Number($("file-log-aggregate-min")?.value) || 2)));
            params.set("aggregate_limit", String(Math.max(1, Number($("file-log-aggregate-limit")?.value) || 50)));
        }
        params.set("sort_by", sortBy); params.set("sort_descending", String(sortDescending));
        params.set("offset", String(offset)); params.set("limit", String(currentLimit()));
        return params.toString();
    }
    async function refresh(reset = false, reloadInventory = false) {
        if (!authenticated) return;
        if (reloadInventory) inventory = null;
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
            renderSummary(value);
            const byTime = sortBy === "time" && sortDescending;
            $("file-logs-prev").textContent = t(byTime ? "fileLogsNewer" : "previous");
            $("file-logs-next").textContent = t(byTime ? "fileLogsOlder" : "next");
            $("file-logs-prev").disabled = offset === 0;
            $("file-logs-next").disabled = offset + currentLimit() >= lastTotal;
        } catch (error) { toast(error.message, true); }
        finally { busy = false; $("file-logs-refresh").disabled = false; if (pendingRefresh) { pendingRefresh = false; void refresh(); } }
    }

    function renderSummary(value) {
        const summary = $("file-log-summary"); summary.replaceChildren();
        const from = lastTotal ? offset + 1 : 0, to = Math.min(offset + currentLimit(), lastTotal);
        const main = el("strong", t("fileLogsSummaryShown").replace("{from}", fmt(from)).replace("{to}", fmt(to)).replace("{total}", fmt(lastTotal)));
        summary.append(main);
        const parts = [];
        if (value.newest_ms && value.oldest_ms) parts.push(t("fileLogsSummaryRange").replace("{from}", formatDateTime(Number(value.oldest_ms))).replace("{to}", formatDateTime(Number(value.newest_ms))));
        const files = Array.isArray(value.files) ? value.files : [];
        const inGroup = groups.has(sourceSelect().value);
        const fileName = file => inGroup ? ((Number(file.rotation) || 0) === 0 ? t("fileLogsCurrentFile") : `.${file.rotation}`) : sourceName(file.id);
        if (files.length) parts.push(t("fileLogsSummaryFiles").replace("{files}", files.map(fileName).slice(0, 4).join(", ") + (files.length > 4 ? ` +${files.length - 4}` : "")));
        parts.push(t("fileLogsSummaryScanned").replace("{lines}", fmt(Number(value.scanned_lines) || 0)).replace("{bytes}", bytes(Number(value.scanned_bytes) || 0)));
        summary.append(el("span", ` · ${parts.join(" · ")}`));
        const skipped = Number(value.files_skipped) || 0;
        if (skipped > 0 || (value.truncated && !value.stopped_at_period)) {
            const hint = el("span", "", "file-log-summary-hint");
            hint.textContent = value.stopped_at_period
                ? t("fileLogsSummaryPeriod").replace("{count}", fmt(skipped))
                : skipped > 0
                    ? t("fileLogsSummarySkipped").replace("{count}", fmt(skipped))
                    : t("fileLogsSummaryTruncated");
            hint.classList.toggle("is-info", Boolean(value.stopped_at_period));
            summary.append(document.createElement("br"), hint);
        }
    }
    function reset() {
        inventory = null; offset = 0; lastTotal = 0; currentEntries = []; selectedIndex = null; aggregateField = "";
        sortBy = "time"; sortDescending = true; pendingRefresh = false;
        preferencesLoaded = false; preferenceSaveRunning = false; preferenceSaveQueued = false;
        availableColumns = new Set(defaultColumnIds); visibleColumns = new Set(defaultColumnIds);
        groups = new Map(); statusFilter = ""; eventFilter = ""; syncChips();
        sourceSelect().replaceChildren(Object.assign(el("option", t("fileLogsAllSources")), { value: "all" })); renderFiles();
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
    $("file-logs-refresh").addEventListener("click", () => refresh(true, true));
    $("file-logs-filter").addEventListener("submit", event => { event.preventDefault(); void refresh(true); });
    $("file-log-q").addEventListener("input", () => { clearTimeout(searchTimer); searchTimer = setTimeout(() => void refresh(true), 250); });
    $("file-log-limit").addEventListener("change", () => refresh(true));
    sourceSelect().addEventListener("change", () => { renderFiles(); void refresh(true); });
    fileSelect().addEventListener("change", () => refresh(true));
    $("file-log-period").addEventListener("change", () => refresh(true));
    function syncChips() {
        for (const chip of document.querySelectorAll("#file-log-chips .file-log-chip")) {
            const active = (chip.dataset.status || "") === statusFilter && (chip.dataset.event || "") === eventFilter;
            chip.setAttribute("aria-pressed", String(active)); chip.classList.toggle("active", active);
        }
    }
    for (const chip of document.querySelectorAll("#file-log-chips .file-log-chip")) {
        chip.addEventListener("click", () => { statusFilter = chip.dataset.status || ""; eventFilter = chip.dataset.event || ""; syncChips(); void refresh(true); });
    }
    const syntaxToggle = $("file-log-syntax-toggle"), syntax = $("file-log-syntax");
    syntaxToggle.addEventListener("click", () => { syntax.hidden = !syntax.hidden; syntaxToggle.setAttribute("aria-expanded", String(!syntax.hidden)); syntaxToggle.classList.toggle("active", !syntax.hidden); });
    for (const example of syntax.querySelectorAll(".file-log-syntax-examples button")) {
        example.addEventListener("click", () => { $("file-log-q").value = example.textContent.trim(); syntax.hidden = true; syntaxToggle.setAttribute("aria-expanded", "false"); syntaxToggle.classList.remove("active"); void refresh(true); });
    }
    $("file-log-aggregate-form")?.addEventListener("submit", event => { event.preventDefault(); aggregateField = $("file-log-aggregate-field").value.trim().toLowerCase(); if (!aggregateField) { renderAggregation(null); return; } void refresh(true); });
    $("file-logs-prev").addEventListener("click", () => { offset = Math.max(0, offset - currentLimit()); void refresh(); });
    $("file-logs-next").addEventListener("click", () => { if (offset + currentLimit() < lastTotal) { offset += currentLimit(); void refresh(); } });
    syncColumnPicker(); syncHeaders();
    window.rustProxyFileLogs = { refresh: () => refresh(false, true), reset, inventory: loadInventory, applyPreferences };
})();
