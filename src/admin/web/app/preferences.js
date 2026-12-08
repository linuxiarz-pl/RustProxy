const ADMIN_THEME_LIST = Object.freeze([
    ["dark", "dark", "system"], ["ultra_dark", "dark", "system"], ["graphite", "dark", "system"], ["espresso", "dark", "system"],
    ["ink", "dark", "plex"], ["oxide", "dark", "geist"], ["pine", "dark", "manrope"], ["concrete", "dark", "atkinson"], ["phosphor", "dark", "jetbrains"],
    ["light", "light", "system"], ["cream", "light", "system"], ["mist", "light", "system"], ["paper", "light", "plex"],
]);
const ADMIN_THEMES = new Set(ADMIN_THEME_LIST.map(([id]) => id));
const ADMIN_FONTS = new Set(["theme", "system", "geist", "plex", "manrope", "atkinson", "jetbrains"]);
const ADMIN_FONT_NAMES = Object.freeze({ system: null, geist: "Geist", plex: "IBM Plex Sans", manrope: "Manrope", atkinson: "Atkinson Hyperlegible Next", jetbrains: "JetBrains Mono" });
const ADMIN_TIME_FORMATS = new Set(["24h", "12h"]);
const ADMIN_CHART_STYLES = new Set(["default", "soft", "technical", "high_contrast", "neon", "monochrome", "warm", "cool", "sunset", "aurora", "ocean", "forest", "pastel", "terminal", "blueprint", "colorblind", "olive", "mint", "sage", "cream", "graphite", "espresso", "mist"]);
const ADMIN_DENSITIES = new Set(["normal", "compact", "ultra"]);
const ADMIN_BUTTON_STYLES = new Set(["normal", "compact"]);
const ADMIN_CORNER_STYLES = new Set(["default", "square", "subtle", "rounded", "extra"]);
const ADMIN_DASHBOARD_BY_ID = new Map(ADMIN_DASHBOARD_WIDGET_REGISTRY.map(widget => [widget.id, widget]));
const ADMIN_PRESET_ORDER = Object.freeze(ADMIN_DASHBOARD_DEFAULTS.dashboard_widgets.filter(id => ADMIN_DASHBOARD_BY_ID.has(id)));
const ADMIN_DASHBOARD_WIDGETS = Object.freeze([...new Set([...ADMIN_PRESET_ORDER, ...ADMIN_DASHBOARD_WIDGET_REGISTRY.map(widget => widget.id)])]);
const ADMIN_DEFAULT_HIDDEN_WIDGETS = Object.freeze([...new Set([
    ...ADMIN_DASHBOARD_DEFAULTS.dashboard_hidden_widgets.filter(id => ADMIN_DASHBOARD_BY_ID.has(id)),
    ...ADMIN_DASHBOARD_WIDGET_REGISTRY.filter(widget => widget.default_hidden && !ADMIN_PRESET_ORDER.includes(widget.id)).map(widget => widget.id),
])]);
const ADMIN_APPEARANCE_DEFAULTS = Object.freeze({
    theme: "dark", font: "theme", language: "auto", ui_scale: 100, time_format: "24h", chart_style: "default",
    chart_axes: false, chart_tooltips: false, interface_icons: false, logo_animation: false, stable_dialog_position: true, switch_controls: true,
    button_style: "normal", corner_style: "default", table_density: "normal", dashboard_density: ADMIN_DASHBOARD_DEFAULTS.dashboard_density, dashboard_widgets: [...ADMIN_DASHBOARD_WIDGETS], dashboard_hidden_widgets: [...ADMIN_DEFAULT_HIDDEN_WIDGETS], dashboard_widget_sizes: null, dashboard_widget_heights: null, dashboard_widget_positions: null, dashboard_auto_fit: true, sidebar_collapsed: false,
});
const CHART_STYLE_KEYS = Object.freeze({ default: "chartStyleDefault", soft: "chartStyleSoft", technical: "chartStyleTechnical", high_contrast: "chartStyleHighContrast", neon: "chartStyleNeon", monochrome: "chartStyleMonochrome", warm: "chartStyleWarm", cool: "chartStyleCool", sunset: "chartStyleSunset", aurora: "chartStyleAurora", ocean: "chartStyleOcean", forest: "chartStyleForest", pastel: "chartStylePastel", terminal: "chartStyleTerminal", blueprint: "chartStyleBlueprint", colorblind: "chartStyleColorblind", olive: "chartStyleOlive", mint: "chartStyleMint", sage: "chartStyleSage", cream: "chartStyleCream", graphite: "chartStyleGraphite", espresso: "chartStyleEspresso", mist: "chartStyleMist" });
let adminPreferences = null, adminPreferencesLoading = null, adminPreferencesWrite = Promise.resolve(), adminPreferencesUnavailable = false;

function normalizeAdminTheme(value) { return ADMIN_THEMES.has(value) ? value : "dark"; }
function normalizeAdminFont(value) { return ADMIN_FONTS.has(value) ? value : "theme"; }
function normalizeAdminLanguage(value) { return value === "auto" || /^[A-Za-z0-9_-]{1,64}$/.test(value || "") ? value : "auto"; }
function normalizeAdminUiScale(value) { const numeric = Number(value); return Number.isInteger(numeric) ? Math.min(125, Math.max(70, numeric)) : 100; }
function normalizeAdminTimeFormat(value) { return ADMIN_TIME_FORMATS.has(value) ? value : "24h"; }
function normalizeAdminChartStyle(value) { return ADMIN_CHART_STYLES.has(value) ? value : "default"; }
function normalizeAdminButtonStyle(value) { return ADMIN_BUTTON_STYLES.has(value) ? value : "normal"; }
function normalizeAdminCornerStyle(value) { return ADMIN_CORNER_STYLES.has(value) ? value : "default"; }
function normalizeAdminDensity(value, fallback = "normal") { return ADMIN_DENSITIES.has(value) ? value : fallback; }
function normalizeDashboardWidgets(value) {
    const result = [], seen = new Set();
    for (const id of Array.isArray(value) ? value : []) if (ADMIN_DASHBOARD_WIDGETS.includes(id) && !seen.has(id)) { seen.add(id); result.push(id); }
    for (const id of ADMIN_DASHBOARD_WIDGETS) if (!seen.has(id)) result.push(id);
    return result;
}
function normalizeHiddenDashboardWidgets(value, savedOrder = ADMIN_DASHBOARD_WIDGETS) {
    const seen = new Set();
    const hidden = (Array.isArray(value) ? value : []).filter(id => ADMIN_DASHBOARD_WIDGETS.includes(id) && !seen.has(id) && seen.add(id));
    for (const id of ADMIN_DEFAULT_HIDDEN_WIDGETS) {
        if (!savedOrder?.includes(id) && !seen.has(id)) { hidden.push(id); seen.add(id); }
    }
    return hidden;
}

const DASHBOARD_WIDTHS = Object.freeze([2, 3, 4, 6, 12]);
function dashboardAllowedWidths(id) {
    switch (dashboardWidgetType(id)) {
        case "table": return [6, 12];
        case "panel": return [4, 6, 12];
        case "chart": return [3, 4, 6, 12];
        default: return DASHBOARD_WIDTHS;
    }
}
function dashboardDefaultWidth(id) {
    const node = document.querySelector(`#dashboard-overview-grid [data-dashboard-widget="${id}"]`);
    if (!node) return 2;
    if (node.classList.contains("pool-card")) return 12;
    if (node.classList.contains("overview-wide-chart")) return 6;
    if (node.classList.contains("stat")) return 2;
    return 4;
}
function normalizeDashboardWidgetSizes(value) {
    if (value === null || value === undefined) return null;
    if (!value || typeof value !== "object" || Array.isArray(value)) return null;
    const result = {};
    for (const [id, span] of Object.entries(value)) {
        if (ADMIN_DASHBOARD_BY_ID.has(id) && dashboardAllowedWidths(id).includes(span)
            && span !== dashboardDefaultWidth(id)) result[id] = span;
    }
    return result;
}
const DASHBOARD_MAX_ROWS = 32;
function normalizeDashboardWidgetPositions(value) {
    if (!value || typeof value !== "object" || Array.isArray(value)) return null;
    const columns = Number(value.columns);
    if (!Number.isInteger(columns) || columns < 1 || columns > 24 || !value.items || typeof value.items !== "object") return null;
    const items = {};
    for (const [id, cell] of Object.entries(value.items)) {
        if (!ADMIN_DASHBOARD_BY_ID.has(id) || !Array.isArray(cell) || cell.length !== 2) continue;
        const [column, row] = cell.map(Number);
        if (Number.isInteger(column) && Number.isInteger(row) && column >= 0 && column < columns && row >= 0 && row <= 2048) items[id] = [column, row];
    }
    return Object.keys(items).length ? { columns, items } : null;
}
function normalizeDashboardWidgetHeights(value) {
    if (!value || typeof value !== "object" || Array.isArray(value)) return null;
    const result = {};
    for (const [id, rows] of Object.entries(value)) {
        if (ADMIN_DASHBOARD_BY_ID.has(id) && Number.isInteger(rows) && rows >= 1 && rows <= DASHBOARD_MAX_ROWS) result[id] = rows;
    }
    return Object.keys(result).length ? result : null;
}
function dashboardWidgetWidth(id, sizes) {
    return sizes?.[id] ?? dashboardDefaultWidth(id);
}
function dashboardVisualOrder(order, sizes = null) {
    const normalized = normalizeDashboardWidgets(order);
    if (sizes !== null) return normalized;
    return normalized.map((id, index) => ({ id, index }))
        .sort((a, b) => (window.rustProxyMasonry?.groupFor?.(a.id) ?? 0) -
            (window.rustProxyMasonry?.groupFor?.(b.id) ?? 0) || a.index - b.index)
        .map(item => item.id);
}
function browserLanguage() {
    const packs = [...languagePacks.values()], candidates = (navigator.languages || [navigator.language]).filter(Boolean).map(value => value.replaceAll("_", "-").toLowerCase());
    return candidates.map(value => packs.find(pack => pack.meta.locale.toLowerCase() === value || pack.id.replaceAll("_", "-").toLowerCase() === value) || packs.find(pack => pack.meta.locale.toLowerCase().split("-")[0] === value.split("-")[0])).find(Boolean)?.id || defaultLanguage;
}
function applyAdminTheme(value, cache = true) {
    const theme = normalizeAdminTheme(value); document.documentElement.dataset.theme = theme;
    refreshThemePicker(theme);
    if (cache) { try { localStorage.setItem("rp-theme", theme); } catch { } }
    return theme;
}
function applyAdminFont(value, cache = true) {
    const font = normalizeAdminFont(value); document.documentElement.dataset.font = font;
    const select = $("ui-font"); if (select) select.value = font;
    if (cache) { try { localStorage.setItem("rp-font", font); } catch { } }
    return font;
}
function themeFontLabel(font) { return ADMIN_FONT_NAMES[font] || t("fontSystem"); }
function refreshThemePicker(active = document.documentElement.dataset.theme || "dark") {
    const target = $("theme-picker"); if (!target || !languagePacks.size) return;
    if (!target.childElementCount) {
        for (const group of ["dark", "light"]) {
            const heading = el("span", undefined, "theme-picker-group"); heading.dataset.themeGroup = group;
            const grid = el("div", undefined, "theme-picker-grid");
            for (const [id, kind, font] of ADMIN_THEME_LIST.filter(([, kind]) => kind === group)) {
                const button = el("button", undefined, "theme-choice"); button.type = "button"; button.dataset.themePreview = id; button.dataset.themeFont = font;
                const preview = el("span", undefined, "theme-choice-preview"); preview.setAttribute("aria-hidden", "true");
                const side = el("span", undefined, "tp-side"); for (let i = 0; i < 4; i++) side.append(el("i"));
                const main = el("span", undefined, "tp-main");
                const head = el("span", undefined, "tp-head"); head.append(el("i", undefined, "tp-title"), el("i", undefined, "tp-button"));
                const card = el("span", undefined, "tp-card");
                const ns = "http://www.w3.org/2000/svg", chart = document.createElementNS(ns, "svg");
                chart.setAttribute("viewBox", "0 0 100 34"); chart.setAttribute("preserveAspectRatio", "none");
                for (const [tag, cls, attr, value] of [["path", "tp-grid", "d", "M0 11H100M0 22H100"], ["polyline", "tp-line-1", "points", "0,26 14,20 28,23 42,12 56,16 70,7 84,12 100,5"], ["polyline", "tp-line-2", "points", "0,30 14,28 28,19 42,22 56,13 70,18 84,10 100,14"]]) {
                    const shape = document.createElementNS(ns, tag); shape.setAttribute("class", cls); shape.setAttribute(attr, value); chart.append(shape);
                }
                card.append(chart);
                const stats = el("span", undefined, "tp-stats"); for (const tone of ["ok", "warn", "err"]) stats.append(el("i", undefined, `tp-${tone}`));
                main.append(head, card, stats); preview.append(side, main);
                const meta = el("span", undefined, "theme-choice-meta");
                meta.append(el("b"), el("small"), el("span", undefined, "theme-choice-font"));
                button.append(preview, meta);
                button.addEventListener("click", () => selectAdminTheme(id, button));
                grid.append(button);
            }
            target.append(heading, grid);
        }
    }
    for (const heading of target.querySelectorAll(".theme-picker-group")) heading.textContent = t(heading.dataset.themeGroup === "dark" ? "themeGroupDark" : "themeGroupLight");
    for (const button of target.querySelectorAll(".theme-choice")) {
        const id = button.dataset.themePreview, key = `theme_${id}`;
        button.classList.toggle("active", id === active); button.setAttribute("aria-pressed", String(id === active));
        const [name, description, font] = button.lastElementChild.children;
        name.textContent = t(`${key}Name`); description.textContent = t(`${key}Description`);
        font.textContent = `Aa / ${themeFontLabel(button.dataset.themeFont)}`;
    }
    const themeOption = $("ui-font")?.querySelector('option[value="theme"]');
    const pairing = ADMIN_THEME_LIST.find(([id]) => id === active)?.[2] || "system";
    if (themeOption) themeOption.textContent = `${t("fontTheme")} / ${themeFontLabel(pairing)}`;
}
function selectAdminTheme(next, control) {
    const previous = adminPreferences?.theme || "dark";
    if (next === previous) return;
    applyAdminTheme(next); void saveAppearancePreference({ theme: next }, control, () => applyAdminTheme(previous));
}
function applyAdminLanguage(value, cache = true, rerender = true) {
    const preference = normalizeAdminLanguage(value); languagePreference = preference;
    if (languagePacks.size) language = preference === "auto" ? browserLanguage() : (languagePacks.has(preference) ? preference : browserLanguage());
    const select = $("language"); if (select) select.value = preference === "auto" ? "auto" : language;
    if (cache) { try { localStorage.setItem("rp-language", preference); } catch { } }
    if (rerender && languagePacks.size) translate();
    return preference;
}
function applyAdminUiScale(value, cache = true) {
    const scale = normalizeAdminUiScale(value), root = document.documentElement, fieldScale = Math.min(1.1, Math.max(.9, 1 + (scale - 100) / 300));
    root.style.setProperty("--ui-scale", String(scale / 100));
    root.style.setProperty("--ui-field-font-size", `${(12 * fieldScale).toFixed(2)}px`);
    root.style.setProperty("--ui-field-pad-y", `${(6 * fieldScale).toFixed(2)}px`);
    root.style.setProperty("--ui-field-pad-x", `${(8 * fieldScale).toFixed(2)}px`);
    root.style.setProperty("--ui-field-min-height", `${(31 * fieldScale).toFixed(2)}px`);
    root.style.setProperty("--ui-check-size", `${(15 * fieldScale).toFixed(2)}px`);
    root.style.setProperty("--ui-range-height", `${(18 * fieldScale).toFixed(2)}px`);
    const slider = $("ui-scale"), output = $("ui-scale-value"); if (slider) slider.value = String(scale); if (output) output.textContent = `${scale}%`;
    if (cache) { try { localStorage.setItem("rp-ui-scale", String(scale)); } catch { } }
    return scale;
}
function applyAdminTimeFormat(value) { const format = normalizeAdminTimeFormat(value); const select = $("ui-time-format"); if (select) select.value = format; return format; }
function applyAdminChartStyle(value) {
    const style = normalizeAdminChartStyle(value); document.documentElement.dataset.chartStyle = style;
    const select = $("ui-chart-style"); if (select) select.value = style; refreshChartStylePalette(style); return style;
}
function applyAdminChartTooltips(value) {
    const enabled = value === true;
    document.documentElement.dataset.chartTooltips = String(enabled);
    const input = $("ui-chart-tooltips"); if (input) input.checked = enabled;
    window.rustProxyChartScale?.refreshAxes?.();
    return enabled;
}
function applyAdminChartAxes(value) {
    const enabled = value === true;
    document.documentElement.dataset.chartAxes = String(enabled);
    const input = $("ui-chart-axes"); if (input) input.checked = enabled;
    window.rustProxyChartScale?.refreshAxes?.();
    return enabled;
}
function applyAdminInterfaceIcons(value) { return window.rustProxyIcons?.setEnabled?.(value === true) ?? false; }
function applyAdminLogoAnimation(value) { return window.rustProxyLogoAnimation?.setEnabled?.(value === true) ?? false; }
function applyAdminStableDialogPosition(value) {
    const enabled = value !== false;
    document.documentElement.dataset.stableDialogPosition = String(enabled);
    const input = $("ui-stable-dialog-position"); if (input) input.checked = enabled;
    return enabled;
}
function applyAdminSwitchControls(value) {
    const enabled = value !== false;
    document.documentElement.dataset.switchControls = String(enabled);
    const input = $("ui-switch-controls"); if (input) input.checked = enabled;
    return enabled;
}
function applyAdminButtonStyle(value) {
    const style = normalizeAdminButtonStyle(value); document.documentElement.dataset.buttonStyle = style;
    const select = $("ui-button-style"); if (select) select.value = style; return style;
}
function applyAdminCornerStyle(value, cache = true) {
    const style = normalizeAdminCornerStyle(value);
    document.documentElement.dataset.cornerStyle = style;
    const select = $("ui-corner-style"); if (select) select.value = style;
    if (cache) { try { localStorage.setItem("rp-corner-style", style); } catch { } }
    return style;
}
function applyAdminTableDensity(value) {
    const density = normalizeAdminDensity(value); document.documentElement.dataset.tableDensity = density;
    const select = $("ui-table-density"); if (select) select.value = density; return density;
}
function applyAdminDashboardDensity(value) {
    const density = normalizeAdminDensity(value, "compact"); document.documentElement.dataset.dashboardDensity = density;
    const select = $("ui-dashboard-density"); if (select) select.value = density; return density;
}
function applyDashboardLayout(order, hidden, sizes = null, heights = undefined) {
    const normalizedOrder = normalizeDashboardWidgets(order), hiddenSet = new Set(normalizeHiddenDashboardWidgets(hidden));
    const widths = normalizeDashboardWidgetSizes(sizes);
    const grid = document.querySelector("#panel-overview .stats-grid");
    if (!grid) return { order: normalizedOrder, hidden: [...hiddenSet], sizes: widths };
    grid.dataset.overviewLayoutMode = widths === null ? "legacy" : "custom";
    const nodes = new Map([...grid.querySelectorAll("[data-dashboard-widget]")].map(node => [node.dataset.dashboardWidget, node]));
    const orderedNodes = normalizedOrder.map(id => nodes.get(id)).filter(Boolean);
    for (const node of orderedNodes) {
        node.hidden = hiddenSet.has(node.dataset.dashboardWidget);
        node.dataset.dashboardSpan = String(dashboardWidgetWidth(node.dataset.dashboardWidget, widths));
    }
    const currentNodes = [...grid.querySelectorAll("[data-dashboard-widget]")];
    if (orderedNodes.some((node, index) => node !== currentNodes[index])) grid.append(...orderedNodes);
    window.rustProxyStreamDashboard?.syncVisibility?.([...hiddenSet]); window.rustProxyDockerDashboard?.syncVisibility?.([...hiddenSet]);
    window.rustProxyBackendDashboard?.syncVisibility?.([...hiddenSet]);
    window.rustProxyMasonry?.refresh?.();
    if (heights !== undefined) window.rustProxyOverviewRows?.setHeights?.(normalizeDashboardWidgetHeights(heights));
    window.rustProxyOverviewRows?.schedule?.();
    if (typeof latestStatus !== "undefined" && latestStatus && currentPanel === "overview") { window.rustProxyStreamDashboard?.render?.(latestStatus, [...hiddenSet], false); window.rustProxyDockerDashboard?.render?.(latestStatus, [...hiddenSet], false); window.rustProxyBackendDashboard?.render?.(latestStatus, [...hiddenSet], false); window.rustProxyExtraOverview?.render?.(latestStatus, false); window.rustProxyWideOverview?.render?.(latestStatus, false); window.rustProxyWebOverview?.render?.(latestStatus, false); }
    return { order: normalizedOrder, hidden: [...hiddenSet], sizes: widths };
}
function dashboardWidgetLabel(id) {
    const widget = ADMIN_DASHBOARD_BY_ID.get(id);
    if (!widget) return id;
    const scope = window.rustProxyDockerDashboard?.scopeLabel?.(id);
    return `${t(widget.label_key)}${scope ? ` / ${scope}` : widget.instance > 1 ? ` #${widget.instance}` : ""}`;
}
function dashboardWidgetBaseLabel(id) {
    const widget = ADMIN_DASHBOARD_BY_ID.get(id);
    return widget ? t(widget.label_key) : id;
}
const DASHBOARD_DISPLAY_TYPE_KEYS = Object.freeze({
    value: "overviewBlockTypeValue", value_chart: "overviewBlockTypeValueChart",
    chart: "overviewBlockTypeChart", panel: "overviewBlockTypePanel", table: "overviewBlockTypeTable",
});
function dashboardWidgetType(id) {
    return ADMIN_DASHBOARD_BY_ID.get(id)?.display_type || "value";
}
function dashboardWidgetTypeLabel(id) {
    return t(DASHBOARD_DISPLAY_TYPE_KEYS[dashboardWidgetType(id)] || "overviewBlockTypeValue");
}
function dashboardWidgetTypeBadge(id) {
    const tag = el("span", dashboardWidgetTypeLabel(id), "overview-widget-type");
    tag.dataset.blockType = dashboardWidgetType(id);
    return tag;
}
function renderDashboardWidgetSettings() {
    const list = $("dashboard-widget-list"); if (!list) return;
    const previousScroll = list.scrollLeft;
    const focusedRow = document.activeElement?.closest?.("[data-dashboard-widget-setting]");
    const focusedId = focusedRow && list.contains?.(focusedRow) ? focusedRow.dataset.dashboardWidgetSetting : null;
    const focusedAction = focusedId ? document.activeElement?.dataset.dashboardWidgetAction : null;
    const current = adminPreferences || ADMIN_APPEARANCE_DEFAULTS, order = dashboardVisualOrder(current.dashboard_widgets, current.dashboard_widget_sizes), hidden = new Set(normalizeHiddenDashboardWidgets(current.dashboard_hidden_widgets));
    const docker = window.rustProxyDockerDashboard, representatives = new Set(docker?.collapseHidden?.(order.filter(id => hidden.has(id))) || []);
    const rows = order.map((id, index) => {
        if (docker?.isDocker?.(id) && hidden.has(id) && !representatives.has(id)) return null;
        const row = el("div", undefined, "dashboard-widget-setting"); row.dataset.dashboardWidgetSetting = id;
        const visible = !hidden.has(id);
        const toggle = el("button", undefined, "dashboard-widget-toggle"); toggle.type = "button"; toggle.dataset.dashboardWidgetAction = "toggle"; toggle.classList.toggle("is-hidden", !visible); toggle.setAttribute("aria-pressed", String(visible)); toggle.setAttribute("aria-label", `${t("dashboardWidgetVisible")}: ${dashboardWidgetLabel(id)}`);
        const descriptionKey = ADMIN_DASHBOARD_BY_ID.get(id)?.description_key;
        if (descriptionKey) {
            const description = t(descriptionKey);
            row.title = description;
            toggle.setAttribute("aria-description", description);
        }
        toggle.append(el("span", undefined, "dashboard-widget-visibility"), el("span", dashboardWidgetLabel(id), "dashboard-widget-setting-label"));
        const actions = el("span", undefined, "dashboard-widget-setting-actions");
        const up = el("button", "←", "quiet"); up.type = "button"; up.dataset.dashboardWidgetAction = "up"; up.disabled = index === 0; up.setAttribute("aria-label", t("dashboardWidgetsMoveEarlier"));
        const down = el("button", "→", "quiet"); down.type = "button"; down.dataset.dashboardWidgetAction = "down"; down.disabled = index === order.length - 1; down.setAttribute("aria-label", t("dashboardWidgetsMoveLater"));
        toggle.addEventListener("click", () => {
            const previous = [...hidden], next = new Set(hidden); if (visible) next.add(id); else next.delete(id);
            if (adminPreferences) adminPreferences.dashboard_hidden_widgets = [...next]; applyDashboardLayout(order, [...next], current.dashboard_widget_sizes); renderDashboardWidgetSettings();
            void saveAppearancePreference({ dashboard_hidden_widgets: [...next] }, toggle, () => { if (adminPreferences) adminPreferences.dashboard_hidden_widgets = previous; applyDashboardLayout(order, previous, current.dashboard_widget_sizes); renderDashboardWidgetSettings(); });
        });
        const move = delta => {
            const previous = [...order], next = [...order], at = next.indexOf(id), target = at + delta; if (at < 0 || target < 0 || target >= next.length) return;
            [next[at], next[target]] = [next[target], next[at]];
            const previousSizes = current.dashboard_widget_sizes;
            if (adminPreferences) { adminPreferences.dashboard_widgets = next; adminPreferences.dashboard_widget_sizes = normalizeDashboardWidgetSizes(previousSizes) ?? {}; }
            applyDashboardLayout(next, [...hidden], current.dashboard_widget_sizes); renderDashboardWidgetSettings();
            void saveAppearancePreference({ dashboard_widgets: next, dashboard_widget_sizes: current.dashboard_widget_sizes }, null, () => {
                if (adminPreferences) { adminPreferences.dashboard_widgets = previous; adminPreferences.dashboard_widget_sizes = previousSizes; }
                applyDashboardLayout(previous, [...hidden], previousSizes); renderDashboardWidgetSettings();
            });
        };
        up.addEventListener("click", () => move(-1)); down.addEventListener("click", () => move(1)); actions.append(up, down); row.append(toggle, actions); return row;
    });
    list.replaceChildren(...rows.filter(Boolean));
    list.scrollLeft = previousScroll;
    if (focusedId && focusedAction) {
        const row = [...list.children].find(item => item.dataset.dashboardWidgetSetting === focusedId);
        row?.querySelector(`[data-dashboard-widget-action="${focusedAction}"]`)?.focus({ preventScroll: true });
    }
    syncDashboardWidgetListView();
    if (typeof requestAnimationFrame === "function") requestAnimationFrame(syncDashboardWidgetScrollButtons);
}
let dashboardWidgetListExpanded = false;
function syncDashboardWidgetListView() {
    const list = $("dashboard-widget-list"), expand = $("dashboard-widget-expand");
    if (!list || !expand) return;
    list.classList.toggle("is-expanded", dashboardWidgetListExpanded);
    expand.setAttribute("aria-expanded", String(dashboardWidgetListExpanded));
    const key = dashboardWidgetListExpanded ? "dashboardWidgetsCompact" : "dashboardWidgetsShowAll";
    expand.dataset.i18n = key;
    expand.textContent = t(key);
    for (const id of ["dashboard-widget-scroll-prev", "dashboard-widget-scroll-next"]) {
        const button = $(id); if (button) button.hidden = dashboardWidgetListExpanded;
    }
    syncDashboardWidgetScrollButtons();
}
function syncDashboardWidgetScrollButtons() {
    const list = $("dashboard-widget-list"); if (!list) return;
    const previous = $("dashboard-widget-scroll-prev"), next = $("dashboard-widget-scroll-next");
    if (previous) previous.disabled = dashboardWidgetListExpanded || list.scrollLeft <= 1;
    if (next) next.disabled = dashboardWidgetListExpanded || list.scrollLeft + list.clientWidth >= list.scrollWidth - 1;
}
$("dashboard-widget-expand")?.addEventListener("click", () => {
    dashboardWidgetListExpanded = !dashboardWidgetListExpanded;
    syncDashboardWidgetListView();
});
$("dashboard-widget-list")?.addEventListener?.("scroll", syncDashboardWidgetScrollButtons, { passive: true });
window.addEventListener?.("resize", syncDashboardWidgetScrollButtons);
for (const [id, direction] of [["dashboard-widget-scroll-prev", -1], ["dashboard-widget-scroll-next", 1]]) {
    $(id)?.addEventListener("click", () => {
        const list = $("dashboard-widget-list");
        if (!list) return;
        list.scrollBy({ left: direction * Math.max(160, list.clientWidth * .8), behavior: "smooth" });
    });
}
function refreshChartStylePalette(active = adminPreferences?.chart_style || "default") {
    const target = $("chart-style-palette"); if (!target || !languagePacks.size) return;
    for (const style of ADMIN_CHART_STYLES) {
        let button = [...target.children].find(node => node.dataset.chartPreset === style);
        if (!button) {
            button = el("button", undefined, "chart-style-choice"); button.type = "button"; button.dataset.chartPreset = style;
            const swatches = el("span", undefined, "chart-style-swatches"); for (let i = 1; i <= 4; i++) swatches.append(el("i"));
            button.append(swatches, el("span"));
            button.addEventListener("click", () => { const select = $("ui-chart-style"); if (!select) return; select.value = style; select.dispatchEvent(new Event("change", { bubbles: true })); });
            target.append(button);
        }
        button.classList.toggle("active", style === active);
        button.setAttribute("aria-pressed", String(style === active));
        const caption = button.lastElementChild, label = t(CHART_STYLE_KEYS[style]);
        if (caption.textContent !== label) caption.textContent = label;
    }
}
function refreshAppearanceUi({ palette = true, widgets = true, refresh = true, presets = true, search = true } = {}) {
    refreshThemePicker();
    if (palette) refreshChartStylePalette();
    if (widgets) renderDashboardWidgetSettings();
    if (refresh) renderRefreshPreferences(adminPreferences?.refresh);
    if (presets) window.rustProxyDashboardLayout?.refresh?.();
    if (search) window.rustProxySettings?.refreshSearch?.();
}
function formatDateTime(value) { const date = value instanceof Date ? value : new Date(value); if (Number.isNaN(date.getTime())) return String(date); return formatDateParts(date, true, (adminPreferences?.time_format || "24h") === "12h"); }
function formatTime(value) { const date = value instanceof Date ? value : new Date(value); if (Number.isNaN(date.getTime())) return String(date); return formatDateParts(date, false, (adminPreferences?.time_format || "24h") === "12h"); }
function applyAdminPreferences(value, cache = true) {
    if (!value) return value;

    const editing = window.rustProxyInlineLayout?.currentDraft?.();
    const savedOrder = normalizeDashboardWidgets(value.dashboard_widgets);
    const savedHidden = normalizeHiddenDashboardWidgets(value.dashboard_hidden_widgets, value.dashboard_widgets);
    const savedSizes = normalizeDashboardWidgetSizes(value.dashboard_widget_sizes);
    const savedHeights = normalizeDashboardWidgetHeights(value.dashboard_widget_heights);
    const savedAutoFit = value.dashboard_auto_fit !== false;
    const savedPositions = normalizeDashboardWidgetPositions(value.dashboard_widget_positions);
    const layoutChanged = !adminPreferences || JSON.stringify([
        adminPreferences.dashboard_widgets, adminPreferences.dashboard_hidden_widgets,
        adminPreferences.dashboard_widget_sizes, adminPreferences.dashboard_widget_heights,
        adminPreferences.dashboard_auto_fit, adminPreferences.dashboard_widget_positions,
    ]) !== JSON.stringify([
        savedOrder, savedHidden, savedSizes, savedHeights, savedAutoFit, savedPositions,
    ]);
    if (layoutChanged) {
        window.rustProxyOverviewRows?.setPositions?.(editing ? editing.positions : savedPositions);
        window.rustProxyOverviewRows?.setAutoFit?.(editing ? editing.autoFit !== false : savedAutoFit);
        if (editing) applyDashboardLayout(editing.order, editing.hidden, editing.sizes, editing.heights);
        else applyDashboardLayout(savedOrder, savedHidden, savedSizes, savedHeights);
    }
    const languageChanged = !adminPreferences || adminPreferences.language !== normalizeAdminLanguage(value.language);
    const normalized = {
        ...value,
        refresh: normalizeRefreshPreferences(value.refresh),
        theme: applyAdminTheme(value.theme, cache), font: applyAdminFont(value.font, cache), language: applyAdminLanguage(value.language, cache, false), ui_scale: applyAdminUiScale(value.ui_scale, cache),
        time_format: applyAdminTimeFormat(value.time_format), chart_style: applyAdminChartStyle(value.chart_style), chart_axes: applyAdminChartAxes(value.chart_axes), chart_tooltips: applyAdminChartTooltips(value.chart_tooltips), interface_icons: applyAdminInterfaceIcons(value.interface_icons), logo_animation: applyAdminLogoAnimation(value.logo_animation), stable_dialog_position: applyAdminStableDialogPosition(value.stable_dialog_position), switch_controls: applyAdminSwitchControls(value.switch_controls), button_style: applyAdminButtonStyle(value.button_style), corner_style: applyAdminCornerStyle(value.corner_style, cache), table_density: applyAdminTableDensity(value.table_density),
        dashboard_density: applyAdminDashboardDensity(value.dashboard_density), dashboard_widgets: savedOrder, dashboard_hidden_widgets: savedHidden, dashboard_widget_sizes: savedSizes, dashboard_widget_heights: savedHeights, dashboard_widget_positions: savedPositions, dashboard_auto_fit: savedAutoFit,
    };
    const changed = (...keys) => !adminPreferences || keys.some(key =>
        JSON.stringify(adminPreferences[key]) !== JSON.stringify(normalized[key]));
    const refreshChanged = changed("refresh");
    const paletteChanged = changed("chart_style") || languageChanged;
    const widgetSettingsChanged = layoutChanged || languageChanged;
    const sidebarChanged = changed("sidebar_collapsed");
    const poolOrVhostChanged = changed("backend_table_columns", "backend_table_sort", "backend_table_descending", "backend_table_responsive_charts", "vhost_list_sort", "vhost_list_descending");
    const dockerChanged = changed("docker_vhost_sort", "docker_vhost_descending");
    const redirectChanged = changed("redirect_list_sort", "redirect_list_descending");
    const notfoundChanged = changed("notfound_list_sort", "notfound_list_descending");
    const streamChanged = changed("stream_list_sort", "stream_list_descending");
    adminPreferences = normalized;
    if (refreshChanged) window.rustProxyRefresh?.update(normalized.refresh);
    if (poolOrVhostChanged) window.rustProxyVhosts?.applyPreferences(normalized);
    if (dockerChanged) window.rustProxyDocker?.applyPreferences(normalized);
    if (redirectChanged) window.rustProxyRedirects?.applyPreferences(normalized);
    if (notfoundChanged) window.rustProxyNotFound?.applyPreferences(normalized);
    if (streamChanged) window.rustProxyStreams?.applyPreferences(normalized);
    if (languagePacks.size && languageChanged) translate();
    else refreshAppearanceUi({
        palette: paletteChanged, widgets: widgetSettingsChanged,
        refresh: refreshChanged, presets: layoutChanged, search: false
    });
    if (sidebarChanged) window.rustProxySidebar?.applyPreference?.(normalized.sidebar_collapsed === true);
    if (layoutChanged) window.rustProxyOverviewRows?.reveal?.();
    if (changed("dashboard_bar_widgets")) window.rustProxyOverviewBars?.sync?.();
    return normalized;
}
try { applyAdminTheme(localStorage.getItem("rp-theme") || "dark", false); } catch { applyAdminTheme("dark", false); }
try { applyAdminFont(localStorage.getItem("rp-font") || "theme", false); } catch { applyAdminFont("theme", false); }
try { applyAdminUiScale(localStorage.getItem("rp-ui-scale") || 100, false); } catch { applyAdminUiScale(100, false); }
try { applyAdminCornerStyle(localStorage.getItem("rp-corner-style") || "default", false); } catch { applyAdminCornerStyle("default", false); }
try { localStorage.removeItem("rp-dashboard-layout"); } catch { }

async function loadAdminPreferences(force = false) {
    if (!authenticated) return adminPreferences;
    if (adminPreferences && !force) return adminPreferences;
    if (adminPreferencesLoading) return adminPreferencesLoading;
    const epoch = authEpoch;
    adminPreferencesLoading = (async () => {
        try {
            const value = await api("/api/preferences");
            if (!authenticated || epoch !== authEpoch) return adminPreferences;
            adminPreferencesUnavailable = false;
            return applyAdminPreferences(value);
        } catch (error) {
            if (error.status === 401 || !authenticated || epoch !== authEpoch) throw error;
            console.warn("Preferences unavailable; using defaults", error);
            adminPreferencesUnavailable = true;
            return applyAdminPreferences({ ...ADMIN_APPEARANCE_DEFAULTS, refresh: REFRESH_DEFAULTS });
        }
    })();
    try { return await adminPreferencesLoading; } finally { adminPreferencesLoading = null; }
}
function updateAdminPreferences(patch) {
    const epoch = authEpoch;
    const task = adminPreferencesWrite.then(async () => {
        if (!authenticated || epoch !== authEpoch) throw new Error(t("auth.required"));
        const current = await loadAdminPreferences(adminPreferencesUnavailable);
        if (adminPreferencesUnavailable) throw new Error("Cannot persist preferences while the preference service is unavailable");
        if (!current || !authenticated || epoch !== authEpoch) throw new Error(t("auth.required"));
        const next = { ...current, ...patch };
        next.refresh = normalizeRefreshPreferences(next.refresh);
        next.theme = normalizeAdminTheme(next.theme); next.font = normalizeAdminFont(next.font); next.language = normalizeAdminLanguage(next.language); next.ui_scale = normalizeAdminUiScale(next.ui_scale);
        next.time_format = normalizeAdminTimeFormat(next.time_format); next.chart_style = normalizeAdminChartStyle(next.chart_style); next.chart_axes = next.chart_axes === true; next.chart_tooltips = next.chart_tooltips === true; next.interface_icons = next.interface_icons === true; next.logo_animation = next.logo_animation === true; next.stable_dialog_position = next.stable_dialog_position !== false; next.switch_controls = next.switch_controls !== false; next.button_style = normalizeAdminButtonStyle(next.button_style); next.corner_style = normalizeAdminCornerStyle(next.corner_style); next.table_density = normalizeAdminDensity(next.table_density);
        next.dashboard_density = normalizeAdminDensity(next.dashboard_density, "compact"); next.dashboard_widgets = normalizeDashboardWidgets(next.dashboard_widgets); next.dashboard_hidden_widgets = normalizeHiddenDashboardWidgets(next.dashboard_hidden_widgets); next.dashboard_widget_sizes = normalizeDashboardWidgetSizes(next.dashboard_widget_sizes); next.dashboard_widget_heights = normalizeDashboardWidgetHeights(next.dashboard_widget_heights); next.dashboard_widget_positions = normalizeDashboardWidgetPositions(next.dashboard_widget_positions); next.dashboard_auto_fit = next.dashboard_auto_fit !== false; next.sidebar_collapsed = next.sidebar_collapsed === true;
        const saved = await api("/api/preferences", { method: "PUT", body: JSON.stringify(next) });
        if (!authenticated || epoch !== authEpoch) return adminPreferences;
        return applyAdminPreferences(saved);
    });
    adminPreferencesWrite = task.catch(() => undefined); return task;
}
function resetAdminPreferences() { adminPreferences = null; adminPreferencesLoading = null; adminPreferencesUnavailable = false; adminPreferencesWrite = Promise.resolve(); applyAdminInterfaceIcons(false); applyAdminLogoAnimation(false); applyAdminStableDialogPosition(true); window.rustProxyRefresh?.update(REFRESH_DEFAULTS); }
function renderRefreshPreferences(value = REFRESH_DEFAULTS) {
    const refresh = normalizeRefreshPreferences(value);
    const switcher = $("refresh-live-enabled"); if (switcher) switcher.checked = refresh.live_enabled;
    for (const field of Object.keys(REFRESH_CHOICES)) {
        const input = $(`refresh-${field.replaceAll("_", "-")}`);
        if (input) input.value = String(refresh[field]);
    }
    const manual = refresh.system_info_seconds === 0 || !refresh.live_enabled;
    const hint = $("system-info-refresh-note");
    if (hint) hint.textContent = t(manual ? "refreshManualHint" : "refreshSystemHint");
}
for (const control of document.querySelectorAll("[data-refresh-preference]")) {
    control.addEventListener("change", () => {
        const key = control.dataset.refreshPreference;
        const previous = normalizeRefreshPreferences(adminPreferences?.refresh);
        const value = key === "live_enabled" ? control.checked : Number(control.value);
        if (key !== "live_enabled" && !REFRESH_CHOICES[key]?.includes(value)) {
            renderRefreshPreferences(previous); return;
        }
        const next = { ...previous, [key]: value };
        if (adminPreferences) adminPreferences.refresh = next;
        window.rustProxyRefresh?.update(next); renderRefreshPreferences(next);
        void saveAppearancePreference({ refresh: next }, control, () => {
            if (adminPreferences) adminPreferences.refresh = previous;
            window.rustProxyRefresh?.update(previous); renderRefreshPreferences(previous);
        });
    });
}
$("refresh-reset")?.addEventListener("click", () => {
    const previous = normalizeRefreshPreferences(adminPreferences?.refresh), next = { ...REFRESH_DEFAULTS };
    if (adminPreferences) adminPreferences.refresh = next;
    window.rustProxyRefresh?.update(next); renderRefreshPreferences(next);
    void saveAppearancePreference({ refresh: next }, $("refresh-reset"), () => {
        if (adminPreferences) adminPreferences.refresh = previous;
        window.rustProxyRefresh?.update(previous); renderRefreshPreferences(previous);
    });
});
window.rustProxyPreferences = { load: loadAdminPreferences, update: updateAdminPreferences, current: () => adminPreferences, applyTheme: applyAdminTheme, refreshAppearanceUi };

async function saveAppearancePreference(patch, control, rollback) {
    if (control) control.disabled = true;
    try { await updateAdminPreferences(patch); }
    catch (error) { rollback?.(); if (error.status !== 401) toast(error.message, true); }
    finally { if (control) control.disabled = false; }
}
$("language")?.addEventListener("change", () => {
    const control = $("language"), previous = adminPreferences?.language || "auto", next = normalizeAdminLanguage(control.value);
    applyAdminLanguage(next); void saveAppearancePreference({ language: next }, control, () => applyAdminLanguage(previous));
});
$("ui-font")?.addEventListener("change", () => {
    const control = $("ui-font"), previous = adminPreferences?.font || "theme", next = normalizeAdminFont(control.value);
    applyAdminFont(next); void saveAppearancePreference({ font: next }, control, () => applyAdminFont(previous));
});
$("ui-scale")?.addEventListener("input", () => applyAdminUiScale($("ui-scale").value));
$("ui-scale")?.addEventListener("change", () => {
    const control = $("ui-scale"), previous = adminPreferences?.ui_scale || 100, next = normalizeAdminUiScale(control.value);
    void saveAppearancePreference({ ui_scale: next }, control, () => applyAdminUiScale(previous));
});
$("ui-time-format")?.addEventListener("change", () => {
    const control = $("ui-time-format"), previous = adminPreferences?.time_format || "24h", next = normalizeAdminTimeFormat(control.value);
    applyAdminTimeFormat(next); if (adminPreferences) adminPreferences.time_format = next; translate();
    void saveAppearancePreference({ time_format: next }, control, () => { if (adminPreferences) adminPreferences.time_format = previous; applyAdminTimeFormat(previous); translate(); });
});
$("ui-chart-style")?.addEventListener("change", () => {
    const control = $("ui-chart-style"), previous = adminPreferences?.chart_style || "default", next = normalizeAdminChartStyle(control.value);
    applyAdminChartStyle(next); if (adminPreferences) adminPreferences.chart_style = next; void saveAppearancePreference({ chart_style: next }, control, () => { if (adminPreferences) adminPreferences.chart_style = previous; applyAdminChartStyle(previous); });
});
$("ui-chart-axes")?.addEventListener("change", () => {
    const control = $("ui-chart-axes"), previous = adminPreferences?.chart_axes === true, next = control.checked;
    applyAdminChartAxes(next); if (adminPreferences) adminPreferences.chart_axes = next;
    void saveAppearancePreference({ chart_axes: next }, control, () => {
        if (adminPreferences) adminPreferences.chart_axes = previous;
        applyAdminChartAxes(previous);
    });
});
$("ui-chart-tooltips")?.addEventListener("change", () => {
    const control = $("ui-chart-tooltips"), previous = adminPreferences?.chart_tooltips === true, next = control.checked;
    applyAdminChartTooltips(next); if (adminPreferences) adminPreferences.chart_tooltips = next;
    void saveAppearancePreference({ chart_tooltips: next }, control, () => {
        if (adminPreferences) adminPreferences.chart_tooltips = previous;
        applyAdminChartTooltips(previous);
    });
});
$("ui-interface-icons")?.addEventListener("change", () => {
    const control = $("ui-interface-icons"), previous = adminPreferences?.interface_icons === true, next = control.checked;
    applyAdminInterfaceIcons(next); if (adminPreferences) adminPreferences.interface_icons = next;
    void saveAppearancePreference({ interface_icons: next }, control, () => {
        if (adminPreferences) adminPreferences.interface_icons = previous;
        applyAdminInterfaceIcons(previous);
    });
});
$("ui-logo-animation")?.addEventListener("change", () => {
    const control = $("ui-logo-animation"), previous = adminPreferences?.logo_animation === true, next = control.checked;
    applyAdminLogoAnimation(next); if (adminPreferences) adminPreferences.logo_animation = next;
    void saveAppearancePreference({ logo_animation: next }, control, () => {
        if (adminPreferences) adminPreferences.logo_animation = previous;
        applyAdminLogoAnimation(previous);
    });
});
$("ui-stable-dialog-position")?.addEventListener("change", () => {
    const control = $("ui-stable-dialog-position"), previous = adminPreferences?.stable_dialog_position !== false, next = control.checked;
    applyAdminStableDialogPosition(next); if (adminPreferences) adminPreferences.stable_dialog_position = next;
    void saveAppearancePreference({ stable_dialog_position: next }, control, () => {
        if (adminPreferences) adminPreferences.stable_dialog_position = previous;
        applyAdminStableDialogPosition(previous);
    });
});
$("ui-switch-controls")?.addEventListener("change", () => {
    const control = $("ui-switch-controls"), previous = adminPreferences?.switch_controls !== false, next = control.checked;
    applyAdminSwitchControls(next); if (adminPreferences) adminPreferences.switch_controls = next;
    void saveAppearancePreference({ switch_controls: next }, control, () => {
        if (adminPreferences) adminPreferences.switch_controls = previous;
        applyAdminSwitchControls(previous);
    });
});
$("ui-button-style")?.addEventListener("change", () => {
    const control = $("ui-button-style"), previous = adminPreferences?.button_style || "normal", next = normalizeAdminButtonStyle(control.value);
    applyAdminButtonStyle(next); if (adminPreferences) adminPreferences.button_style = next; void saveAppearancePreference({ button_style: next }, control, () => { if (adminPreferences) adminPreferences.button_style = previous; applyAdminButtonStyle(previous); });
});
$("ui-corner-style")?.addEventListener("change", () => {
    const control = $("ui-corner-style"), previous = adminPreferences?.corner_style || "default", next = normalizeAdminCornerStyle(control.value);
    applyAdminCornerStyle(next);
    if (adminPreferences) adminPreferences.corner_style = next;
    void saveAppearancePreference({ corner_style: next }, control, () => {
        if (adminPreferences) adminPreferences.corner_style = previous;
        applyAdminCornerStyle(previous);
    });
});
$("ui-table-density")?.addEventListener("change", () => {
    const control = $("ui-table-density"), previous = adminPreferences?.table_density || "normal", next = normalizeAdminDensity(control.value);
    applyAdminTableDensity(next); if (adminPreferences) adminPreferences.table_density = next; void saveAppearancePreference({ table_density: next }, control, () => { if (adminPreferences) adminPreferences.table_density = previous; applyAdminTableDensity(previous); });
});
$("ui-dashboard-density")?.addEventListener("change", () => {
    const control = $("ui-dashboard-density"), previous = adminPreferences?.dashboard_density || "compact", next = normalizeAdminDensity(control.value, "compact");
    applyAdminDashboardDensity(next); if (adminPreferences) adminPreferences.dashboard_density = next; void saveAppearancePreference({ dashboard_density: next }, control, () => { if (adminPreferences) adminPreferences.dashboard_density = previous; applyAdminDashboardDensity(previous); });
});
async function resetAppearancePatch(patch, control, messageKey = "appearanceSectionResetDone") {
    if (control) control.disabled = true; let previous = null;
    try {
        const current = await loadAdminPreferences(); previous = current ? { ...current, dashboard_widgets: [...current.dashboard_widgets], dashboard_hidden_widgets: [...current.dashboard_hidden_widgets], dashboard_widget_sizes: current.dashboard_widget_sizes === null ? null : { ...current.dashboard_widget_sizes }, dashboard_widget_heights: current.dashboard_widget_heights ? { ...current.dashboard_widget_heights } : null } : null;
        if (current) applyAdminPreferences({ ...current, ...patch }); await updateAdminPreferences(patch); toast(t(messageKey));
    } catch (error) { if (previous) applyAdminPreferences(previous); if (error.status !== 401) toast(error.message, true); }
    finally { if (control) control.disabled = false; }
}
document.querySelectorAll("[data-appearance-reset]").forEach(control => control.addEventListener("click", () => {
    const patches = {
        interface: { theme: "dark", font: "theme", language: "auto", ui_scale: 100, time_format: "24h", interface_icons: false, logo_animation: false, stable_dialog_position: true, switch_controls: true, button_style: "normal", corner_style: "default" }, charts: { chart_style: "default", chart_axes: false, chart_tooltips: false }, tables: { table_density: "normal" },
        dashboard: { dashboard_density: ADMIN_DASHBOARD_DEFAULTS.dashboard_density, dashboard_widgets: [...ADMIN_DASHBOARD_WIDGETS], dashboard_hidden_widgets: [...ADMIN_APPEARANCE_DEFAULTS.dashboard_hidden_widgets], dashboard_widget_sizes: null, dashboard_widget_heights: null, dashboard_auto_fit: true, dashboard_bar_widgets: [] },
    };
    void resetAppearancePatch(patches[control.dataset.appearanceReset] || {}, control);
}));
$("appearance-reset")?.addEventListener("click", () => void resetAppearancePatch({ ...ADMIN_APPEARANCE_DEFAULTS, dashboard_widgets: [...ADMIN_DASHBOARD_WIDGETS], dashboard_hidden_widgets: [...ADMIN_APPEARANCE_DEFAULTS.dashboard_hidden_widgets], dashboard_widget_sizes: null, dashboard_widget_heights: null, dashboard_auto_fit: true }, $("appearance-reset"), "appearanceResetDone"));
refreshAppearanceUi();
