const UI_ICON_NS = "http://www.w3.org/2000/svg";
const UI_ICON_SHAPES = Object.freeze({
    activity: [["path", { d: "M3 12h4l2-6 4 12 2-6h6" }]],
    alert: [["path", { d: "M12 3 2.8 20h18.4L12 3Z" }], ["path", { d: "M12 9v4" }], ["circle", { cx: "12", cy: "17", r: ".7", fill: "currentColor", stroke: "none" }]],
    archive: [["rect", { x: "3", y: "5", width: "18", height: "4", rx: "1" }], ["path", { d: "M5 9v10h14V9M9 13h6" }]],
    ban: [["circle", { cx: "12", cy: "12", r: "9" }], ["path", { d: "m5.6 5.6 12.8 12.8" }]],
    book: [["path", { d: "M4 4.5h5.5A2.5 2.5 0 0 1 12 7v13a3 3 0 0 0-3-3H4V4.5ZM20 4.5h-5.5A2.5 2.5 0 0 0 12 7v13a3 3 0 0 1 3-3h5V4.5Z" }]],
    box: [["path", { d: "m12 3 8 4.5v9L12 21l-8-4.5v-9L12 3Z" }], ["path", { d: "m4 7.5 8 4.5 8-4.5M12 12v9" }]],
    certificate: [["rect", { x: "4", y: "3", width: "16", height: "14", rx: "2" }], ["path", { d: "M8 7h8M8 10h5M9 17l-1 4 4-2 4 2-1-4" }]],
    chartCombined: [["path", { d: "M4 4v16h16" }], ["path", { d: "m6 15 4-5 4 3 5-6" }], ["path", { d: "m6 9 4 4 4-5 5 3" }]],
    chartSeparate: [["rect", { x: "3", y: "3", width: "18", height: "8", rx: "1.5" }], ["rect", { x: "3", y: "13", width: "18", height: "8", rx: "1.5" }], ["path", { d: "m6 9 3-3 3 2 3-3 3 2M6 19l3-3 3 2 3-2 3 2" }]],
    check: [["path", { d: "m5 12 4 4L19 6" }]],
    chevronDown: [["path", { d: "m6 9 6 6 6-6" }]],
    chevronLeft: [["path", { d: "m15 6-6 6 6 6" }]],
    chevronRight: [["path", { d: "m9 6 6 6-6 6" }]],
    chevronUp: [["path", { d: "m6 15 6-6 6 6" }]],
    code: [["path", { d: "m9 7-5 5 5 5M15 7l5 5-5 5M13 5l-2 14" }]],
    command: [["rect", { x: "4", y: "4", width: "16", height: "16", rx: "4" }], ["path", { d: "M8 12h8M12 8v8" }]],
    collapse: [["path", { d: "M4 14h6v6M20 10h-6V4M14 10l7-7M3 21l7-7" }]],
    compare: [["rect", { x: "3", y: "4", width: "18", height: "16", rx: "2" }], ["path", { d: "M12 4v16M6 9h3M6 13h3M15 11h3M15 15h3" }]],
    copy: [["rect", { x: "8", y: "8", width: "11", height: "11", rx: "2" }], ["path", { d: "M16 8V6a2 2 0 0 0-2-2H6a2 2 0 0 0-2 2v8a2 2 0 0 0 2 2h2" }]],
    cpu: [["rect", { x: "7", y: "7", width: "10", height: "10", rx: "2" }], ["path", { d: "M9 1v4M15 1v4M9 19v4M15 19v4M1 9h4M1 15h4M19 9h4M19 15h4M10 10h4v4h-4z" }]],
    database: [["ellipse", { cx: "12", cy: "5", rx: "7", ry: "3" }], ["path", { d: "M5 5v7c0 1.7 3.1 3 7 3s7-1.3 7-3V5M5 12v7c0 1.7 3.1 3 7 3s7-1.3 7-3v-7" }]],
    download: [["path", { d: "M12 3v12m0 0-4-4m4 4 4-4M4 19h16" }]],
    edit: [["path", { d: "M4 20h4l11-11-4-4L4 16v4ZM13.5 6.5l4 4" }]],
    eraser: [["path", { d: "m7 20-3.3-3.3a1 1 0 0 1 0-1.4l9.6-9.6a1 1 0 0 1 1.4 0l5.6 5.6a1 1 0 0 1 0 1.4L13 20H7ZM21 20H7M5.5 11.5l7 7" }]],
    expand: [["path", { d: "M15 3h6v6M9 21H3v-6M21 3l-7 7M3 21l7-7" }]],
    external: [["path", { d: "M14 4h6v6M20 4l-9 9" }], ["path", { d: "M18 13v6a1 1 0 0 1-1 1H5a1 1 0 0 1-1-1V7a1 1 0 0 1 1-1h6" }]],
    eye: [["path", { d: "M2.5 12s3.5-6 9.5-6 9.5 6 9.5 6-3.5 6-9.5 6S2.5 12 2.5 12Z" }], ["circle", { cx: "12", cy: "12", r: "2.5" }]],
    eyeOff: [["path", { d: "M3 3l18 18M10.6 6.2A10 10 0 0 1 12 6c6 0 9.5 6 9.5 6a15 15 0 0 1-3 3.6M6.1 6.2C3.8 8 2.5 12 2.5 12s3.5 6 9.5 6a10 10 0 0 0 3.2-.5M9.9 9.9a3 3 0 0 0 4.2 4.2" }]],
    file: [["path", { d: "M6 3h8l4 4v14H6V3Z" }], ["path", { d: "M14 3v5h5" }]],
    fileX: [["path", { d: "M6 3h8l4 4v14H6V3ZM14 3v5h5M9 13l6 6M15 13l-6 6" }]],
    filter: [["path", { d: "M3 5h18l-7 8v6l-4 2v-8L3 5Z" }]],
    globe: [["circle", { cx: "12", cy: "12", r: "9" }], ["path", { d: "M3 12h18M12 3c2.5 2.7 3.5 5.7 3.5 9S14.5 18.3 12 21M12 3C9.5 5.7 8.5 8.7 8.5 12S9.5 18.3 12 21" }]],
    grid: [["rect", { x: "4", y: "4", width: "6", height: "6", rx: "1" }], ["rect", { x: "14", y: "4", width: "6", height: "6", rx: "1" }], ["rect", { x: "4", y: "14", width: "6", height: "6", rx: "1" }], ["rect", { x: "14", y: "14", width: "6", height: "6", rx: "1" }]],
    hash: [["path", { d: "M4 9h16M4 15h16M10 3 8 21M16 3l-2 18" }]],
    history: [["path", { d: "M4 8V4m0 0h4M4 4l3 3a8 8 0 1 1-2.2 7" }], ["path", { d: "M12 8v5l3 2" }]],
    info: [["circle", { cx: "12", cy: "12", r: "9" }], ["path", { d: "M12 11v5" }], ["circle", { cx: "12", cy: "7.8", r: ".8", fill: "currentColor", stroke: "none" }]],
    key: [["circle", { cx: "8", cy: "12", r: "4" }], ["path", { d: "M12 12h9M18 12v3M15 12v2" }]],
    layers: [["path", { d: "m12 3 9 5-9 5-9-5 9-5Z" }], ["path", { d: "m3 12.5 9 5 9-5M3 16.5l9 5 9-5" }]],
    list: [["path", { d: "M9 6h11M9 12h11M9 18h11" }], ["circle", { cx: "4.5", cy: "6", r: ".8", fill: "currentColor", stroke: "none" }], ["circle", { cx: "4.5", cy: "12", r: ".8", fill: "currentColor", stroke: "none" }], ["circle", { cx: "4.5", cy: "18", r: ".8", fill: "currentColor", stroke: "none" }]],
    loader: [["path", { d: "M20 12a8 8 0 1 1-2.3-5.7" }]],
    lock: [["rect", { x: "5", y: "10", width: "14", height: "10", rx: "2" }], ["path", { d: "M8 10V7a4 4 0 0 1 8 0v3" }]],
    login: [["path", { d: "M15 4h3a2 2 0 0 1 2 2v12a2 2 0 0 1-2 2h-3M10 8l4 4-4 4M14 12H3" }]],
    logout: [["path", { d: "M9 4H6a2 2 0 0 0-2 2v12a2 2 0 0 0 2 2h3M16 8l4 4-4 4M20 12H9" }]],
    mapPin: [["path", { d: "M12 21s-7-6.2-7-11a7 7 0 0 1 14 0c0 4.8-7 11-7 11Z" }], ["circle", { cx: "12", cy: "10", r: "2.5" }]],
    menu: [["path", { d: "M4 7h16M4 12h16M4 17h16" }]],
    network: [["rect", { x: "9", y: "3", width: "6", height: "5", rx: "1" }], ["rect", { x: "3", y: "16", width: "6", height: "5", rx: "1" }], ["rect", { x: "15", y: "16", width: "6", height: "5", rx: "1" }], ["path", { d: "M12 8v4M6 16v-4h12v4" }]],
    palette: [["path", { d: "M12 3a9 9 0 1 0 0 18h1.5a2 2 0 0 0 0-4H12a2 2 0 0 1 0-4h4a5 5 0 0 0 0-10h-4Z" }], ["circle", { cx: "7", cy: "10", r: "1", fill: "currentColor", stroke: "none" }], ["circle", { cx: "9", cy: "6.5", r: "1", fill: "currentColor", stroke: "none" }], ["circle", { cx: "14", cy: "6", r: "1", fill: "currentColor", stroke: "none" }]],
    pause: [["path", { d: "M8 5v14M16 5v14" }]],
    pin: [["path", { d: "M8 3h8M10 3v5l-3 4h10l-3-4V3M12 12v9" }]],
    play: [["path", { d: "m8 5 11 7-11 7V5Z" }]],
    plug: [["path", { d: "M9 3v5M15 3v5M6 8h12v3a6 6 0 0 1-12 0V8ZM12 17v4" }]],
    plus: [["path", { d: "M12 5v14M5 12h14" }]],
    refresh: [["path", { d: "M20 7v5h-5M4 17v-5h5" }], ["path", { d: "M18.5 9A7 7 0 0 0 6.2 6.2L4 8M5.5 15A7 7 0 0 0 17.8 17.8L20 16" }]],
    route: [["circle", { cx: "6", cy: "6", r: "2" }], ["circle", { cx: "18", cy: "18", r: "2" }], ["path", { d: "M8 6h4a4 4 0 0 1 4 4v0a4 4 0 0 1-4 4H8a2 2 0 0 0-2 2v0" }]],
    save: [["path", { d: "M5 4h12l2 2v14H5V4Z" }], ["path", { d: "M8 4v6h8V4M8 20v-6h8v6" }]],
    search: [["circle", { cx: "10.5", cy: "10.5", r: "6.5" }], ["path", { d: "m15.5 15.5 5 5" }]],
    settings: [["path", { d: "M18.9 9.9L21.3 10.3L21.3 13.7L18.9 14.1L18.4 15.4L19.8 17.4L17.4 19.8L15.4 18.4L14.1 18.9L13.7 21.3L10.3 21.3L9.9 18.9L8.6 18.4L6.6 19.8L4.2 17.4L5.6 15.4L5.1 14.1L2.7 13.7L2.7 10.3L5.1 9.9L5.6 8.6L4.2 6.6L6.6 4.2L8.6 5.6L9.9 5.1L10.3 2.7L13.7 2.7L14.1 5.1L15.4 5.6L17.4 4.2L19.8 6.6L18.4 8.6Z" }], ["circle", { cx: "12", cy: "12", r: "3" }]],
    shield: [["path", { d: "M12 3 20 6v6c0 5-3.3 8-8 9-4.7-1-8-4-8-9V6l8-3Z" }], ["path", { d: "m8.5 12 2.2 2.2 4.8-5" }]],
    sliders: [["path", { d: "M4 7h6M14 7h6M4 17h10M18 17h2M10 4v6M14 14v6" }]],
    sortDown: [["path", { d: "M8 5v14M5 16l3 3 3-3M14 8h5M14 12h4M14 16h3" }]],
    sortUp: [["path", { d: "M8 19V5M5 8l3-3 3 3M14 8h3M14 12h4M14 16h5" }]],
    transfer: [["path", { d: "M4 8h15m0 0-4-4m4 4-4 4M20 16H5m0 0 4-4m-4 4 4 4" }]],
    trash: [["path", { d: "M4 7h16M9 3h6l1 4H8l1-4ZM7 7l1 14h8l1-14M10 11v6M14 11v6" }]],
    toggleOff: [["rect", { x: "3", y: "7", width: "18", height: "10", rx: "5" }], ["circle", { cx: "8", cy: "12", r: "3", fill: "currentColor", stroke: "none" }]],
    toggleOn: [["rect", { x: "3", y: "7", width: "18", height: "10", rx: "5" }], ["circle", { cx: "16", cy: "12", r: "3", fill: "currentColor", stroke: "none" }]],
    undo: [["path", { d: "M9 14 4 9l5-5M4 9h10.5a5.5 5.5 0 0 1 0 11H11" }]],
    unlock: [["rect", { x: "5", y: "10", width: "14", height: "10", rx: "2" }], ["path", { d: "M8 10V7a4 4 0 0 1 7.8-1.2" }]],
    upload: [["path", { d: "M12 16V4m0 0-4 4m4-4 4 4M4 20h16" }]],
    users: [["circle", { cx: "9", cy: "9", r: "3" }], ["path", { d: "M3 20v-2a5 5 0 0 1 10 0v2M16 8a3 3 0 0 1 0 6M16 15a5 5 0 0 1 5 5" }]],
    wand: [["path", { d: "m4 20 12-12 3 3L7 23 4 20ZM14 4l1-3 1 3 3 1-3 1-1 3-1-3-3-1 3-1ZM19 14l.7-2 .8 2 2 .8-2 .7-.8 2-.7-2-2-.7 2-.8Z" }]],
    x: [["path", { d: "M6 6l12 12M18 6 6 18" }]],
});

const UI_PANEL_ICONS = Object.freeze({
    overview: "grid", vhosts: "network", "web-server": "globe", "docker-vhosts": "box",
    redirects: "route", notfound: "fileX", streams: "transfer", "acl-profiles": "shield",
    tls: "certificate", traffic: "activity", cache: "database", transform: "wand", settings: "settings",
    "metrics-history": "history",
});
const UI_SETTINGS_TAB_ICONS = Object.freeze({
    appearance: "palette", listeners: "plug", connections: "globe", "docker-agents": "box",
    policies: "shield", cache: "database", transform: "wand", forwarding: "route", pages: "file",
    logging: "list", geoip: "mapPin", prometheus: "activity", alerts: "alert", administration: "users",
    "system-info": "cpu", "certificate-api": "key", "tls-policy": "lock", "manual-config": "code", security: "shield",
});
const UI_VHOST_TAB_ICONS = Object.freeze({
    details: "sliders", backends: "network", health: "activity", locations: "route", auth: "key", ssl: "lock",
    cache: "database", compression: "archive", transform: "wand", security: "shield", pages: "file", advanced: "code",
});
const UI_TRANSLATED_ICON_KEYS = Object.freeze([
    ["trash", ["remove", "delete", "draftDiscard", "cacheRemoveBan", "cachePurgeUrl", "certificateApiRevoke", "certificateApiRevokeAll", "apiTokenRevoke", "revokeAll"]],
    ["x", ["close", "cancelAction", "overviewLayoutInlineCancel"]],
    ["save", ["certAssignApply", "saveCertificate", "savePassword", "dashboardPresetsSave", "overviewLayoutInlineSave"]],
    ["check", ["apply", "applyFilters", "savePolicy", "continueAction", "dockerApplyService"]],
    ["plus", ["addCertificate", "vhNew", "webServiceNew", "redirectNew", "notfoundNew", "streamNew", "aclProfileNew", "phpProfileAdd", "redirectAddRule", "streamAddListener", "aclProfileAddIpException", "apiTokenCreate"]],
    ["refresh", ["refresh", "refreshNow", "reload", "reloadAudit", "reloadCertificates", "tunnelsReload", "dockerRefresh", "cacheRefresh", "sessionRetry"]],
    ["undo", ["configHistoryRestoreAction", "dashboardPresetsFactory", "draftRestore"]],
    ["eyeOff", ["hideMetric", "overviewLayoutEditorHide"]],
    ["edit", ["edit", "certificateApiEdit"]],
    ["key", ["certificateApiRegenerate"]],
    ["download", ["export"]],
    ["upload", ["acmeImport", "aclProfileImportRules"]],
    ["eye", ["certificateReadNames", "dockerShowHidden", "overviewLayoutEditorShow"]],
    ["settings", ["settings", "vhManage", "dockerAgentsSettings"]],
    ["book", ["webServiceHtaccessDocs", "webServicePhpDocsButton"]],
    ["pause", ["logPause"]],
    ["pin", ["logPin"]],
    ["history", ["configHistory"]],
    ["chevronLeft", ["previous"]],
    ["chevronRight", ["next"]],
]);

function uiIconSvg(name) {
    const definition = UI_ICON_SHAPES[name] || UI_ICON_SHAPES.command;
    const svg = document.createElementNS(UI_ICON_NS, "svg");
    svg.classList.add("ui-icon"); svg.dataset.uiIcon = name; svg.setAttribute("viewBox", "0 0 24 24");
    svg.setAttribute("aria-hidden", "true"); svg.setAttribute("focusable", "false");
    svg.setAttribute("fill", "none"); svg.setAttribute("stroke", "currentColor"); svg.setAttribute("stroke-width", "1.8");
    svg.setAttribute("stroke-linecap", "round"); svg.setAttribute("stroke-linejoin", "round");
    for (const [tag, attrs] of definition) {
        const node = document.createElementNS(UI_ICON_NS, tag);
        for (const [key, value] of Object.entries(attrs)) node.setAttribute(key, value);
        svg.append(node);
    }
    return svg;
}
function uiIconStrings(target) {
    return [target.textContent, target.getAttribute("aria-label"), target.title].filter(Boolean).map(value => String(value).trim().toLocaleLowerCase());
}
function uiIconMatchesTranslation(target, keys) {
    if (typeof t !== "function") return false;
    const strings = uiIconStrings(target); if (!strings.length) return false;
    for (const key of keys) {
        const raw = String(t(key) || "").trim(), translated = raw.toLocaleLowerCase();
        if (!translated || raw === key) continue;
        if (strings.some(value => value === translated || value.startsWith(`${translated} `) || value.startsWith(`${translated}:`))) return true;
    }
    return false;
}

const UI_ID_ICONS = Object.freeze({
    "about-open": "info", "login-submit": "login",
    "overview-layout-unlock": "unlock", "overview-inline-save": "lock", "overview-inline-compact": "grid",
    "overview-layout-open": "layers", "overview-layout-open-settings": "layers",
    "overview-presets-close": "x", "overview-presets-save": "save", "overview-presets-factory": "undo",
    "docker-settings-open": "settings", "settings-file-logs-open": "list",
    "log-format-open": "sliders", "file-log-tab-counts": "hash", "refresh-reset": "undo",
    "acme-submit": "certificate", "geoip-update-now": "download",
    "cache-panel-cleanup": "eraser", "cache-invalidation-open": "ban", "cache-bans-open": "ban",
    "prom-token-generate": "key", "certificate-api-save": "key", "revoke-sessions": "logout",
    "acl-profile-reset": "eraser", "reset-certificate": "eraser",
    "config-history-compare-open": "compare", "logs-load-history": "history",
});
const UI_I18N_ICONS = Object.freeze({
    apply: "check", fileLogsCountRepeats: "hash", cacheRunInvalidation: "play",
    previous: "chevronLeft", next: "chevronRight", cachePrevious: "chevronLeft", cacheNext: "chevronRight",
    renewalEnable: "toggleOn", renewalDisable: "toggleOff", tunnelKill: "ban", certAssignVhosts: "network",
});

const UI_GLYPH_LABEL = /^[×✕−+←→↑↓⠿★☆]$/;
function uiIconForTarget(target) {
    const manual = target.dataset.uiIconName;
    if (manual === "none") return null;
    if (manual && UI_ICON_SHAPES[manual]) return manual;
    if (target.matches(".chart-style-choice")) return null;
    if (target.matches(".overview-inline-grip, .overview-inline-narrow, .overview-inline-widen, .overview-inline-up, .overview-inline-down, .overview-inline-hide, .overview-inline-bars, .overview-layout-narrow, .overview-layout-widen, .overview-layout-up, .overview-layout-down, .overview-layout-hide")) return null;
    if (target.matches("#tunnels-open, .vhost-backend-protocol-badge, .config-history-day, .draft-dock-toggle, .mobile-menu-toggle, .sidebar-collapse")) return null;
    if (target.matches(".page-editor-summary, .settings-flow-step, .security-summary-tile, .settings-flow-example-tabs button")) return null;
    if (UI_GLYPH_LABEL.test(String(target.textContent || "").trim())) return null;
    if (UI_ID_ICONS[target.id]) return UI_ID_ICONS[target.id];
    if (target.matches("#web-service-preset-apply, [data-cache-memory-preset], [data-cache-cold-preset], [data-transform-preset]")) return "wand";
    if (target.matches("#logs-pause")) return uiIconMatchesTranslation(target, ["logResume"]) ? "play" : "pause";
    if (target.matches("#docker-metrics-toggle-all, #dashboard-widget-expand")) return target.getAttribute("aria-expanded") === "true" ? "collapse" : "expand";
    if (target.matches(".docker-open-logs")) return "list";
    if (target.matches(".docker-view-toggle")) return uiIconMatchesTranslation(target, ["dockerUnhideVhost"]) ? "eye" : "eyeOff";
    if (target.matches(".vhost-quick-toggle.is-enable")) return "toggleOn";
    if (target.matches(".vhost-quick-toggle.is-disable")) return "toggleOff";
    if (target.matches(".listener-h2-settings-link, .listener-h3-settings-link")) return "settings";
    if (target.dataset.panel && UI_PANEL_ICONS[target.dataset.panel]) return UI_PANEL_ICONS[target.dataset.panel];
    if (target.dataset.settingsTab && UI_SETTINGS_TAB_ICONS[target.dataset.settingsTab]) return UI_SETTINGS_TAB_ICONS[target.dataset.settingsTab];
    if (target.dataset.tab && UI_VHOST_TAB_ICONS[target.dataset.tab]) return UI_VHOST_TAB_ICONS[target.dataset.tab];
    if (target.dataset.certificateTab) return ({ installed: "certificate", renewal: "refresh", generate: "plus" })[target.dataset.certificateTab] || "certificate";
    if (target.dataset.trafficTab) return ({ overview: "grid", clients: "users", requests: "list", delivery: "activity" })[target.dataset.trafficTab] || "activity";
    if (target.dataset.httpSettingsTab) return "network";
    if (target.dataset.policySettingsTab) return target.dataset.policySettingsTab === "headers" || target.dataset.policySettingsTab === "response" ? "list" : "shield";
    if (target.dataset.cacheSettingsTab) return ({ general: "database", resilience: "shield", cold: "archive", diagnostics: "activity" })[target.dataset.cacheSettingsTab] || "database";
    if (target.dataset.loggingSettingsTab) return ({ outputs: "list", format: "code", errors: "alert" })[target.dataset.loggingSettingsTab] || "list";
    if (target.dataset.dashboardWidgetAction === "toggle") return target.classList.contains("is-hidden") ? "eyeOff" : "eye";
    if (target.dataset.dashboardWidgetAction === "up") return "chevronLeft";
    if (target.dataset.dashboardWidgetAction === "down") return "chevronRight";
    const i18nKey = target.dataset.i18n || target.dataset.action || target.dataset.presetAction || "";
    if (UI_I18N_ICONS[i18nKey]) return UI_I18N_ICONS[i18nKey];
    for (const [key, icon] of Object.entries(UI_I18N_ICONS)) if (uiIconMatchesTranslation(target, [key]) && !["previous", "next", "apply"].includes(key)) return icon;

    const signature = [target.id, target.dataset.i18n, target.dataset.i18nAria, target.dataset.action, target.className]
        .filter(Boolean).join(" ").toLocaleLowerCase();
    const aria = String(target.getAttribute("aria-label") || "").toLocaleLowerCase();
    if (/mobile-menu|menu-toggle/.test(signature)) return "menu";
    if (/is-saving|saving/.test(signature)) return "loader";
    if (/sort-direction|sort-button/.test(signature)) return /descending|desc/.test(aria) ? "sortDown" : "sortUp";
    if (/scroll-prev|move-earlier|layout-up|-prev\b/.test(signature)) return "chevronLeft";
    if (/scroll-next|move-later|layout-down|-next\b/.test(signature)) return "chevronRight";

    if (/close|cancel/.test(signature)) return "x";
    if (/sign-in|login/.test(signature)) return "login";
    if (/logout|sign-out/.test(signature)) return "logout";
    if (/unlock/.test(signature)) return "unlock";
    if (/collapse|narrow/.test(signature)) return "collapse";
    if (/expand|widen/.test(signature)) return "expand";
    if (/compare|diff/.test(signature)) return "compare";
    if (/health/.test(signature) && !/certificate/.test(signature)) return "activity";
    if (/copy/.test(signature)) return "copy";
    if (/export|download/.test(signature)) return "download";
    if (/import|upload/.test(signature)) return "upload";
    if (/search|find/.test(signature)) return "search";
    if (/filter/.test(signature)) return "filter";
    if (/inspect|preview|read-names|readnames|show-hidden|visibility|view-toggle/.test(signature)) return "eye";
    if (/restore|factory/.test(signature)) return "undo";
    if (/(^|[^p])reset/.test(signature)) return "undo";
    if (/refresh|reload|retry|renew|update-now|updatenow/.test(signature)) return "refresh";
    if (/history|revision/.test(signature)) return "history";
    if (/revoke|remove|delete|discard|purge|kill/.test(signature)) return "trash";
    if (/preset/.test(signature)) return "layers";
    if (/new|add|create|generate|issue/.test(signature)) return "plus";
    if (/save/.test(signature)) return "save";
    if (/apply|submit|continue/.test(signature)) return "check";
    if (/edit/.test(signature)) return "edit";
    if (/pause/.test(signature)) return "pause";
    if (/logs-pin|logpin|(^|[\s-])pin($|[\s-])|(^|[\s-])dock($|[\s-])/.test(signature)) return "pin";
    if (/start|run-operation|cleanup-start/.test(signature)) return "play";
    if (/(^|[\s-])lock($|[\s-])/.test(signature)) return "lock";
    if (/certificate-api|api-token|token|secret|key/.test(signature)) return "key";
    if (/certificate|acme|tls/.test(signature)) return "certificate";
    if (/security|acl|policy|audit/.test(signature)) return "shield";
    if (/settings|manage|configuration/.test(signature)) return "settings";
    if (/docker/.test(signature)) return "box";
    if (/vhost|backend|stream|tunnel|listener/.test(signature)) return "network";
    if (/redirect|forward/.test(signature)) return "route";
    if (/notfound|404/.test(signature)) return "fileX";
    if (/cache|cold/.test(signature)) return "database";
    if (/transform|minif/.test(signature)) return "wand";
    if (/traffic|metric|prometheus/.test(signature)) return "activity";
    if (/log/.test(signature)) return "list";
    if (/docs|help|documentation/.test(signature)) return "book";
    if (/php|json|advanced|code/.test(signature)) return "code";
    if (/layout|dashboard|overview/.test(signature)) return "grid";
    if (/about|info/.test(signature)) return "info";
    if (target.matches("a[href]")) return target.href?.startsWith(location.origin) ? "file" : "external";
    for (const [icon, keys] of UI_TRANSLATED_ICON_KEYS) if (uiIconMatchesTranslation(target, keys)) return icon;
    if (aria && typeof t === "function") {
        if (aria.startsWith(String(t("remove")).toLocaleLowerCase())) return "trash";
        if (aria.startsWith(String(t("copyValue")).toLocaleLowerCase())) return "copy";
        if (aria === String(t("dashboardWidgetsMoveEarlier")).toLocaleLowerCase()) return "chevronLeft";
        if (aria === String(t("dashboardWidgetsMoveLater")).toLocaleLowerCase()) return "chevronRight";
    }
    return "command";
}
// Disclosure headings use their own chevron; only actionable controls get SVG icons.
const UI_ICON_TARGET_SELECTOR = "button, a.primary, a.outline, a.quiet, #logs-menu > summary";
function uiIconTargetIsEligible(target) {
    return target instanceof Element && target.matches(UI_ICON_TARGET_SELECTOR);
}
function uiDecorateIconTarget(target) {
    if (!uiIconTargetIsEligible(target)) return;
    const existing = target.querySelector(":scope > svg.ui-icon");
    if (document.documentElement.dataset.interfaceIcons !== "true") { existing?.remove(); return; }
    const name = uiIconForTarget(target);
    if (!name) { existing?.remove(); return; }
    if (existing?.dataset.uiIcon === name) return;
    existing?.remove(); target.prepend(uiIconSvg(name));
}
function refreshUiIcons(root = document) {
    if (root instanceof Element && uiIconTargetIsEligible(root)) uiDecorateIconTarget(root);
    root.querySelectorAll?.(UI_ICON_TARGET_SELECTOR).forEach(uiDecorateIconTarget);
}
let uiIconObserverActive = false;
function setUiIconsEnabled(value) {
    const enabled = value === true;
    document.documentElement.dataset.interfaceIcons = String(enabled);
    if (enabled) {
        if (!uiIconObserverActive) {
            uiIconObserver.observe(document.documentElement, { subtree: true, childList: true, attributes: true, attributeFilter: ["class", "aria-label", "aria-expanded", "aria-pressed", "data-i18n", "data-action"] });
            uiIconObserverActive = true;
        }
        refreshUiIcons();
    } else {
        if (uiIconObserverActive) { uiIconObserver.disconnect(); uiIconObserverActive = false; }
        document.querySelectorAll("svg.ui-icon").forEach(node => node.remove());
    }
    const input = $("ui-interface-icons"); if (input) input.checked = enabled;
    return enabled;
}
const uiIconObserver = new MutationObserver(records => {
    if (document.documentElement.dataset.interfaceIcons !== "true") return;
    const targets = new Set();
    for (const record of records) {
        const element = record.target instanceof Element ? record.target : record.target.parentElement;
        const action = element?.closest?.(UI_ICON_TARGET_SELECTOR); if (action) targets.add(action);
        for (const node of record.addedNodes) {
            if (!(node instanceof Element)) continue;
            if (uiIconTargetIsEligible(node)) targets.add(node);
            node.querySelectorAll?.(UI_ICON_TARGET_SELECTOR).forEach(item => targets.add(item));
        }
    }
    targets.forEach(uiDecorateIconTarget);
});
window.rustProxyIcons = { refresh: refreshUiIcons, setEnabled: setUiIconsEnabled, iconFor: uiIconForTarget };

(() => {
    const MARGIN = 8;
    const visibleArea = node => {
        const root = document.documentElement;
        const area = { left: 0, top: 0, right: root.clientWidth, bottom: root.clientHeight };
        for (let parent = node.parentElement; parent && parent !== document.body; parent = parent.parentElement) {
            const style = getComputedStyle(parent);
            if (style.overflowX === "visible" && style.overflowY === "visible") continue;
            const rect = parent.getBoundingClientRect();
            area.left = Math.max(area.left, rect.left); area.right = Math.min(area.right, rect.right);
            area.top = Math.max(area.top, rect.top); area.bottom = Math.min(area.bottom, rect.bottom);
        }
        return area;
    };
    const reset = details => { details.style.removeProperty("--rp-info-shift-x"); details.classList.remove("is-above"); };
    const place = details => {
        const popover = details.querySelector(":scope > .metric-info-popover"), summary = details.querySelector(":scope > summary");
        if (!popover || !summary) return;
        reset(details);
        const zoom = Number.parseFloat(getComputedStyle(document.body).zoom) || 1, area = visibleArea(details), rect = popover.getBoundingClientRect();
        let shift = 0;
        if (rect.right > area.right - MARGIN) shift = area.right - MARGIN - rect.right;
        if (rect.left + shift < area.left + MARGIN) shift = area.left + MARGIN - rect.left;
        if (Math.abs(shift) >= 1) details.style.setProperty("--rp-info-shift-x", `${Math.round(shift / zoom)}px`);
        const anchor = summary.getBoundingClientRect(), viewportBottom = document.documentElement.clientHeight;
        if (rect.bottom > Math.min(area.bottom, viewportBottom) - MARGIN && anchor.top - rect.height - MARGIN > Math.max(area.top, 0)) details.classList.add("is-above");
    };
    const openInfo = () => document.querySelectorAll("details.metric-info[open]");
    document.addEventListener("toggle", event => {
        const details = event.target;
        if (!(details instanceof HTMLDetailsElement) || !details.classList.contains("metric-info")) return;
        if (!details.open) { reset(details); return; }
        openInfo().forEach(other => { if (other !== details && !other.contains(details)) other.open = false; });
        place(details);
    }, true);
    document.addEventListener("pointerdown", event => {
        openInfo().forEach(details => { if (!details.contains(event.target)) details.open = false; });
    }, true);
    document.addEventListener("keydown", event => {
        if (event.key !== "Escape") return;
        const open = [...openInfo()]; if (!open.length) return;
        event.preventDefault(); event.stopPropagation();
        for (const details of open) { const focused = details.contains(document.activeElement); details.open = false; if (focused) details.querySelector(":scope > summary")?.focus(); }
    }, true);
    window.addEventListener("resize", () => openInfo().forEach(place));
})();
