window.rustProxyLocalHistory = (() => {
    const steps = [1, 2, 5, 10, 15, 30, 60, 120, 300, 600, 900, 1800, 3600,
        7200, 10800, 14400, 21600, 28800, 43200, 86400];
    let configuration = { downsampling: "auto", manual_step_seconds: 60, detail: "standard" };
    const modeKey = "rustproxy.overview.historyDownsamplingMode";
    const stepKey = "rustproxy.overview.historyManualStepSeconds";
    const statKey = "rustproxy.overview.historyStat";
    const stats = ["avg", "max", "min"];
    let stat = "avg";
    let manualOverride = null;
    let stepOverride = null;
    try {
        const storedMode = localStorage.getItem(modeKey);
        if (storedMode === "auto" || storedMode === "manual") manualOverride = storedMode === "manual";
        const storedStep = Number(localStorage.getItem(stepKey));
        if (steps.includes(storedStep)) stepOverride = storedStep;
        const storedStat = localStorage.getItem(statKey);
        if (stats.includes(storedStat)) stat = storedStat;
    } catch { /* Storage can be disabled; controls still work for this session. */ }

    let loaded = null; // { signature, seconds, step, sampling, limit, last }
    let currentStep = 3;
    let recordFlag = true;
    let replaying = false;
    let finalFrame = false;
    let replayOwner = 0;
    let generation = 0;
    let activeRequest = null;
    let scheduled = false;
    let nextDueAt = 0;
    let timestamps = [];

    const limitTimestamps = () => {
        const limit = window.rustProxyOverviewSamples?.getLimit?.() || 600;
        if (timestamps.length > limit) timestamps.splice(0, timestamps.length - limit);
    };
    const appendTimestamp = (milliseconds, sampleWindow = null) => {
        if (!Number.isFinite(milliseconds)) return;
        timestamps.push({ at: milliseconds, sampleWindow });
        limitTimestamps();
    };
    function timestampAt(count, sample) {
        if (!isHistory() || !Number.isInteger(count) || count < 1 ||
            !Number.isInteger(sample) || sample < 1 || sample > count) return null;
        return timestamps[timestamps.length - count + sample - 1]?.at ?? null;
    }
    function sampleWindowAt(count, sample) {
        if (!isHistory() || !Number.isInteger(count) || count < 1 ||
            !Number.isInteger(sample) || sample < 1 || sample > count) return null;
        return timestamps[timestamps.length - count + sample - 1]?.sampleWindow ?? null;
    }
    function timelineX(count, sample, width) {
        if (!isHistory() || timestamps.length < 2) return (sample - 1) * width / Math.max(1, count - 1);
        const at = timestampAt(count, sample), first = timestamps[0].at, last = timestamps.at(-1).at;
        if (at === null || last <= first) return (sample - 1) * width / Math.max(1, count - 1);
        return Math.max(0, Math.min(width, (at - first) / (last - first) * width));
    }

    const isHistory = () => window.rustProxyOverviewSamples?.isHistory?.() === true;
    const manual = () => manualOverride ?? configuration.downsampling === "manual";
    const selectedStep = () => (stepOverride ?? Number(configuration.manual_step_seconds)) || 60;
    const duration = seconds => seconds >= 86400 ? `${seconds / 86400} d`
        : seconds >= 3600 ? `${seconds / 3600} h`
            : seconds >= 60 ? `${seconds / 60} min` : `${seconds} s`;
    const label = (key, fallback) => typeof t === "function" ? t(key) : fallback;
    const onOverview = () => typeof currentPanel !== "undefined" && currentPanel === "overview";
    const signed = () => typeof authenticated !== "undefined" && authenticated;

    function sync() {
        const enabled = isHistory();
        const button = document.getElementById("overview-history-downsampling");
        const select = document.getElementById("overview-history-step");
        const indicator = document.getElementById("overview-history-indicator");
        if (button) {
            button.hidden = !enabled;
            button.setAttribute("aria-pressed", String(manual()));
            button.textContent = manual()
                ? label("localMetricsDownsamplingManualShort", "Manual")
                : label("localMetricsDownsamplingAutoShort", "Auto");
        }
        if (select) {
            select.hidden = !enabled || !manual();
            const value = selectedStep();
            if (select.options.length !== steps.length) select.replaceChildren(...steps.map(step => {
                const option = document.createElement("option");
                option.value = String(step); option.textContent = duration(step);
                return option;
            }));
            select.value = String(value);
        }
        if (indicator && !enabled) { indicator.hidden = true; indicator.textContent = ""; }
        const statGroup = document.getElementById("overview-history-stat");
        if (statGroup) {
            statGroup.hidden = !enabled || !onOverview();
            for (const button of statGroup.querySelectorAll("button[data-stat]")) button.setAttribute("aria-pressed", String(button.dataset.stat === stat));
        }
    }
    function scheduleReload() {
        if (scheduled) return;
        scheduled = true;
        queueMicrotask(() => { scheduled = false; void reload(); });
    }
    function configure(settings = {}) {
        const next = {
            downsampling: settings.downsampling === "manual" ? "manual" : "auto",
            manual_step_seconds: steps.includes(Number(settings.manual_step_seconds))
                ? Number(settings.manual_step_seconds) : 60,
            detail: ["low", "standard", "high"].includes(settings.detail) ? settings.detail : "standard",
        };
        const changed = next.downsampling !== configuration.downsampling ||
            next.manual_step_seconds !== configuration.manual_step_seconds ||
            next.detail !== configuration.detail;
        configuration = next;
        if (changed) { loaded = null; scheduleReload(); }
        sync();
    }

    function planNextPoll(fetchedNothing) {
        const now = Date.now();
        if (!loaded) { nextDueAt = now + 15000; return; }
        const step = loaded.step, grace = loaded.sampling + 6;
        const lastAt = loaded.last?.at;
        let due = Number.isFinite(lastAt)
            ? ((Math.floor(lastAt / step) + 2) * step + grace) * 1000 + 500
            : now + Math.min(60000, Math.max(5000, step * 1000));
        if (fetchedNothing) due = Math.max(due, now + Math.min(60000, Math.max(5000, step * 1000)));
        nextDueAt = Math.max(due, now + 5000);
    }
    function rememberLive() {
        if (!isHistory()) { recordFlag = true; timestamps = []; return; }
        if (replaying) return;
        recordFlag = false;
        if (!signed() || !onOverview() || document.hidden || activeRequest || scheduled) return;
        if (!loaded || Date.now() >= nextDueAt) scheduleReload();
    }
    const recordNow = () => recordFlag;
    const isReplaying = () => replaying;
    const paintDeferred = () => replaying && !finalFrame;

    function announce(text) {
        const indicator = document.getElementById("overview-history-indicator");
        if (indicator) { indicator.textContent = text; indicator.hidden = !isHistory(); }
    }
    function summary() {
        if (!loaded?.last) return label("localMetricsNoData", "No saved history yet");
        const until = new Date(loaded.last.at * 1000);
        const time = until.toLocaleTimeString(typeof locale === "function" ? locale() : undefined,
            { hour: "2-digit", minute: "2-digit" });
        return `${timestamps.length} ${label("localMetricsPoints", "points")} · ${duration(loaded.step)} ${label("localMetricsHistoryStep", "history")} · ${label("localMetricsUntil", "until")} ${time}`;
    }

    function withStats(entry) {
        const gauges = entry.gauges;
        if (!gauges || typeof gauges !== "object") return entry.status;
        const status = { ...entry.status };
        for (const [key, value] of Object.entries(gauges)) {
            const [section, field] = key.split(".");
            const number = value?.[stat];
            if (!Number.isFinite(number) || !status[section] || typeof status[section] !== "object") continue;
            status[section] = { ...status[section], [field]: number };
        }
        return status;
    }
    const usable = entry => Number.isSafeInteger(entry?.at) && entry.status?.metrics;

    function replayEntries(id, entries, prime) {
        const history = window.rustProxyDashboardHistory;
        if (!history || (!entries.length && !prime)) return true;
        const baseAt = Date.now(), baseClock = performance.now();
        const clockOf = at => baseClock - (baseAt - at * 1000);
        replaying = true; finalFrame = false; replayOwner = id;
        try {
            let earlier = null;
            if (prime) {
                earlier = prime.at;
                recordFlag = false;
                rustProxyRateSampling.replay(clockOf(prime.at), loaded.step);
                history.replay({ ...withStats(prime), revision: latestStatus?.revision ?? prime.status.revision }, false);
            }
            for (let index = 0; index < entries.length; index++) {
                if (id !== generation || !isHistory() || !onOverview()) return false;
                const entry = entries[index];
                const distance = earlier === null ? loaded.step : Math.max(1, entry.at - earlier);
                earlier = entry.at;
                finalFrame = index === entries.length - 1;
                rustProxyRateSampling.replay(clockOf(entry.at), distance);
                const status = withStats(entry);
                recordFlag = true;
                appendTimestamp(entry.at * 1000, status.sample_window ?? null);
                history.replay({ ...status, revision: latestStatus?.revision ?? entry.status.revision }, true);
            }
        } finally {
            if (replayOwner === id) {
                rustProxyRateSampling.replay(null);
                replaying = false; finalFrame = false;
                replayOwner = 0;
                recordFlag = false;
            }
        }
        return true;
    }

    function leaveHistory() {
        const hadHistory = loaded !== null || timestamps.length > 0;
        loaded = null; replaying = false; replayOwner = 0;
        timestamps = []; currentStep = 3; recordFlag = true; nextDueAt = 0;
        window.rustProxyOverviewSamples?.setHistoryLimit?.(600);
        if (typeof rustProxyRateSampling !== "undefined") rustProxyRateSampling.replay(null);
        sync();
        if (hadHistory && typeof latestStatus !== "undefined") {
            window.rustProxyDashboardHistory?.reset?.();
            if (latestStatus) renderStatus(latestStatus, false);
        }
    }

    async function reload() {
        const id = ++generation;
        activeRequest?.abort();
        activeRequest = null;
        if (!isHistory()) { leaveHistory(); return; }
        recordFlag = false;
        sync();
        if (!signed() || typeof envelope === "undefined" || !envelope || !onOverview() ||
            typeof latestStatus === "undefined" || !latestStatus) return;
        const seconds = window.rustProxyOverviewSamples.getRange();
        const requestedStep = manual() ? selectedStep() : 0;
        const signature = `${seconds}:${requestedStep}:${configuration.detail}`;
        const incremental = loaded?.signature === signature && loaded.last !== null;
        if (!incremental) announce(label("localMetricsLoading", "Loading saved history…"));
        const request = new AbortController();
        activeRequest = request;
        const stale = () => id !== generation || !isHistory() || !onOverview();
        try {
            const base = `/api/metrics/local/history?seconds=${seconds}&step=${requestedStep}&view=overview&complete=true`;
            let result = await api(base + (incremental ? `&after=${loaded.last.at}` : ""), { signal: request.signal });
            if (stale()) return;
            const step = Number(result.step_seconds) || 3;
            let full = !incremental || step !== loaded.step;
            if (incremental && full) {
                result = await api(base, { signal: request.signal });
                if (stale()) return;
            }
            const sampling = Number(result.sampling_interval_seconds) || 5;
            const cutoff = Date.now() / 1000 - seconds;
            let entries = (Array.isArray(result.samples) ? result.samples : [])
                .filter(entry => usable(entry) && entry.at >= cutoff)
                .sort((a, b) => a.at - b.at);
            if (!full) {
                const lastKey = Math.floor(loaded.last.at / step);
                entries = entries.filter(entry => Math.floor(entry.at / step) > lastKey);
                if (!entries.length) { planNextPoll(true); announce(summary()); return; }
            }
            const limit = Math.min(600, Math.max(2, Math.ceil(seconds / step) + 1));
            window.rustProxyOverviewSamples.setHistoryLimit?.(limit);
            const prime = full ? (entries.length > 1 ? entries.shift() : null) : loaded.last;
            if (full) {
                timestamps = [];
                window.rustProxyDashboardHistory?.reset();
            }
            loaded = { signature, seconds, step, sampling, limit, last: loaded?.last ?? null };
            if (full) loaded.last = null;
            currentStep = step;
            if (!replayEntries(id, entries, prime)) { loaded = null; return; }
            if (entries.length) loaded.last = entries.at(-1);
            planNextPoll(false);
            if (stale()) return;
            window.rustProxyDashboardHistory?.redraw();
            announce(summary());
            if (latestStatus) renderStatus(latestStatus, false);
        } catch (error) {
            if (id !== generation || request.signal.aborted) return;
            loaded = null; nextDueAt = Date.now() + 30000;
            announce(`${label("localMetricsLoadError", "Cannot read saved history")}: ${error.message}`);
            if (error.status === 401 && typeof lock === "function") lock();
        } finally {
            if (activeRequest === request) activeRequest = null;
            if (id === generation) sync();
        }
    }
    function forceReload() { loaded = null; scheduleReload(); }
    const publicReload = (options = {}) => options?.skipIfFresh ? scheduleReload() : forceReload();
    let resumeStale = false;
    function onVisibility() {
        if (document.hidden) { if (isHistory()) resumeStale = true; return; }
        if (!resumeStale) return;
        resumeStale = false;
        if (isHistory()) forceReload();
    }
    function init() {
        document.addEventListener("visibilitychange", onVisibility);
        window.addEventListener("pageshow", event => { if (event.persisted) { resumeStale = true; onVisibility(); } });
        document.getElementById("overview-history-downsampling")?.addEventListener("click", () => {
            manualOverride = !manual();
            try { localStorage.setItem(modeKey, manualOverride ? "manual" : "auto"); } catch { }
            sync(); forceReload();
        });
        for (const button of document.querySelectorAll("#overview-history-stat button[data-stat]")) button.addEventListener("click", () => {
            if (!stats.includes(button.dataset.stat) || button.dataset.stat === stat) return;
            stat = button.dataset.stat;
            try { localStorage.setItem(statKey, stat); } catch { }
            sync(); forceReload();
        });
        document.getElementById("overview-history-step")?.addEventListener("change", event => {
            const step = Number(event.target.value);
            if (!steps.includes(step)) return;
            stepOverride = step;
            try { localStorage.setItem(stepKey, String(step)); } catch { }
            forceReload();
        });
        sync();
    }
    if (document.readyState === "complete") queueMicrotask(init);
    else document.addEventListener("DOMContentLoaded", init, { once: true });
    return {
        configure, reload: publicReload, rememberLive, recordNow, isReplaying, paintDeferred,
        timestampAt, sampleWindowAt, timelineX, sync,
    };
})();
