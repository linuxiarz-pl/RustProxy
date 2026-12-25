let cacheRulesEditor = null, cacheRulesRendered = "";
let globalPolicyEditor = null, globalPolicyRendered = "";
let loggingFormatDrafts = { shared: { fields: "{}", static_fields: "{}" }, file: null, logstash: null, loki: null };
let loggingFormatActiveScope = "shared";
function renderSettings() {
    if (!envelope) return; const config = envelope.config; window.rustProxySettings?.render();
    const localMetrics = config.local_metrics || {};
    window.rustProxyOverviewSamples?.configure?.(localMetrics);
    window.rustProxyLocalHistory?.configure?.(localMetrics);
    window.rustProxyLocalPanelHistory?.sync?.();
    window.rustProxyMetricsHistory?.sync?.();
    if (!settingsDirty.has("local-metrics-form")) {
        $("local-metrics-enabled").checked = localMetrics.enabled === true;
        setLocalMetricsRetention(localMetrics.retention_hours ?? 24);
        $("local-metrics-sampling").value = String(localMetrics.sampling_interval_seconds ?? 5);
        $("local-metrics-fixed-step").checked = localMetrics.downsampling === "manual";
        $("local-metrics-step").value = String(localMetrics.manual_step_seconds ?? 60);
        const detail = ["low", "standard", "high"].includes(localMetrics.detail) ? localMetrics.detail : "standard";
        for (const radio of document.querySelectorAll('input[name="local-metrics-detail"]')) radio.checked = radio.value === detail;
        for (const key of ["vhosts", "backends", "web", "docker", "cache_domains"]) $(`local-metrics-entity-${key}`).checked = localMetrics.entities?.[key] === true;
    }
    syncLocalMetricsMode();
    const badge = $("local-metrics-runtime-badge");
    badge.dataset.state = localMetrics.enabled ? "on" : "off";
    badge.dataset.i18n = localMetrics.enabled ? "localMetricsStateOn" : "localMetricsStateOff";
    badge.textContent = t(badge.dataset.i18n);
    $("local-metrics-storage-status").textContent = t(localMetrics.enabled ? "localMetricsRunning" : "localMetricsStopped");
    window.rustProxyLocalMetricsStorage?.forecast?.();
    if (!settingsDirty.has("listeners-form")) window.rustProxyIntegrations?.renderListeners();
    if (!settingsDirty.has("http2-form")) window.rustProxyIntegrations?.renderHttp2Settings();
    if (!settingsDirty.has("http3-form")) window.rustProxyIntegrations?.renderHttp3Settings();
    if (!settingsDirty.has("response-form")) {
        const server = config.server_header || {}, compression = config.compression || {}, diagnostics = config.diagnostic_headers || {};
        $("expose-request-id").checked = !!diagnostics.request_id;
        $("server-mode").value = server.mode || "hide"; $("server-value").value = server.value || "RustProxy";
        for (const name of ["gzip", "br", "zstd", "deflate"]) $(`compress-${name}`).checked = !!compression[name];
        $("compress-min").value = compression.min_bytes ?? 1024; syncServerMode();
    }
    if (!settingsDirty.has("cache-form")) {
        const rulesJson = JSON.stringify(config.cache?.rules || []);
        if (window.rustProxyCacheRules && (!cacheRulesEditor || rulesJson !== cacheRulesRendered)) {
            cacheRulesEditor = window.rustProxyCacheRules.create({ scope: "global", rules: config.cache?.rules || [] });
            cacheRulesRendered = rulesJson;
            $("cache-rules-root")?.replaceChildren(cacheRulesEditor.node);
        }
        const c = config.cache || {}; $("cache-enabled").checked = !!c.enabled; $("cache-varnish-compatible").checked = c.varnish_compatible !== false; $("cache-varnish-grace").value = c.varnish_grace_seconds ?? 60; $("cache-memory").value = (c.max_bytes ?? 268435456) / 1048576;
        $("cache-transient-memory").value = (c.transient_max_bytes ?? 67108864) / 1048576;
        $("cache-object").value = (c.max_object_bytes ?? 16777216) / 1024; $("cache-entries").value = c.max_entries ?? 4096;
        $("cache-eviction-limit").value = c.hot_eviction_max_objects ?? 64;
        $("cache-auto-trim-enabled").checked = c.hot_auto_trim_enabled !== false;
        $("cache-auto-trim-after").value = c.hot_auto_trim_after_seconds ?? 300;
        $("cache-auto-trim-target").value = c.hot_auto_trim_target_percent ?? 80;
        $("cache-cold-enabled").checked = !!c.cold_enabled; $("cache-cold-path").value = c.cold_path || "cache/cold"; attachColdPathField();
        $("cache-cold-bytes").value = (c.cold_max_bytes ?? 4294967296) / 1048576; $("cache-cold-entries").value = c.cold_max_entries ?? 50000; $("cache-cold-after").value = c.cold_after_seconds ?? 300;
        $("cache-cold-queue-bytes").value = (c.cold_queue_max_bytes ?? 33554432) / 1048576;
        $("cache-cold-gc-interval").value = c.cold_gc_interval_seconds ?? 60; $("cache-cold-gc-max-delete").value = c.cold_gc_max_delete ?? 256;
        $("cache-cold-on-idle").checked = c.cold_on_idle !== false; $("cache-cold-on-age").checked = c.cold_on_age === true; $("cache-cold-on-lru").checked = c.cold_on_lru !== false; $("cache-cold-on-shutdown").checked = c.cold_on_shutdown !== false; $("cache-cold-max-hot").value = c.cold_max_hot_seconds ?? 3600;
        $("cache-ttl").value = c.max_ttl_seconds ?? 86400; $("cache-default-ttl").value = c.default_ttl_seconds ?? 0;
        $("cache-collapse-enabled").checked = c.collapse_enabled !== false; $("cache-collapse-timeout").value = c.collapse_wait_timeout_ms ?? 1500; $("cache-collapse-fallback").value = c.collapse_timeout_fallback || "origin"; $("cache-store-compression").value = c.store_compression || "off"; $("cache-store-compression-level").value = c.store_compression_level ?? 0;
        $("cache-sie-timeout").checked = c.stale_if_error_timeout !== false; $("cache-sie-connection").checked = c.stale_if_error_connection !== false; $("cache-sie-dns").checked = c.stale_if_error_dns !== false; $("cache-sie-tls").checked = c.stale_if_error_tls !== false; $("cache-sie-statuses").value = (c.stale_if_error_statuses || [500, 502, 503, 504]).join(", "); $("cache-cacheable-statuses").value = (c.cacheable_statuses || [200]).join(", "); window.rustProxyStatusPicker?.mount($("cache-cacheable-statuses"));
        $("cache-proactive-enabled").checked = c.proactive_refresh_enabled === true; $("cache-proactive-before").value = c.proactive_refresh_before_expiry_seconds ?? 15; $("cache-proactive-percent").value = c.proactive_refresh_percent ?? 10; $("cache-proactive-inflight").value = c.proactive_refresh_max_inflight ?? 4;
        $("cache-query").checked = !!c.bypass_query; $("cache-prefixes").value = (c.bypass_prefixes || []).join("\n");
        $("cache-http-invalidation-cidrs").value = (c.http_invalidation_allowed_cidrs || []).join("\n");
        $("cache-invalidation-concurrency").value = c.invalidation_concurrency ?? 8; $("cache-invalidation-queue-max").value = c.invalidation_queue_max ?? 64; $("cache-invalidation-queue-timeout").value = c.invalidation_queue_timeout_ms ?? 5000;
        $("cache-static-cookie").checked = c.static_ignore_cookies !== false; $("cache-static-vary-cookie").checked = c.static_ignore_vary_cookie !== false; $("cache-static-extensions").value = (c.static_extensions || []).join("\n");
        $("cache-status-header").checked = !!c.expose_status; $("cache-hits-header").checked = !!c.expose_hits; $("cache-rfc-header").checked = !!c.expose_cache_status; $("cache-resident-age-header").checked = !!c.expose_resident_age; $("cache-only-hits").checked = !!c.expose_only_hits; $("cache-detailed-status").checked = !!c.expose_detailed_status;
        const viaHeader = c.via_header === undefined ? "RustProxy" : c.via_header;
        $("cache-via-enabled").checked = viaHeader !== null; $("cache-via-value").value = viaHeader || "RustProxy"; syncCacheVia();
        setCacheMemoryPresetSelection(CACHE_MEMORY_PRESETS.includes(c.memory_preset) ? c.memory_preset : null);
        setCacheColdPresetSelection(CACHE_COLD_PRESETS.includes(c.cold_preset) ? c.cold_preset : null);
        syncColdCachePolicy();
        syncAdvancedCachePolicy();
        updateCacheMemorySizing();
    }
    if (!settingsDirty.has("transform-form")) {
        const tr = config.transform || {};
        setTransformPresetSelection(["conservative", "recommended", "performance", "uber"].includes(tr.preset) ? tr.preset : null);
        $("transform-enabled").checked = !!tr.enabled;
        $("transform-javascript").checked = tr.javascript !== false;
        $("transform-css").checked = tr.css !== false;
        $("transform-html").checked = !!tr.html;
        $("transform-svg").checked = !!tr.svg;
        $("transform-json").checked = !!tr.json;
        $("transform-extensions").value = (tr.extensions || ["js", "mjs", "cjs", "css", "html", "htm", "svg", "json"]).join("\n");
        $("transform-max-body").value = (tr.max_body_bytes ?? 2097152) / 1024;
        $("transform-memory-budget").value = (tr.memory_budget_bytes ?? 134217728) / 1048576;
        $("transform-max-inflight").value = tr.max_inflight ?? 32;
        updateTransformResourceSizing();
    }
    if (!settingsDirty.has("logging-form")) {
        const l = config.logging || {}, file = l.file || {}, logstash = l.logstash || {}, loki = l.loki || {}, format = l.format || {};
        $("log-capture-user-agent").checked = l.capture_user_agent !== false;
        $("log-capture-country").checked = l.capture_country === true;
        $("log-server-id").value = l.server_id || "";
        $("log-file-enabled").checked = !!file.enabled; $("log-file-per-vhost").checked = !!file.per_vhost; $("log-file-path").value = file.path || "/var/log/rustproxy/access.jsonl"; $("log-file-directory").value = file.directory || "/var/log/rustproxy/vhosts"; syncLoggingFileMode();
        $("log-logstash-enabled").checked = !!logstash.enabled; $("log-logstash-address").value = logstash.address || "127.0.0.1:5044";
        $("log-loki-enabled").checked = !!loki.enabled; $("log-loki-url").value = loki.url || "http://127.0.0.1:3100/loki/api/v1/push"; $("log-loki-token").value = loki.bearer_token_env || ""; $("log-loki-tenant").value = loki.tenant_id || "";
        $("log-loki-labels").value = JSON.stringify(loki.labels || { job: "rustproxy" }, null, 2);
        resetLoggingFormatDrafts({ shared: format, file: file.format, logstash: logstash.format, loki: loki.format });
    }
    if (!settingsDirty.has("error-log-form")) {
        const errorLog = config.error_log || {};
        $("error-log-enabled").checked = !!errorLog.enabled;
        $("error-log-path").value = errorLog.path || "/var/log/rustproxy/error.log";
        $("error-log-format").value = ["JSON", "RAW"].includes(errorLog.format) ? errorLog.format : "JSON";
        syncErrorLogMode();
    }
    if (!settingsDirty.has("backend-log-form")) {
        const backendLog = config.backend_log || {};
        $("backend-log-enabled").checked = !!backendLog.enabled;
        $("backend-log-path").value = backendLog.path || "/var/log/rustproxy/backends.log";
        $("backend-log-format").value = ["JSON", "RAW"].includes(backendLog.format) ? backendLog.format : "JSON";
        $("backend-log-http-5xx").checked = backendLog.http_5xx !== false;
        $("backend-log-active-probes").checked = !!backendLog.active_probe_failures;
        syncBackendLogMode();
    }
    const sink = latestStatus?.logging?.sinks, errorSink = latestStatus?.logging?.error_file, backendSink = latestStatus?.logging?.backend_file;
    $("backend-log-status").textContent = backendSink ? `${t("loggingQueue")}: ${fmt(backendSink.queue_dropped)} ${t("loggingDropped")} / ${fmt(backendSink.written)} ${t("loggingSent")} / ${fmt(backendSink.errors)} ${t("errors")} / ${t("loggingCapacity")}: ${fmt(backendSink.queue_capacity)}` : "";
    $("logging-status").textContent = sink ? `${t("loggingFileLogstash")}: ${fmt(sink.queue_dropped)} ${t("loggingDropped")} / ${fmt(sink.sent)} ${t("loggingSent")} / ${fmt(sink.errors)} ${t("errors")} / ${t("loggingCapacity")}: ${fmt(sink.queue_capacity)}` : "";
    $("logging-loki-status").textContent = sink && sink.loki_sent !== undefined
        ? `${t("loggingLokiQueue")}: ${fmt(sink.loki_queue_dropped)} ${t("loggingDropped")} / ${fmt(sink.loki_sent)} ${t("loggingSent")} / ${fmt(sink.loki_errors)} ${t("errors")}${sink.loki_last_error ? ` / ${t("loggingLastError")}: ${sink.loki_last_error}` : ""}`
        : "";
    $("error-log-status").textContent = errorSink ? `${t("loggingQueue")}: ${fmt(errorSink.queue_dropped)} ${t("loggingDropped")} / ${fmt(errorSink.written)} ${t("loggingSent")} / ${fmt(errorSink.errors)} ${t("errors")} / ${t("loggingCapacity")}: ${fmt(errorSink.queue_capacity)}` : "";
    if (!settingsDirty.has("forwarding-form")) { $("trusted-proxies").value = (config.forwarding?.trusted_proxies || []).join("\n"); $("trusted-proto").checked = !!config.forwarding?.trust_forwarded_proto; $("proxy-protocol-trusted").value = (config.proxy_protocol?.trusted || []).join("\n"); }
    if (!settingsDirty.has("headers-form")) { for (const direction of ["request", "response"]) renderHeaderRules(direction, config.headers?.[direction] || []); }
    if (!settingsDirty.has("policy-form") && window.rustProxyPolicy) {
        const policyJson = JSON.stringify(config.policy || {});
        if (!globalPolicyEditor || policyJson !== globalPolicyRendered) {
            globalPolicyEditor = window.rustProxyPolicy.create({ value: config.policy || {}, scope: "global", onChange: () => setSettingsDirty("policy-form") });
            globalPolicyRendered = policyJson;
            $("global-policy-rules-root")?.replaceChildren(globalPolicyEditor.node);
        }
    }
    const global = config.global_security || {};
    if (!settingsDirty.has("global-security-form")) {
        const country = global.country_access || {}, methods = global.method_policy || {}, content = global.content_type_policy || {}, rate = global.rate_limit || {};
        const ua = global.user_agent_blocking || {}, acl = global.acl;
        $("global-country-mode").value = country.mode || "off";
        $("global-country-list").value = (country.countries || []).join("\n");
        globalCountryPicker()?.refresh();
        $("global-ua-block-enabled").checked = ua.enabled === true;
        $("global-ua-block-patterns").value = (ua.patterns || []).join("\n");
        $("global-ip-enabled").checked = !!acl;
        $("global-ip-default").value = acl?.default || "allow";
        $("global-ip-rules").value = rulesText(acl);
        $("global-method-mode").value = methods.mode || "off";
        $("global-method-list").value = (methods.methods || []).join("\n");
        globalMethodPicker()?.refresh();
        $("global-content-type-enabled").checked = content.enabled === true;
        $("global-content-type-list").value = (content.blocked || []).join("\n");
        $("global-rate-enabled").checked = rate.enabled === true;
        $("global-rate-requests").value = rate.requests ?? 120;
        $("global-rate-window").value = rate.window_seconds ?? 60;
        $("global-rate-burst").value = rate.burst ?? 30;
        syncGlobalSecurityControls();
    }
    if (!settingsDirty.has("global-security-headers-form")) {
        const headers = global.security_headers || {}, hsts = headers.hsts || {};
        $("global-hsts-enabled").checked = hsts.enabled === true;
        $("global-hsts-age").value = hsts.max_age_seconds ?? 31536000;
        $("global-hsts-sub").checked = hsts.include_subdomains === true;
        $("global-hsts-preload").checked = hsts.preload === true;
        $("global-nosniff").checked = headers.nosniff === true;
        $("global-frame").value = headers.frame_options || "preserve";
        $("global-referrer").value = headers.referrer_policy || "";
        $("global-csp").value = headers.content_security_policy || "";
        $("global-permissions").value = headers.permissions_policy || "";
        syncGlobalSecurityControls();
    }
}
function syncGlobalSecurityControls() {
    for (const [toggle, children] of [
        ["global-country-mode", ["global-country-list"]],
        ["global-ua-block-enabled", ["global-ua-block-patterns"]],
        ["global-ip-enabled", ["global-ip-default", "global-ip-rules"]],
        ["global-method-mode", ["global-method-list"]],
        ["global-content-type-enabled", ["global-content-type-list"]],
        ["global-rate-enabled", ["global-rate-requests", "global-rate-window", "global-rate-burst"]],
        ["global-hsts-enabled", ["global-hsts-age", "global-hsts-sub", "global-hsts-preload"]]
    ]) {
        const source = $(toggle);
        const enabled = source.type === "checkbox" ? source.checked : source.value !== "off";
        for (const id of children) { $(id).disabled = !enabled; const holder = $(id).closest("label, .settings-chip-field, .global-rate-fields"); if (holder && holder.contains(source) === false) holder.hidden = !enabled; }
        const section = source.closest(".global-policy-section");
        if (section) {
            section.classList.toggle("is-off", !enabled);
            const heading = section.querySelector(".global-policy-heading h3");
            let pill = heading?.querySelector(".global-policy-state");
            if (heading && !pill) { pill = el("span", "", "pill global-policy-state"); heading.append(pill); }
            if (pill) { const mode = source.type === "checkbox" ? "" : source.value; pill.textContent = !enabled ? t("globalPolicyOff") : mode === "block" ? t("globalPolicyBlockMode") : mode === "allow" ? t("globalPolicyAllowMode") : t("globalPolicyOn"); pill.className = `pill global-policy-state ${enabled ? "live" : ""}`.trim(); }
        }
    }
    globalCountryPicker();
    globalMethodPicker();
    syncGlobalPolicySummary();
}
let globalCountryPickerInstance = null, globalMethodPickerInstance = null;
function globalMethodPicker() { if (!globalMethodPickerInstance) globalMethodPickerInstance = window.rustProxyMethodPicker?.attach($("global-method-list")) || null; return globalMethodPickerInstance; }
function globalCountryPicker() { if (!globalCountryPickerInstance) globalCountryPickerInstance = window.rustProxyCountryPicker?.attach($("global-country-list")) || null; return globalCountryPickerInstance; }
function syncGlobalPolicySummary() {
    const nav = $("global-policy-summary"); if (!nav) return;
    const items = [...document.querySelectorAll("#global-security-form .global-policy-section")].map(section => {
        const title = section.querySelector(".global-policy-heading h3")?.firstChild?.textContent?.trim() || "";
        const state = section.querySelector(".global-policy-state")?.textContent || "";
        const chip = el("button", undefined, `global-policy-chip${section.classList.contains("is-off") ? "" : " is-on"}`); chip.type = "button"; chip.dataset.uiIconName = "none";
        chip.append(el("span", title), el("b", state));
        chip.addEventListener("click", () => { section.scrollIntoView({ block: "start", behavior: "smooth" }); section.querySelector("input, select, textarea, summary")?.focus?.({ preventScroll: true }); });
        return chip;
    });
    nav.replaceChildren(...items);
}
for (const id of ["global-country-mode", "global-ua-block-enabled", "global-ip-enabled", "global-method-mode", "global-content-type-enabled", "global-rate-enabled", "global-hsts-enabled"]) {
    $(id)?.addEventListener("change", syncGlobalSecurityControls);
}
for (const id of ["global-security-form", "global-security-headers-form"]) {
    for (const type of ["input", "change"]) $(id)?.addEventListener(type, () => {
        setSettingsDirty(id);
        if (id === "global-security-headers-form") window.rustProxyTlsConfigurator?.refresh();
    });
}
function effectiveCacheMemory() {
    const d = latestStatus?.system || {}, host = Number(d.memory_total_bytes), cgroup = Number(d.cgroup_memory_max_bytes);
    const candidates = [host, cgroup].filter(value => Number.isFinite(value) && value > 0);
    if (!candidates.length) return null;
    const bytes = Math.min(...candidates);
    return { bytes, cgroupLimited: Number.isFinite(cgroup) && cgroup > 0 && (!Number.isFinite(host) || cgroup < host) };
}
function cacheMemoryHeadroom() {
    const d = latestStatus?.system || {};
    const hostTotal = Number(d.memory_total_bytes), hostUsed = Number(d.memory_used_bytes);
    const cgroupMax = Number(d.cgroup_memory_max_bytes), cgroupCurrent = Number(d.cgroup_memory_current_bytes);
    const candidates = [];
    if (Number.isFinite(hostTotal) && hostTotal > 0 && Number.isFinite(hostUsed) && hostUsed >= 0) candidates.push(Math.max(0, hostTotal - hostUsed));
    if (Number.isFinite(cgroupMax) && cgroupMax > 0 && Number.isFinite(cgroupCurrent) && cgroupCurrent >= 0) candidates.push(Math.max(0, cgroupMax - cgroupCurrent));
    return candidates.length ? Math.min(...candidates) : null;
}
const CACHE_MEMORY_PRESETS = ["conservative", "recommended", "performance", "dedicated"];
const CACHE_COLD_PRESETS = ["light", "recommended", "large"];
const CACHE_MAX_ENTRIES = 262144;
const CACHE_ENTRY_OVERHEAD_KIB = 2;
const CACHE_FRAGMENTATION = .08;
function cacheMemoryReserveMiB(totalMiB) {
    return Math.min(4096, Math.max(384, totalMiB * .10));
}
function cacheUsableMiB(totalMiB) {
    return Math.max(totalMiB - cacheMemoryReserveMiB(totalMiB), totalMiB * .4);
}
function cachePresetValues(kind, bytes) {
    const totalMiB = bytes / 1048576, usable = cacheUsableMiB(totalMiB), profile = {
        conservative: { hotShare: .20, transientShare: .05, avgObjectKiB: 64, objectMiB: 8, eviction: 32 },
        recommended: { hotShare: .40, transientShare: .08, avgObjectKiB: 48, objectMiB: 16, eviction: 64 },
        performance: { hotShare: .60, transientShare: .10, avgObjectKiB: 40, objectMiB: 32, eviction: 128 },
        dedicated: { hotShare: .78, transientShare: .10, avgObjectKiB: 40, objectMiB: 64, eviction: 256 }
    }[kind] || { hotShare: .40, transientShare: .08, avgObjectKiB: 48, objectMiB: 16, eviction: 64 };
    const roundDown = value => value >= 256 ? Math.floor(value / 32) * 32 : Math.max(16, Math.floor(value / 16) * 16);
    const entriesFor = hotMiB => Math.max(1024, Math.min(CACHE_MAX_ENTRIES, Math.floor(hotMiB * 1024 / profile.avgObjectKiB / 1024) * 1024));
    const transient = Math.max(16, Math.min(2048, roundDown(usable * profile.transientShare)));
    let hot = Math.max(64, roundDown(usable * profile.hotShare));
    let entries = entriesFor(hot);
    const footprint = () => hot * (1 + CACHE_FRAGMENTATION) + transient + entries * CACHE_ENTRY_OVERHEAD_KIB / 1024;
    if (footprint() > usable) {
        hot = Math.max(64, roundDown((usable - transient - entries * CACHE_ENTRY_OVERHEAD_KIB / 1024) / (1 + CACHE_FRAGMENTATION)));
        entries = entriesFor(hot);
    }
    const queue = Math.max(8, Math.floor((transient * .5) / 8) * 8);
    const objectMiB = Math.max(1, Math.min(profile.objectMiB, Math.floor(transient / 4), Math.floor(hot / 16)));
    return { hot, transient, queue, objectKiB: objectMiB * 1024, entries, eviction: profile.eviction, avgObjectKiB: profile.avgObjectKiB, footprint: Math.round(footprint()), usable: Math.round(usable) };
}
function cacheColdPresetValues(kind, bytes, transientMiB) {
    const profile = {
        light: { diskMiB: 2048, entries: 20000, after: 600, gcInterval: 120, gcDelete: 128, queueShare: .25 },
        recommended: { diskMiB: 8192, entries: 100000, after: 300, gcInterval: 60, gcDelete: 256, queueShare: .5 },
        large: { diskMiB: 32768, entries: 400000, after: 180, gcInterval: 30, gcDelete: 1024, queueShare: .5 }
    }[kind] || null;
    if (!profile) return null;
    const ramCap = bytes ? Math.max(5000, Math.floor(bytes / 1048576 * .10 * 1024 / 1000) * 1000) : profile.entries;
    const transient = Number.isFinite(transientMiB) && transientMiB > 0 ? transientMiB : 64;
    const queue = Math.min(transient, Math.max(1, Math.floor(transient * profile.queueShare / 8) * 8 || Math.min(transient, 8)));
    return { ...profile, entries: Math.min(profile.entries, ramCap), queue };
}
function cacheMemoryPresetName(kind) {
    return kind ? t({ conservative: "cachePresetConservative", recommended: "cachePresetRecommended", performance: "cachePresetPerformance", dedicated: "cachePresetDedicated" }[kind]) : t("cachePresetCustom");
}
function cacheColdPresetName(kind) {
    return kind ? t({ light: "cacheColdPresetLight", recommended: "cachePresetRecommended", large: "cacheColdPresetLarge" }[kind]) : t("cachePresetCustom");
}
function setCacheMemoryPresetSelection(kind) {
    selectedCacheMemoryPreset = CACHE_MEMORY_PRESETS.includes(kind) ? kind : null;
    document.querySelectorAll("[data-cache-memory-preset]").forEach(button => {
        const active = button.dataset.cacheMemoryPreset === selectedCacheMemoryPreset;
        button.classList.toggle("primary", active); button.classList.toggle("outline", !active);
        button.setAttribute("aria-pressed", String(active));
    });
    const badge = $("cache-memory-preset-selected");
    if (badge) badge.textContent = `${t("cachePresetSelected")}: ${cacheMemoryPresetName(selectedCacheMemoryPreset)}`;
}
function setCacheColdPresetSelection(kind) {
    selectedCacheColdPreset = CACHE_COLD_PRESETS.includes(kind) ? kind : null;
    document.querySelectorAll("[data-cache-cold-preset]").forEach(button => {
        const active = button.dataset.cacheColdPreset === selectedCacheColdPreset;
        button.classList.toggle("primary", active); button.classList.toggle("outline", !active);
        button.setAttribute("aria-pressed", String(active));
    });
    const badge = $("cache-cold-preset-selected");
    if (badge) badge.textContent = `${t("cachePresetSelected")}: ${cacheColdPresetName(selectedCacheColdPreset)}`;
}
function updateCacheMemorySizing() {
    window.rustProxySettingsFlow?.renderCache?.();
    window.rustProxyCacheSliders?.refresh();
    const detected = effectiveCacheMemory(), badge = $("cache-memory-detected"), warning = $("cache-memory-warning");
    if (!badge || !warning) return;
    const buttons = document.querySelectorAll("[data-cache-memory-preset]");
    if (!detected) {
        badge.textContent = t("cacheMemoryNotDetected"); buttons.forEach(button => { button.disabled = true; });
        $("cache-memory-preset-summary").textContent = t("cacheMemoryPresetUnavailable"); warning.hidden = true; return;
    }
    if (detected.bytes < 256 * 1048576) {
        badge.textContent = `${detected.cgroupLimited ? t("cacheMemoryCgroup") : t("cacheMemoryDetected")}: ${fmtBytes(detected.bytes)}`;
        buttons.forEach(button => { button.disabled = true; });
        $("cache-memory-preset-summary").textContent = t("cacheMemoryPresetTooSmall");
        warning.hidden = false; warning.textContent = t("cacheMemoryPresetTooSmall"); return;
    }
    buttons.forEach(button => { button.disabled = false; });
    badge.textContent = `${detected.cgroupLimited ? t("cacheMemoryCgroup") : t("cacheMemoryDetected")}: ${fmtBytes(detected.bytes)}`;
    const summary = $("cache-memory-preset-summary"), budget = document.createElement("p"), list = document.createElement("ul");
    budget.textContent = `${t("cacheMemoryPresetBudget")} ${Math.round(cacheUsableMiB(detected.bytes / 1048576))} MiB`;
    list.replaceChildren(...CACHE_MEMORY_PRESETS.map(kind => {
        const preset = cachePresetValues(kind, detected.bytes), item = document.createElement("li"), name = document.createElement("strong");
        name.textContent = cacheMemoryPresetName(kind);
        item.append(name, ` HOT ${preset.hot} MiB · ${t("cachePresetTransientShort")} ${preset.transient} MiB · ${preset.entries.toLocaleString()} ${t("cachePresetEntriesShort")} · ${t("cachePresetObjectShort")} ${preset.objectKiB / 1024} MiB · ~${preset.footprint} MiB ${t("cachePresetTotalShort")}`);
        return item;
    }));
    summary.replaceChildren(budget, list);
    const hot = Number($("cache-memory")?.value) * 1048576, transient = Number($("cache-transient-memory")?.value) * 1048576;
    const queue = Number($("cache-cold-queue-bytes")?.value) * 1048576;
    const object = Number($("cache-object")?.value) * 1024;
    const entries = Number($("cache-entries")?.value) || 0;
    const footprint = hot * (1 + CACHE_FRAGMENTATION) + transient + entries * CACHE_ENTRY_OVERHEAD_KIB * 1024;
    const high = Number.isFinite(footprint) && footprint > cacheUsableMiB(detected.bytes / 1048576) * 1048576;
    const invalidQueue = Number.isFinite(queue) && Number.isFinite(transient) && queue > transient;
    const objectOverTransient = Number.isFinite(object) && Number.isFinite(transient) && object > transient;
    const headroom = cacheMemoryHeadroom();
    const currentCache = (Number(latestStatus?.cache?.hot_allocated_bytes ?? latestStatus?.cache?.resident_bytes) || 0) + (Number(latestStatus?.cache?.transient_bytes) || 0);
    const additionalBudget = Math.max(0, hot + transient - currentCache);
    const lowHeadroom = headroom != null && Number.isFinite(additionalBudget) && additionalBudget > headroom * .75;
    warning.hidden = !(high || invalidQueue || objectOverTransient || lowHeadroom);
    if (invalidQueue) warning.textContent = t("cacheQueueOverTransientWarning");
    else if (objectOverTransient) warning.textContent = t("cacheObjectOverTransientWarning");
    else if (lowHeadroom) warning.textContent = `${t("cacheMemoryHeadroomWarning")} ${fmtBytes(additionalBudget)} / ${fmtBytes(headroom)}.`;
    else if (high) warning.textContent = `${t("cacheMemoryHighWarning")} ~${fmtBytes(footprint)} / ${fmtBytes(detected.bytes)}.`;
}
function applyCacheMemoryPreset(kind) {
    const detected = effectiveCacheMemory(); if (!detected || detected.bytes < 256 * 1048576) return;
    const preset = cachePresetValues(kind, detected.bytes);
    $("cache-memory").value = preset.hot; $("cache-transient-memory").value = preset.transient;
    $("cache-object").value = preset.objectKiB; $("cache-entries").value = preset.entries;
    $("cache-eviction-limit").value = preset.eviction; $("cache-cold-queue-bytes").value = preset.queue;
    setCacheMemoryPresetSelection(kind);
    setSettingsDirty("cache-form"); updateCacheMemorySizing();
}
function attachColdPathField() {
    window.rustProxyAutoId?.attach($("cache-cold-path"), { suggest: () => "cache/cold", resettable: true, keys: { badge: "coldPathDefaultBadge", hint: "coldPathDefaultHint", reset: "coldPathDefaultReset", pending: "coldPathDefaultBadge" } });
}
function syncCacheVia() {
    const enabled = $("cache-via-enabled")?.checked;
    if ($("cache-via-value")) $("cache-via-value").disabled = !enabled;
}
function applyColdCachePreset(kind) {
    const preset = cacheColdPresetValues(kind, effectiveCacheMemory()?.bytes, Number($("cache-transient-memory").value));
    if (!preset) return;
    $("cache-cold-enabled").checked = true;
    if (!$("cache-cold-path").value.trim()) $("cache-cold-path").value = "cache/cold";
    $("cache-cold-on-idle").checked = true; $("cache-cold-on-age").checked = false;
    $("cache-cold-on-lru").checked = true; $("cache-cold-on-shutdown").checked = true;
    $("cache-cold-bytes").value = preset.diskMiB; $("cache-cold-entries").value = preset.entries;
    $("cache-cold-after").value = preset.after; $("cache-cold-max-hot").value = 3600;
    $("cache-cold-gc-interval").value = preset.gcInterval; $("cache-cold-gc-max-delete").value = preset.gcDelete;
    $("cache-cold-queue-bytes").value = preset.queue;
    setCacheColdPresetSelection(kind);
    syncColdCachePolicy(); setSettingsDirty("cache-form"); updateCacheMemorySizing();
}
function transformPresetValues(kind) {
    return {
        conservative: { memoryMiB: 32, bodyKiB: 1024, inflight: 8 },
        recommended: { memoryMiB: 128, bodyKiB: 2048, inflight: 32 },
        performance: { memoryMiB: 512, bodyKiB: 8192, inflight: 64 },
        uber: { memoryMiB: 1024, bodyKiB: 32768, inflight: 128 }
    }[kind] || { memoryMiB: 128, bodyKiB: 2048, inflight: 32 };
}
function transformPresetName(kind) {
    return kind ? t({ conservative: "transformPresetConservative", recommended: "transformPresetRecommended", performance: "transformPresetPerformance", uber: "transformPresetUber" }[kind]) : t("cachePresetCustom");
}
function setTransformPresetSelection(kind) {
    selectedTransformPreset = ["conservative", "recommended", "performance", "uber"].includes(kind) ? kind : null;
    document.querySelectorAll("[data-transform-preset]").forEach(button => {
        const active = button.dataset.transformPreset === selectedTransformPreset;
        button.classList.toggle("primary", active); button.classList.toggle("outline", !active);
        button.setAttribute("aria-pressed", String(active));
    });
    const badge = $("transform-preset-selected");
    if (badge) badge.textContent = `${t("cachePresetSelected")}: ${transformPresetName(selectedTransformPreset)}`;
}
function updateTransformResourceSizing() {
    window.rustProxySettingsFlow?.renderTransform?.();
    const warning = $("transform-memory-warning"); if (!warning) return;
    const memoryMiB = Number($("transform-memory-budget")?.value), bodyKiB = Number($("transform-max-body")?.value), inflight = Number($("transform-max-inflight")?.value);
    const detected = effectiveCacheMemory();
    const budgetBytes = memoryMiB * 1048576, bodyBytes = bodyKiB * 1024;
    const worstEncodedEstimate = bodyBytes * 3;
    const budgetCannotFitMax = Number.isFinite(budgetBytes) && Number.isFinite(worstEncodedEstimate) && budgetBytes < worstEncodedEstimate;
    const highHostShare = detected && Number.isFinite(budgetBytes) && budgetBytes > detected.bytes * .5;
    warning.hidden = !(budgetCannotFitMax || highHostShare);
    if (budgetCannotFitMax) warning.textContent = t("transformBudgetTooSmallWarning");
    else if (highHostShare) warning.textContent = `${t("transformBudgetHighWarning")} ${fmtBytes(budgetBytes)} / ${fmtBytes(detected.bytes)}.`;
    const summary = $("transform-preset-summary");
    if (summary) summary.textContent = `${t("transformResourceCurrent")}: ${Number.isFinite(memoryMiB) ? memoryMiB : "-"} MiB / ${Number.isFinite(bodyKiB) ? bodyKiB : "-"} KiB / ${t("transformMaxInflightShort")} ${Number.isFinite(inflight) ? inflight : "-"}`;
}
function applyTransformPreset(kind) {
    const preset = transformPresetValues(kind);
    $("transform-memory-budget").value = preset.memoryMiB;
    $("transform-max-body").value = preset.bodyKiB;
    $("transform-max-inflight").value = preset.inflight;
    setTransformPresetSelection(kind);
    setSettingsDirty("transform-form"); updateTransformResourceSizing();
}
function syncServerMode() { $("server-value").disabled = $("server-mode").value !== "custom"; $("server-value").required = !$("server-value").disabled; }
function syncLoggingFileMode() {
    const enabled = $("log-file-enabled").checked, perVhost = $("log-file-per-vhost").checked;
    $("log-file-per-vhost").disabled = !enabled;
    $("log-file-path").disabled = !enabled || perVhost;
    $("log-file-directory").disabled = !enabled || !perVhost;
}
function syncBackendLogMode() {
    const disabled = !$("backend-log-enabled").checked;
    for (const id of ["backend-log-path", "backend-log-format", "backend-log-http-5xx", "backend-log-active-probes"]) $(id).disabled = disabled;
}
function syncErrorLogMode() {
    const disabled = !$("error-log-enabled").checked;
    $("error-log-path").disabled = disabled;
    $("error-log-format").disabled = disabled;
}

function syncColdCachePolicy() {
    const enabled = $("cache-cold-enabled").checked;
    for (const id of ["cache-cold-bytes", "cache-cold-entries", "cache-cold-queue-bytes", "cache-cold-gc-interval", "cache-cold-gc-max-delete", "cache-cold-on-idle", "cache-cold-on-age", "cache-cold-on-lru", "cache-cold-on-shutdown"]) $(id).disabled = !enabled;
    $("cache-cold-after").disabled = !enabled || !$("cache-cold-on-idle").checked;
    $("cache-cold-max-hot").disabled = !enabled || !$("cache-cold-on-age").checked;
}
function syncAdvancedCachePolicy() {
    const collapse = $("cache-collapse-enabled").checked;
    $("cache-collapse-timeout").disabled = !collapse;
    $("cache-collapse-fallback").disabled = !collapse;
    const proactive = $("cache-proactive-enabled").checked;
    for (const id of ["cache-proactive-before", "cache-proactive-percent", "cache-proactive-inflight"]) $(id).disabled = !proactive;
}
function bindSettingsForm(id, apply, section, selectValue = next => next[section]) {
    const form = $(id); for (const event of ["input", "change"]) form.addEventListener(event, () => setSettingsDirty(id));
    form.addEventListener("submit", async event => {
        event.preventDefault(); if (!envelope || busy) return;
        try {
            await withFormSubmitState(form, event.submitter, async () => {
                const next = structuredClone(envelope.config); apply(next);
                if (await saveSection(section, selectValue(next))) { setSettingsDirty(id, false); renderSettings(); }
            });
        } catch (error) { toast(error.message, true); }
    });
}

const localMetricsPlan = (() => {
    const steps = [1, 2, 5, 10, 15, 30, 60, 120, 300, 600, 900, 1800, 3600, 7200, 10800,
        14400, 21600, 28800, 43200, 86400];
    const detailPoints = { low: 120, standard: 240, high: 480 };
    const tiers = [[900, 10], [21600, 60], [259200, 300], [2592000, 3600]];
    const snap = target => steps.find(step => step >= target) ?? 86400;
    const span = seconds => seconds >= 86400 && seconds % 86400 === 0 ? `${seconds / 86400} d`
        : seconds >= 3600 && seconds % 3600 === 0 ? `${seconds / 3600} h`
            : seconds >= 60 ? `${Math.round(seconds / 60)} min` : `${seconds} s`;
    function step(range, { sampling, detail, fixed, manualStep }) {
        const requested = fixed ? manualStep : snap(Math.ceil(range / (detailPoints[detail] || 240)));
        return snap(Math.max(requested, Math.ceil(range / 600), sampling));
    }
    function values() {
        return {
            retention: localMetricsRetentionHours(),
            sampling: Number($("local-metrics-sampling")?.value) || 5,
            detail: document.querySelector('input[name="local-metrics-detail"]:checked')?.value || "standard",
            fixed: $("local-metrics-fixed-step")?.checked === true,
            manualStep: Number($("local-metrics-step")?.value) || 60,
        };
    }
    function row(cells) {
        const tr = document.createElement("tr");
        for (const text of cells) { const td = document.createElement("td"); td.textContent = text; tr.append(td); }
        return tr;
    }
    function render() {
        const tierBody = $("local-metrics-plan-tiers"), rangeBody = $("local-metrics-plan-ranges"), rows = $("local-metrics-plan-rows");
        if (!tierBody || !rangeBody) return;
        const options = values();
        const hours = Number.isInteger(options.retention) && options.retention >= 1 && options.retention <= 8760 ? options.retention : 24;
        const retention = hours * 3600;
        const bands = [[0, options.sampling], ...tiers.map(([age, spacing]) => [age, Math.max(spacing, options.sampling)])];
        let stored = 0;
        const tierRows = [];
        bands.forEach(([start, every], index) => {
            const end = Math.min(bands[index + 1]?.[0] ?? Infinity, retention);
            if (end <= start) return;
            stored += (end - start) / every;
            tierRows.push(row([`${start ? span(start) : "0"} - ${span(end)}`, span(every)]));
        });
        tierBody.replaceChildren(...tierRows);
        const ranges = [...new Set([3600, 21600, 86400, 604800, 2592000, 7776000, 31536000].filter(value => value <= retention).concat(retention))]
            .sort((a, b) => a - b);
        rangeBody.replaceChildren(...ranges.map(range => {
            const chosen = step(range, options);
            return row([span(range), span(chosen), `${Math.ceil(range / chosen)}`]);
        }));
        if (rows) rows.textContent = t("localMetricsPlanRows").replace("{count}", fmt(Math.round(stored)));
    }
    return { render };
})();
function localMetricsRetentionHours() {
    const value = Number($("local-metrics-retention")?.value);
    return $("local-metrics-retention-unit")?.value === "days" ? value * 24 : value;
}
function setLocalMetricsRetention(hours) {
    const days = hours >= 24 && hours % 24 === 0;
    $("local-metrics-retention-unit").value = days ? "days" : "hours";
    $("local-metrics-retention").value = String(days ? hours / 24 : hours);
    syncLocalMetricsRetentionLimits();
}
function syncLocalMetricsRetentionLimits() {
    const input = $("local-metrics-retention"); if (!input) return;
    input.max = $("local-metrics-retention-unit")?.value === "days" ? "365" : "8760";
}
$("local-metrics-retention-unit")?.addEventListener("change", event => {
    const input = $("local-metrics-retention"), value = Number(input.value);
    if (Number.isFinite(value) && value > 0) input.value = String(event.target.value === "days" ? Math.max(1, Math.round(value / 24)) : value * 24);
    syncLocalMetricsRetentionLimits();
    input.dispatchEvent(new Event("input", { bubbles: true }));
});
function syncLocalMetricsMode() {
    const manual = $("local-metrics-fixed-step").checked;
    $("local-metrics-step-field").hidden = !manual;
    $("local-metrics-step").disabled = !manual;
    localMetricsPlan.render();
}
$("local-metrics-form")?.addEventListener("input", syncLocalMetricsMode);
$("local-metrics-form")?.addEventListener("change", syncLocalMetricsMode);
bindSettingsForm("local-metrics-form", next => {
    const retention = localMetricsRetentionHours();
    if (!Number.isInteger(retention) || retention < 1 || retention > 8760)
        throw fieldError($("local-metrics-retention"), t("localMetricsRetentionInvalid"));
    next.local_metrics = {
        enabled: $("local-metrics-enabled").checked,
        retention_hours: retention,
        sampling_interval_seconds: Number($("local-metrics-sampling").value),
        downsampling: $("local-metrics-fixed-step").checked ? "manual" : "auto",
        manual_step_seconds: Number($("local-metrics-step").value),
        detail: document.querySelector('input[name="local-metrics-detail"]:checked')?.value || "standard",
        entities: Object.fromEntries(["vhosts", "backends", "web", "docker", "cache_domains"].map(key => [key, $(`local-metrics-entity-${key}`).checked])),
    };
}, "local-metrics", next => next.local_metrics);
bindSettingsForm("listeners-form", next => { next.listeners = window.rustProxyIntegrations.collectListeners(); }, "listeners");
bindSettingsForm("http2-form", next => {
    if (settingsDirty.has("listeners-form")) throw new Error(t("http2ListenersDirty"));
    next.listeners = window.rustProxyIntegrations.collectHttp2Listeners();
}, "listeners", next => next.listeners);
bindSettingsForm("http3-form", next => {
    if (settingsDirty.has("listeners-form")) throw new Error(t("http3ListenersDirty"));
    next.listeners = window.rustProxyIntegrations.collectHttp3Listeners();
}, "listeners", next => next.listeners);
bindSettingsForm("response-form", next => {
    next.server_header = { mode: $("server-mode").value, value: $("server-value").value };
    next.diagnostic_headers = { request_id: $("expose-request-id").checked };
    next.compression = { min_bytes: Number($("compress-min").value) }; for (const name of ["gzip", "br", "zstd", "deflate"]) next.compression[name] = $(`compress-${name}`).checked;
}, "response", next => ({ server_header: next.server_header, diagnostic_headers: next.diagnostic_headers, compression: next.compression }));
bindSettingsForm("cache-form", next => {
    next.cache = { ...(next.cache || {}), enabled: $("cache-enabled").checked, varnish_compatible: $("cache-varnish-compatible").checked, varnish_grace_seconds: Number($("cache-varnish-grace").value), memory_preset: selectedCacheMemoryPreset, max_bytes: Math.round(Number($("cache-memory").value) * 1048576), transient_max_bytes: Math.round(Number($("cache-transient-memory").value) * 1048576), max_object_bytes: Number($("cache-object").value) * 1024, max_entries: Number($("cache-entries").value), hot_eviction_max_objects: Number($("cache-eviction-limit").value), hot_auto_trim_enabled: $("cache-auto-trim-enabled").checked, hot_auto_trim_after_seconds: Number($("cache-auto-trim-after").value), hot_auto_trim_target_percent: Number($("cache-auto-trim-target").value), cold_enabled: $("cache-cold-enabled").checked, cold_preset: selectedCacheColdPreset, cold_path: $("cache-cold-path").value.trim(), cold_max_bytes: Math.round(Number($("cache-cold-bytes").value) * 1048576), cold_max_entries: Number($("cache-cold-entries").value), cold_queue_max_bytes: Math.round(Number($("cache-cold-queue-bytes").value) * 1048576), cold_gc_interval_seconds: Number($("cache-cold-gc-interval").value), cold_gc_max_delete: Number($("cache-cold-gc-max-delete").value), cold_after_seconds: Number($("cache-cold-after").value), cold_max_hot_seconds: Number($("cache-cold-max-hot").value), cold_on_idle: $("cache-cold-on-idle").checked, cold_on_age: $("cache-cold-on-age").checked, cold_on_lru: $("cache-cold-on-lru").checked, cold_on_shutdown: $("cache-cold-on-shutdown").checked, max_ttl_seconds: Number($("cache-ttl").value), default_ttl_seconds: Number($("cache-default-ttl").value), collapse_enabled: $("cache-collapse-enabled").checked, collapse_wait_timeout_ms: Number($("cache-collapse-timeout").value), collapse_timeout_fallback: $("cache-collapse-fallback").value, store_compression: $("cache-store-compression").value, store_compression_level: Number($("cache-store-compression-level").value), stale_if_error_timeout: $("cache-sie-timeout").checked, stale_if_error_connection: $("cache-sie-connection").checked, stale_if_error_dns: $("cache-sie-dns").checked, stale_if_error_tls: $("cache-sie-tls").checked, stale_if_error_statuses: $("cache-sie-statuses").value.split(/[\s,]+/).filter(Boolean).map(Number), cacheable_statuses: $("cache-cacheable-statuses").value.split(/[\s,]+/).filter(Boolean).map(Number), proactive_refresh_enabled: $("cache-proactive-enabled").checked, proactive_refresh_before_expiry_seconds: Number($("cache-proactive-before").value), proactive_refresh_percent: Number($("cache-proactive-percent").value), proactive_refresh_max_inflight: Number($("cache-proactive-inflight").value), bypass_query: $("cache-query").checked, bypass_prefixes: $("cache-prefixes").value.split(/\r?\n/).map(v => v.trim()).filter(Boolean), http_invalidation_allowed_cidrs: $("cache-http-invalidation-cidrs").value.split(/[\n,]+/).map(v => v.trim()).filter(Boolean), invalidation_concurrency: Number($("cache-invalidation-concurrency").value), invalidation_queue_max: Number($("cache-invalidation-queue-max").value), invalidation_queue_timeout_ms: Number($("cache-invalidation-queue-timeout").value), static_ignore_cookies: $("cache-static-cookie").checked, static_ignore_vary_cookie: $("cache-static-vary-cookie").checked, static_extensions: $("cache-static-extensions").value.split(/[\n,]+/).map(v => v.trim().replace(/^\./, "").toLowerCase()).filter(Boolean), expose_status: $("cache-status-header").checked, expose_hits: $("cache-hits-header").checked, expose_cache_status: $("cache-rfc-header").checked, expose_resident_age: $("cache-resident-age-header").checked, expose_only_hits: $("cache-only-hits").checked, expose_detailed_status: $("cache-detailed-status").checked, via_header: $("cache-via-enabled").checked ? $("cache-via-value").value.trim() : null, rules: cacheRulesEditor ? cacheRulesEditor.read() : (next.cache?.rules || []) };
}, "cache");
bindSettingsForm("transform-form", next => {
    next.transform = {
        enabled: $("transform-enabled").checked,
        preset: selectedTransformPreset,
        javascript: $("transform-javascript").checked,
        css: $("transform-css").checked,
        html: $("transform-html").checked,
        svg: $("transform-svg").checked,
        json: $("transform-json").checked,
        extensions: $("transform-extensions").value.split(/[\n,]+/).map(v => v.trim().replace(/^\./, "").toLowerCase()).filter(Boolean),
        max_body_bytes: Math.round(Number($("transform-max-body").value) * 1024),
        memory_budget_bytes: Math.round(Number($("transform-memory-budget").value) * 1048576),
        max_inflight: Number($("transform-max-inflight").value)
    };
}, "transform");
const LOGGING_SOURCE_FIELDS = ["event", "server_id", "protocol_error", "error_detail", "local_addr", "tls_sni", "vhost", "route", "cache_effective_enabled", "transform_effective_enabled", "backend", "id", "time_ms", "method", "host", "path", "http_version", "transport", "websocket_bootstrap", "websocket_phase", "websocket_error", "h3_reset_code", "upstream_status", "upstream_error", "client_ip", "user_agent", "country", "status", "duration_ms", "request_bytes", "response_bytes", "outcome", "cache", "cache_reason"];
const LOGGING_PRESETS = {
    standard: {},
    minimal: { time_ms: "time_ms", method: "method", host: "host", path: "path", status: "status", duration_ms: "duration_ms" },
    nginx: { time_ms: "time_ms", remote_addr: "client_ip", http_user_agent: "user_agent", country: "country", request_method: "method", host: "host", request_uri: "path", status: "status", request_time_ms: "duration_ms", request_length: "request_bytes", bytes_sent: "response_bytes", upstream: "backend", cache: "cache", cache_reason: "cache_reason" },
    ecs: { "event.created_ms": "time_ms", "client.address": "client_ip", "user_agent.original": "user_agent", "client.geo.country_iso_code": "country", "http.request.method": "method", "server.address": "host", "url.path": "path", "http.response.status_code": "status", "event.duration_ms": "duration_ms", "http.request.body.bytes": "request_bytes", "http.response.body.bytes": "response_bytes", "service.target.name": "backend", "event.outcome": "outcome", "cache.result": "cache", "cache.reason": "cache_reason" }
};
const LOGGING_PREVIEW_VALUES = { event: "request", protocol_error: null, error_detail: null, local_addr: "192.0.2.1:443", tls_sni: "app.example", vhost: "app", route: "root", cache_effective_enabled: true, transform_effective_enabled: false, backend: "origin-1", id: 1842, time_ms: 1769328123456, method: "CONNECT", host: "app.example", path: "/socket.io/", http_version: "3", transport: "h3", websocket_bootstrap: "h3_extended_connect", websocket_phase: "tunnel_closed", websocket_error: null, h3_reset_code: null, upstream_status: 101, client_ip: "203.0.113.24", user_agent: "Mozilla/5.0 RustProxy-Test", country: "PL", status: 200, duration_ms: 12, request_bytes: 0, response_bytes: 4821, outcome: "websocket_closed", cache: "BYPASS", cache_reason: "request_upgrade" };
function parseJsonObjectValue(value, target = null) { let parsed; try { parsed = JSON.parse(value || "{}"); } catch { throw fieldError(target, t("loggingJsonInvalid")); } if (!parsed || Array.isArray(parsed) || typeof parsed !== "object") throw fieldError(target, t("loggingJsonInvalid")); return parsed; }
function loggingFormatDraft(format) {
    return { fields: JSON.stringify(format?.fields || {}, null, 2), static_fields: JSON.stringify(format?.static_fields || {}, null, 2) };
}
function resetLoggingFormatDrafts(formats) {
    loggingFormatDrafts = { shared: loggingFormatDraft(formats.shared) };
    for (const scope of ["file", "logstash", "loki"]) loggingFormatDrafts[scope] = formats[scope] == null ? null : loggingFormatDraft(formats[scope]);
    showLoggingFormatScope();
}
const LOGGING_FORMAT_SCOPES = ["shared", "file", "logstash", "loki"];
const LOGGING_FORMAT_SCOPE_LABELS = { shared: "loggingFormatShared", file: "loggingFormatFile" };
const LOGGING_FORMAT_PRESET_LABELS = { standard: "loggingPresetStandard", minimal: "loggingPresetMinimal", nginx: "loggingPresetNginx", ecs: "loggingPresetEcs", custom: "loggingPresetCustom" };
function loggingFormatSummary(scope) {
    const inherited = scope !== "shared" && loggingFormatDrafts[scope] === null;
    const draft = inherited ? loggingFormatDrafts.shared : loggingFormatDrafts[scope];
    const mode = scope === "shared" ? "shared" : inherited ? "inherited" : "override";
    const label = t({ shared: "loggingFormatModeShared", inherited: "loggingFormatModeInherited", override: "loggingFormatModeOwn" }[mode]);
    try {
        const fields = parseJsonObjectValue(draft.fields), fixed = parseJsonObjectValue(draft.static_fields);
        const mappedCount = Object.keys(fields).length, fixedCount = Object.keys(fixed).length;
        const preset = t(LOGGING_FORMAT_PRESET_LABELS[detectLoggingPreset(fields)]);
        const details = [mappedCount ? `${mappedCount} ${t("loggingFormatMappedCount")}` : t("loggingFormatAllFields")];
        if (fixedCount) details.push(`${fixedCount} ${t("loggingFormatStaticCount")}`);
        if (scope !== "shared" && !$("log-" + scope + "-enabled").checked) details.push(t("loggingFormatOutputOff"));
        return { mode, label, preset, details: details.join(" / ") };
    } catch {
        return { mode: "invalid", label, preset: t("loggingFormatInvalid"), details: t("loggingFormatInvalidHelp") };
    }
}
function loggingFormatScopeName(scope) {
    return LOGGING_FORMAT_SCOPE_LABELS[scope] ? t(LOGGING_FORMAT_SCOPE_LABELS[scope]) : scope === "logstash" ? "Logstash" : "Loki";
}
function renderLoggingFormatOverview() {
    for (const scope of LOGGING_FORMAT_SCOPES) {
        const summary = loggingFormatSummary(scope);
        const button = document.querySelector(`[data-logging-format-scope="${scope}"]`);
        button.dataset.mode = summary.mode;
        button.setAttribute("aria-pressed", String(scope === loggingFormatActiveScope));
        button.querySelector(`[data-logging-format-status="${scope}"]`).textContent = summary.label;
        button.querySelector(`[data-logging-format-description="${scope}"]`).textContent = summary.preset;
        button.querySelector(`[data-logging-format-meta="${scope}"]`).textContent = summary.details;
        if (scope === "shared") continue;
        const outputButton = document.querySelector(`[data-logging-format-open="${scope}"]`);
        outputButton.dataset.mode = summary.mode;
        outputButton.querySelector(`[data-logging-output-status="${scope}"]`).textContent = summary.label;
        outputButton.querySelector(`[data-logging-output-detail="${scope}"]`).textContent = summary.preset;
    }
    const active = loggingFormatSummary(loggingFormatActiveScope);
    $("logging-format-current-name").textContent = loggingFormatScopeName(loggingFormatActiveScope);
    $("logging-format-current-summary").textContent = `${active.label} / ${active.preset} / ${active.details}`;
}
function selectLoggingFormatScope(scope) {
    if (!LOGGING_FORMAT_SCOPES.includes(scope)) return;
    stashLoggingFormatScope();
    loggingFormatActiveScope = scope;
    showLoggingFormatScope();
}
function stashLoggingFormatScope() {
    if (loggingFormatActiveScope === "shared" || $("log-format-override").checked) {
        loggingFormatDrafts[loggingFormatActiveScope] = {
            fields: $("log-format-fields").value,
            static_fields: $("log-format-static").value
        };
    } else {
        loggingFormatDrafts[loggingFormatActiveScope] = null;
    }
}
function showLoggingFormatScope() {
    const scope = loggingFormatActiveScope;
    const overridden = scope === "shared" || loggingFormatDrafts[scope] !== null;
    const draft = overridden ? loggingFormatDrafts[scope] : loggingFormatDrafts.shared;
    $("log-format-override-wrap").hidden = scope === "shared";
    $("log-format-override").checked = overridden;
    $("log-format-fields").value = draft.fields;
    $("log-format-static").value = draft.static_fields;
    for (const id of ["log-format-fields", "log-format-static", "log-format-preset", "log-format-open"]) $(id).disabled = !overridden;
    let mapping = {};
    try { mapping = parseJsonObjectValue(draft.fields); } catch { }
    $("log-format-preset").value = detectLoggingPreset(mapping);
    renderLoggingFormatOverview();
}
function collectLoggingFormats() {
    stashLoggingFormatScope();
    const parseDraft = (scope, draft) => {
        if (draft === null) return null;
        try {
            return { fields: parseJsonObjectValue(draft.fields), static_fields: parseJsonObjectValue(draft.static_fields) };
        } catch (error) {
            throw new Error(`${scope} JSON format: ${error.message}`);
        }
    };
    const formats = {};
    for (const scope of ["shared", "file", "logstash", "loki"]) formats[scope] = parseDraft(scope, loggingFormatDrafts[scope]);
    return formats;
}
function loggingMappingKey(mapping) { return JSON.stringify(Object.entries(mapping || {}).sort(([a], [b]) => a.localeCompare(b))); }
function detectLoggingPreset(mapping) { const key = loggingMappingKey(mapping); for (const [name, preset] of Object.entries(LOGGING_PRESETS)) if (loggingMappingKey(preset) === key) return name; return "custom"; }
function selectedLoggingMapping() {
    const rows = [...$("logging-field-rows").querySelectorAll("tr")], mapping = {};
    for (const row of rows) {
        const enabled = row.querySelector("input[type=checkbox]").checked;
        const source = row.dataset.source;
        const output = row.querySelector("input[type=text]").value.trim();
        if (enabled) {
            if (!output) throw new Error(t("loggingOutputRequired"));
            if (Object.hasOwn(mapping, output)) throw new Error(t("loggingOutputDuplicate"));
            mapping[output] = source;
        }
    }
    if (Object.keys(mapping).length === LOGGING_SOURCE_FIELDS.length && LOGGING_SOURCE_FIELDS.every(name => mapping[name] === name)) return {};
    return mapping;
}
function renderLoggingPreview() {
    let mapping;
    try { mapping = selectedLoggingMapping(); } catch (error) { $("logging-format-preview").textContent = error.message; return; }
    let staticFields = {}; try { staticFields = parseJsonObjectValue($("log-format-static").value, $("log-format-static")); } catch { }
    const serverId = $("log-server-id").value.trim();
    const source = Object.keys(mapping).length ? mapping : Object.fromEntries(LOGGING_SOURCE_FIELDS.filter(name => name !== "server_id").map(name => [name, name]));
    const preview = { ...staticFields };
    for (const [output, name] of Object.entries(source)) preview[output] = name === "server_id" ? (serverId || null) : LOGGING_PREVIEW_VALUES[name];
    if (serverId) preview.server_id = serverId;
    $("logging-format-preview").textContent = JSON.stringify(preview, null, 2);
}
function openLoggingBuilder() {
    let mapping; try { mapping = parseJsonObjectValue($("log-format-fields").value, $("log-format-fields")); } catch (error) { toast(error.message, true); return; }
    const identity = !Object.keys(mapping).length;
    const bySource = new Map();
    for (const [output, source] of Object.entries(mapping)) if (!bySource.has(source)) bySource.set(source, output);
    const rows = LOGGING_SOURCE_FIELDS.map(source => {
        const row = el("tr"); row.dataset.source = source;
        const checkCell = el("td"), sourceCell = el("td", source), outputCell = el("td");
        const check = document.createElement("input"); check.type = "checkbox"; check.checked = identity || bySource.has(source);
        const output = document.createElement("input"); output.type = "text"; output.maxLength = 128; output.value = bySource.get(source) || source; output.disabled = !check.checked;
        check.addEventListener("change", () => { output.disabled = !check.checked; renderLoggingPreview(); });
        output.addEventListener("input", renderLoggingPreview);
        checkCell.append(check); outputCell.append(output); row.append(checkCell, sourceCell, outputCell); return row;
    });
    $("logging-field-rows").replaceChildren(...rows); renderLoggingPreview();
    const dialog = $("logging-format-dialog"); if (!dialog.open) dialog.showModal();
}
function applyLoggingPreset(name) {
    if (name === "custom") return;
    $("log-format-fields").value = JSON.stringify(LOGGING_PRESETS[name], null, 2);
    setSettingsDirty("logging-form");
    stashLoggingFormatScope();
    renderLoggingFormatOverview();
}
const selectLoggingSection = next => ({ logging: next.logging, error_log: next.error_log, backend_log: next.backend_log });
bindSettingsForm("logging-form", next => {
    const parseObject = id => parseJsonObjectValue($(id).value, $(id));
    const formats = collectLoggingFormats();
    const override = scope => formats[scope] === null ? {} : { format: formats[scope] };
    next.logging = {
        capture_user_agent: $("log-capture-user-agent").checked,
        capture_country: $("log-capture-country").checked,
        server_id: $("log-server-id").value.trim() || null,
        file: { enabled: $("log-file-enabled").checked, path: $("log-file-path").value.trim(), per_vhost: $("log-file-per-vhost").checked, directory: $("log-file-directory").value.trim(), ...override("file") },
        logstash: { enabled: $("log-logstash-enabled").checked, address: $("log-logstash-address").value.trim(), ...override("logstash") },
        loki: { enabled: $("log-loki-enabled").checked, url: $("log-loki-url").value.trim(), bearer_token_env: $("log-loki-token").value.trim() || null, tenant_id: $("log-loki-tenant").value.trim() || null, labels: parseObject("log-loki-labels"), ...override("loki") },
        format: formats.shared
    };
}, "logging", selectLoggingSection);
bindSettingsForm("error-log-form", next => {
    next.error_log = {
        enabled: $("error-log-enabled").checked,
        path: $("error-log-path").value.trim(),
        format: $("error-log-format").value
    };
}, "logging", selectLoggingSection);
bindSettingsForm("backend-log-form", next => {
    next.backend_log = {
        enabled: $("backend-log-enabled").checked,
        path: $("backend-log-path").value.trim(),
        format: $("backend-log-format").value,
        http_5xx: $("backend-log-http-5xx").checked,
        active_probe_failures: $("backend-log-active-probes").checked
    };
}, "logging", selectLoggingSection);
bindSettingsForm("forwarding-form", next => { next.forwarding = { trusted_proxies: $("trusted-proxies").value.split(/[\n,]/).map(s => s.trim()).filter(Boolean), trust_forwarded_proto: $("trusted-proto").checked }; next.proxy_protocol = { trusted: $("proxy-protocol-trusted").value.split(/[\n,]/).map(s => s.trim()).filter(Boolean) }; }, "forwarding");
bindSettingsForm("headers-form", next => { next.headers = { request: collectHeaderRules("request"), response: collectHeaderRules("response") }; }, "headers");
bindSettingsForm("policy-form", next => { next.policy = globalPolicyEditor ? globalPolicyEditor.read() : (next.policy || {}); }, "policy");
document.querySelectorAll("[data-logging-format-scope]").forEach(button => {
    button.addEventListener("click", () => selectLoggingFormatScope(button.dataset.loggingFormatScope));
});
document.querySelectorAll("[data-logging-format-open]").forEach(button => {
    button.addEventListener("click", () => {
        document.querySelector('[data-logging-settings-tab="format"]').click();
        selectLoggingFormatScope(button.dataset.loggingFormatOpen);
    });
});
for (const id of ["log-format-fields", "log-format-static"]) {
    $(id).addEventListener("input", () => {
        stashLoggingFormatScope();
        if (id === "log-format-fields") {
            let mapping;
            try { mapping = parseJsonObjectValue($(id).value); } catch { mapping = null; }
            $("log-format-preset").value = mapping ? detectLoggingPreset(mapping) : "custom";
        }
        renderLoggingFormatOverview();
    });
}
for (const id of ["log-file-enabled", "log-logstash-enabled", "log-loki-enabled"]) {
    $(id).addEventListener("change", renderLoggingFormatOverview);
}
$("log-format-override").addEventListener("change", event => {
    const scope = loggingFormatActiveScope;
    if (scope === "shared") return;
    if (event.target.checked) {
        loggingFormatDrafts[scope] = { fields: $("log-format-fields").value, static_fields: $("log-format-static").value };
    } else {
        loggingFormatDrafts[scope] = null;
    }
    showLoggingFormatScope();
});
$("log-format-preset").addEventListener("change", event => applyLoggingPreset(event.target.value));
$("error-log-enabled").addEventListener("change", syncErrorLogMode);
$("backend-log-enabled").addEventListener("change", syncBackendLogMode);
$("log-format-open").addEventListener("click", openLoggingBuilder);
$("logging-format-close").addEventListener("click", () => $("logging-format-dialog").close());
$("logging-format-cancel").addEventListener("click", () => $("logging-format-dialog").close());
$("logging-format-apply").addEventListener("click", () => { try { const mapping = selectedLoggingMapping(); $("log-format-fields").value = JSON.stringify(mapping, null, 2); $("log-format-preset").value = detectLoggingPreset(mapping); stashLoggingFormatScope(); renderLoggingFormatOverview(); setSettingsDirty("logging-form"); $("logging-format-dialog").close(); } catch (error) { toast(error.message, true); } });
$("server-mode").addEventListener("change", syncServerMode);
$("log-file-enabled").addEventListener("change", syncLoggingFileMode);
$("log-file-per-vhost").addEventListener("change", syncLoggingFileMode);
for (const id of ["cache-cold-enabled", "cache-cold-on-idle", "cache-cold-on-age"]) $(id).addEventListener("change", syncColdCachePolicy);
$("cache-via-enabled").addEventListener("change", syncCacheVia);
document.querySelectorAll("[data-cache-memory-preset]").forEach(button => button.addEventListener("click", () => applyCacheMemoryPreset(button.dataset.cacheMemoryPreset)));
document.querySelectorAll("[data-cache-cold-preset]").forEach(button => button.addEventListener("click", () => applyColdCachePreset(button.dataset.cacheColdPreset)));
document.querySelectorAll("[data-transform-preset]").forEach(button => button.addEventListener("click", () => applyTransformPreset(button.dataset.transformPreset)));
for (const id of ["cache-memory", "cache-transient-memory", "cache-object", "cache-entries", "cache-eviction-limit"]) $(id).addEventListener("input", () => { setCacheMemoryPresetSelection(null); updateCacheMemorySizing(); });
$("cache-cold-queue-bytes").addEventListener("input", () => { setCacheMemoryPresetSelection(null); setCacheColdPresetSelection(null); updateCacheMemorySizing(); });
for (const id of ["cache-cold-enabled", "cache-cold-on-idle", "cache-cold-on-age", "cache-cold-on-lru", "cache-cold-on-shutdown", "cache-cold-bytes", "cache-cold-entries", "cache-cold-after", "cache-cold-max-hot", "cache-cold-gc-interval", "cache-cold-gc-max-delete"]) {
    for (const event of ["input", "change"]) $(id).addEventListener(event, () => setCacheColdPresetSelection(null));
}
for (const id of ["transform-memory-budget", "transform-max-body", "transform-max-inflight"]) $(id).addEventListener("input", () => { setTransformPresetSelection(null); updateTransformResourceSizing(); });
for (const id of ["cache-collapse-enabled", "cache-proactive-enabled"]) $(id).addEventListener("change", syncAdvancedCachePolicy);
syncColdCachePolicy();
syncAdvancedCachePolicy();
$("purge-cache").addEventListener("click", async () => { if (!(await appConfirm(t("confirmPurge"), { danger: true }))) return; const button = $("purge-cache"); button.disabled = true; try { const result = await api("/api/cache/purge", { method: "POST", body: "{}" }); toast(`${t("cachePurged")}: ${result.purged_entries}`); await refresh(true); } catch (error) { toast(error.message, true); } finally { button.disabled = false; } });
$("add-response-header").addEventListener("click", () => appendHeaderRule("response"));
$("add-request-header").addEventListener("click", () => appendHeaderRule("request"));
window.addEventListener("beforeunload", event => { if (settingsDirty.size) { event.preventDefault(); event.returnValue = ""; } });
