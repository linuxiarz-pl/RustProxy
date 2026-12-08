window.rustProxyBackendDashboard = (() => {
    const ids = ["backend_health", "backend_activity", "backend_errors", "backend_latency", "backend_traffic", "backend_protocols", "backend_requests", "backend_capacity", "backend_http5xx", "backend_timeouts", "backend_network", "backend_retries", "backend_queue", "backend_rotations"];
    const charts = new Set(["backend_activity", "backend_errors", "backend_latency", "backend_traffic", "backend_requests", "backend_capacity", "backend_http5xx", "backend_timeouts", "backend_network", "backend_retries", "backend_queue"]);
    const samples = { active: [], errors: [], latency: [], inbound: [], outbound: [], requests: [], capacity: [], http5xx: [], timeouts: [], network: [], retries: [], queue: [] };
    const tracked = ["requests", "errors", "inbound", "outbound", "http5xx", "timeouts", "network", "retries", "queue"];
    let previous = null;
    let previousRevision = null;
    const card = id => dashboardWidget(id);
    const visible = id => card(id) && !card(id).hidden;
    const set = (id, value) => { const node = $(id); if (node) node.textContent = String(value); };
    const count = value => Number.isFinite(Number(value)) && Number(value) >= 0 ? Number(value) : 0;
    const counter = value => Math.max(0, Math.trunc(count(value)));
    const shortRate = value => `${value.toFixed(1)}/s`;
    function reset() {
        previous = null;
        previousRevision = null;
        for (const series of Object.values(samples)) series.length = 0;
    }
    function syncVisibility(hiddenOverride = null) {
        const prefs = window.rustProxyPreferences?.current?.();
        const hidden = new Set(hiddenOverride ?? window.rustProxyInlineLayout?.currentDraft?.()?.hidden
            ?? prefs?.dashboard_hidden_widgets ?? ADMIN_APPEARANCE_DEFAULTS.dashboard_hidden_widgets);
        for (const id of ids) if (card(id)) card(id).hidden = hidden.has(id);
        if (![...charts].some(visible)) reset();
    }
    function line(series, peak) {
        if (window.rustProxyLocalHistory?.paintDeferred?.()) return "";
        if (!series.length) return "0,55 300,55";
        return series.map((value, i) => `${i * 300 / Math.max(1, series.length - 1)},${55 - value / peak * 50}`).join(" ");
    }
    function paintSeries(name, id, scale) {
        if (window.rustProxyLocalHistory?.paintDeferred?.()) return;
        const node = $(id);
        if (node) {
            node.setAttribute("points", line(samples[name], scale));
            const unit = name === "latency" ? "ms" : ["inbound", "outbound"].includes(name) ? "bytes/s"
                : name === "active" ? "count" : "rate";
            window.rustProxyChartScale.axes(node, scale, unit, samples[name].length,
                { top: 5 / 60, bottom: 55 / 60 });
        }
    }
    function push(name, value) {
        if (window.rustProxyLocalHistory?.recordNow?.() === false) return;
        samples[name].push(Math.max(0, value));
        if (samples[name].length > window.rustProxyOverviewSamples.getLimit()) samples[name].shift();
    }
    function unavailable() {
        for (const id of ids) {
            if (!visible(id)) continue;
            set(`backend-dashboard-${id.slice("backend_".length)}`, "-");
            set(`backend-dashboard-${id.slice("backend_".length)}-detail`, id === "backend_latency" ? `${t("backendWidgetProbeCount")} -` : t("backendWidgetUnavailable"));
        }
        for (const id of ["backend-dashboard-in-rate", "backend-dashboard-out-rate"]) set(id, "-");
        for (const id of ["backend-dashboard-active-line", "backend-dashboard-error-line", "backend-dashboard-latency-line", "backend-dashboard-in-line", "backend-dashboard-out-line", "backend-dashboard-request-line", "backend-dashboard-capacity-line", "backend-dashboard-5xx-line", "backend-dashboard-timeout-line", "backend-dashboard-network-line", "backend-dashboard-retry-line", "backend-dashboard-queue-line"])
            $(id)?.setAttribute("points", "0,55 300,55");
        const bar = $("backend-mode-h1");
        if (bar) for (const item of bar.parentElement.children) item.style.flexGrow = "0";
        window.rustProxyExtraOverview?.meter?.("backend-dashboard-capacity", null);
        reset();
    }

    function memberCounters(members) {
        const values = new Map();
        for (const { pool, member } of members) {
            const key = JSON.stringify([pool.id, member.id]);
            values.set(key, {
                requests: counter(member.requests), errors: counter(member.errors),
                inbound: counter(member.bytes_in), outbound: counter(member.bytes_out),
                http5xx: counter(member.http_5xx_total), timeouts: counter(member.timeouts_total),
                network: ["connect_errors_total", "dns_errors_total", "tls_errors_total", "io_errors_total"].reduce((n, key) => n + counter(member[key]), 0),
                retries: counter(member.retry_attempts_total),
                queue: counter(member.queue_timeouts_total) + counter(member.capacity_rejections_total),
            });
        }
        return values;
    }
    function deltas(current, earlier) {
        const total = Object.fromEntries(tracked.map(field => [field, 0]));
        if (!earlier) return total;
        for (const [id, next] of current) {
            const old = earlier.get(id);
            if (!old) continue;

            if (tracked.some(field => next[field] < old[field])) continue;
            for (const field of tracked) total[field] += next[field] - old[field];
        }
        return total;
    }
    function render(status, hiddenOverride = null, recordSample = true) {
        syncVisibility(hiddenOverride);
        if (!status || currentPanel !== "overview" || ids.every(id => !visible(id))) return;
        if (!Array.isArray(status.backend_pools)) { unavailable(); return; }
        const members = status.backend_pools.flatMap(pool => (pool.members || []).map(member => ({ pool, member })));
        if (!members.length) { unavailable(); return; }

        if (visible("backend_health")) {
            const statuses = { up: 0, down: 0, checking: 0, draining: 0, disabled: 0 };
            for (const { member } of members) if (Object.hasOwn(statuses, member.status)) statuses[member.status]++;
            const eligible = statuses.up + statuses.down + statuses.checking;
            set("backend-dashboard-health", `${statuses.up} / ${eligible}`);
            set("backend-dashboard-health-detail", `${t("backendWidgetDown")}: ${statuses.down} / ${t("backendWidgetChecking")}: ${statuses.checking} / ${t("backendWidgetOther")}: ${statuses.draining + statuses.disabled}`);
        }
        if (visible("backend_protocols")) {
            const modes = { http1: 0, auto: 0, http2: 0, h2: 0, unknown: 0 };
            let h2c = 0;
            for (const { member } of members) {
                const mode = member.protocol;
                if (Object.hasOwn(modes, mode)) modes[mode]++;
                else modes.unknown++;
                if ((mode === "http2" || mode === "h2") && /^http:\/\//i.test(member.url || "")) h2c++;
            }
            set("backend-dashboard-protocols", fmt(members.length));
            set("backend-dashboard-protocols-detail", `H1 ${modes.http1} / Auto ${modes.auto} / ${t("backendWidgetModeCompat")} ${modes.http2} / ${t("backendWidgetModeStrict")} ${modes.h2} / ${t("backendWidgetH2c")}: ${h2c}${modes.unknown ? ` / ${t("backendWidgetModeUnknown")}: ${modes.unknown}` : ""}`);
            const bar = $("backend-mode-h1")?.parentElement;
            if (bar) {
                for (const [name, count] of [["h1", modes.http1], ["auto", modes.auto], ["compat", modes.http2], ["h2", modes.h2]])
                    $("backend-mode-" + name).style.flexGrow = String(count);
                bar.setAttribute("aria-label", `${t("backendWidgetProtocols")}: H1 ${modes.http1}, Auto ${modes.auto}, ${t("backendWidgetModeCompat")} ${modes.http2}, ${t("backendWidgetModeStrict")} ${modes.h2}`);
            }
        }
        if (visible("backend_rotations")) {
            const rotations = members.reduce((n, { member }) => n + counter(member.upstream_client_rotations_total), 0);
            const generation = Math.max(0, ...members.map(({ member }) => counter(member.upstream_client_generation)));
            const age = Math.max(0, ...members.map(({ member }) => counter(member.upstream_client_generation_age_seconds)));
            set("backend-dashboard-rotations", fmt(rotations));
            set("backend-dashboard-rotations-detail", `${t("backendWidgetPoolGeneration")}: ${fmt(generation)} / ${t("backendWidgetPoolAge")}: ${fmt(age)}s`);
        }
        if (![...charts].some(visible)) return;
        const active = members.reduce((total, { member }) => total + counter(member.active), 0);
        const probes = members.map(({ member }) => member).filter(member => member.status === "up" && member.health_mode !== "off" && count(member.last_probe_ms) > 0 && Number.isFinite(Number(member.latency_ms)));
        const latency = probes.length ? probes.reduce((total, member) => total + count(member.latency_ms), 0) / probes.length : null;
        const totalErrors = members.reduce((total, { member }) => total + counter(member.errors), 0);
        const totalRequests = members.reduce((total, { member }) => total + counter(member.requests), 0);
        const limited = members.map(({ member }) => member)
            .filter(member => counter(member.max_concurrent_requests) > 0);
        const capacityUsed = limited.reduce((sum, member) => sum + counter(member.active), 0);
        const capacityLimit = limited.reduce((sum, member) => sum + counter(member.max_concurrent_requests), 0);
        const capacityPercent = capacityLimit ? capacityUsed * 100 / capacityLimit : null;
        const capacityRejects = limited.reduce((sum, member) => sum + counter(member.capacity_rejections_total), 0);
        const revision = status.revision ?? null;
        if (previousRevision !== revision) { reset(); previousRevision = revision; }
        let requestsPerSecond = samples.requests.at(-1) ?? 0;
        let errorsPerSecond = samples.errors.at(-1) ?? 0;
        let inPerSecond = samples.inbound.at(-1) ?? 0;
        let outPerSecond = samples.outbound.at(-1) ?? 0;
        const additional = { http5xx: 0, timeouts: 0, network: 0, retries: 0, queue: 0 };
        let fraction = null, pausedRate = false;
        if (recordSample) {
            const now = rustProxyRateSampling.now();
            const next = memberCounters(members);
            const valid = rustProxyRateSampling.continuous(previous, now, rustProxyRateSampling.cadence("overview_seconds"));
            pausedRate = previous !== null && !valid;
            if (valid) {
                const elapsed = (now - previous.at) / 1000;
                const diff = deltas(next, previous.counters);
                requestsPerSecond = diff.requests / elapsed;
                errorsPerSecond = diff.errors / elapsed;
                inPerSecond = diff.inbound / elapsed;
                outPerSecond = diff.outbound / elapsed;
                fraction = diff.requests ? 100 * diff.errors / diff.requests : null;
                for (const name of Object.keys(additional)) additional[name] = diff[name] / elapsed;
            } else { requestsPerSecond = 0; errorsPerSecond = 0; inPerSecond = 0; outPerSecond = 0; }
            previous = { ...rustProxyRateSampling.stamp(now), counters: next };
            if (visible("backend_activity")) push("active", active);
            if (!pausedRate && visible("backend_requests")) push("requests", requestsPerSecond);
            if (visible("backend_capacity") && capacityPercent !== null) push("capacity", capacityPercent);
            if (!pausedRate && visible("backend_errors")) push("errors", errorsPerSecond);
            if (visible("backend_latency") && latency !== null) push("latency", latency);
            if (!pausedRate && visible("backend_traffic")) { push("inbound", inPerSecond); push("outbound", outPerSecond); }
            if (!pausedRate) for (const name of Object.keys(additional)) if (visible(`backend_${name === "http5xx" ? "http5xx" : name}`)) push(name, additional[name]);
        }
        if (!recordSample) for (const name of Object.keys(additional)) additional[name] = samples[name].at(-1) ?? 0;
        const displayRate = value => pausedRate ? "-" : shortRate(value);
        if (visible("backend_activity")) {
            set("backend-dashboard-activity", fmt(active));
            set("backend-dashboard-activity-detail", t("backendWidgetInFlight"));
            paintSeries("active", "backend-dashboard-active-line", Math.max(1, ...samples.active));
        }
        if (visible("backend_requests")) {
            set("backend-dashboard-requests", displayRate(requestsPerSecond));
            set("backend-dashboard-requests-detail", `${t("backendWidgetRequestsTotal")}: ${fmt(totalRequests)}`);
            paintSeries("requests", "backend-dashboard-request-line", Math.max(1, ...samples.requests));
        }
        if (visible("backend_capacity")) {
            set("backend-dashboard-capacity", capacityPercent === null ? "-" : `${fmt(capacityPercent, 1)}%`);
            set("backend-dashboard-capacity-detail", capacityPercent === null ? t("backendWidgetCapacityNone") :
                `${t("backendWidgetCapacityLimits")}: ${limited.length} / ${capacityUsed}/${capacityLimit} / ${t("backendWidgetCapacityRejects")}: ${fmt(capacityRejects)}`);
            window.rustProxyExtraOverview?.meter?.("backend-dashboard-capacity", capacityPercent);
        }
        if (visible("backend_errors")) {
            set("backend-dashboard-errors", fmt(totalErrors));
            set("backend-dashboard-errors-detail", `${t("backendWidgetErrorsRate")}: ${displayRate(errorsPerSecond)}${fraction === null ? "" : ` / ${fraction.toFixed(1)}% ${t("backendWidgetErrorPercent")}`}`);
            paintSeries("errors", "backend-dashboard-error-line", Math.max(1, ...samples.errors));
        }
        if (visible("backend_latency")) {
            set("backend-dashboard-latency", latency === null ? "-" : `${fmt(latency, 1)} ms`);
            set("backend-dashboard-latency-detail", `${t("backendWidgetProbeCount")} ${probes.length}`);
            paintSeries("latency", "backend-dashboard-latency-line", Math.max(1, ...samples.latency));
        }
        if (visible("backend_traffic")) {
            set("backend-dashboard-traffic", pausedRate ? "-" : `${bytes(Math.round(inPerSecond + outPerSecond))}/s`);
            set("backend-dashboard-in-rate", pausedRate ? "-" : `${bytes(Math.round(inPerSecond))}/s`);
            set("backend-dashboard-out-rate", pausedRate ? "-" : `${bytes(Math.round(outPerSecond))}/s`);
            const peak = Math.max(1, ...samples.inbound, ...samples.outbound);
            paintSeries("inbound", "backend-dashboard-in-line", peak);
            paintSeries("outbound", "backend-dashboard-out-line", peak);
        }
        const diagnostics = [
            ["http5xx", "http_5xx_total", "backend-dashboard-http5xx", "backend-dashboard-5xx-line"],
            ["timeouts", "timeouts_total", "backend-dashboard-timeouts", "backend-dashboard-timeout-line"],
            ["network", null, "backend-dashboard-network", "backend-dashboard-network-line"],
            ["retries", "retry_attempts_total", "backend-dashboard-retries", "backend-dashboard-retry-line"],
            ["queue", null, "backend-dashboard-queue", "backend-dashboard-queue-line"],
        ];
        for (const [name, counterName, field, lineId] of diagnostics) {
            if (!visible(`backend_${name}`)) continue;
            const total = members.reduce((n, { member }) => n + (counterName ? counter(member[counterName]) :
                name === "network" ? ["connect_errors_total", "dns_errors_total", "tls_errors_total", "io_errors_total"].reduce((v, key) => v + counter(member[key]), 0) :
                    counter(member.queue_timeouts_total) + counter(member.capacity_rejections_total)), 0);
            set(field, fmt(total));
            let detail = `${t("backendWidgetRateDetail")}: ${displayRate(additional[name])}`;
            if (name === "retries") detail += ` / ${t("backendWidgetRetriesSuccess")}: ${fmt(members.reduce((n, { member }) => n + counter(member.retry_successes_total), 0))}`;
            if (name === "queue") detail += ` / ${t("backendWidgetQueueRejected")}: ${fmt(members.reduce((n, { member }) => n + counter(member.capacity_rejections_total), 0))}`;
            if (name === "network") detail += ` / ${t("backendWidgetNetworkBreakdown")}`;
            set(`${field}-detail`, detail);
            paintSeries(name, lineId, Math.max(1, ...samples[name]));
        }
    }
    window.rustProxyOverviewSamples.onChange(() => {
        for (const values of Object.values(samples)) window.rustProxyOverviewSamples.trim(values);
        if (typeof latestStatus !== "undefined" && latestStatus && currentPanel === "overview") render(latestStatus, null, false);
    });
    return { syncVisibility, render, reset };
})();
