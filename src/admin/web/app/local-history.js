window.rustProxyLocalHistory = (() => {
    const steps = [1, 2, 5, 10, 15, 30, 60, 120, 300, 600, 900, 1800, 3600,
        7200, 14400, 28800, 43200, 86400];
    let configuration = { downsampling: "auto", manual_step_seconds: 60 };
    const modeKey = "rustproxy.overview.historyDownsamplingMode";
    const stepKey = "rustproxy.overview.historyManualStepSeconds";
    let manualOverride = null;
    let stepOverride = null;
    try {
        const storedMode = localStorage.getItem(modeKey);
        if (storedMode === "auto" || storedMode === "manual") manualOverride = storedMode === "manual";
        const storedStep = Number(localStorage.getItem(stepKey));
        if (steps.includes(storedStep)) stepOverride = storedStep;
    } catch { /* Storage can be disabled; controls still work for this session. */ }
    let currentStep = 3;
    let recordFlag = true;
    let lastLoadedAt = 0;
    let replaying = false;
    let replayOwner = 0;
    let generation = 0;
    let loadedSignature = "";
    let cachedEntries = [];
    let activeRequest = null;
    let scheduled = false;
    let timestamps = [];
    const appendTimestamp = (milliseconds, sampleWindow = null) => {
        if (!Number.isFinite(milliseconds)) return;
        timestamps.push({ at: milliseconds, sampleWindow });
        if (timestamps.length > 600) timestamps.splice(0, timestamps.length - 600);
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
            if (!select.options.length) select.replaceChildren(...steps.map(step => {
                const option = document.createElement("option");
                option.value = String(step); option.textContent = duration(step);
                return option;
            }));
            select.value = String(value);
        }
        if (indicator && !enabled) { indicator.hidden = true; indicator.textContent = ""; }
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
        };
        const changed = next.downsampling !== configuration.downsampling ||
            next.manual_step_seconds !== configuration.manual_step_seconds;
        configuration = next;
        if (changed) scheduleReload();
        sync();
    }

    const refreshInterval = () => Math.min(300000, Math.max(15000, currentStep * 1000 / 4));
    function mergeEntries(previous, updates, step, seconds, now = Date.now() / 1000) {
        const cutoff = now - seconds;
        const buckets = new Map();
        for (const entry of [...previous, ...updates]) {
            if (!Number.isSafeInteger(entry?.at) || entry.at < cutoff || !entry.status?.metrics) continue;
            const key = Math.floor(entry.at / step);
            if (!buckets.has(key) || buckets.get(key).at < entry.at) buckets.set(key, entry);
        }
        return [...buckets.values()].sort((a, b) => a.at - b.at).slice(-600);
    }
    function rememberLive() {
        if (!isHistory()) { recordFlag = true; timestamps = []; return; }
        if (replaying) return;
        recordFlag = false;
        if (typeof authenticated === "undefined" || !authenticated ||
            typeof currentPanel === "undefined" || currentPanel !== "overview" ||
            activeRequest || scheduled) return;
        if (!loadedSignature || Date.now() - lastLoadedAt >= refreshInterval())
            scheduleReload();
    }
    const recordNow = () => recordFlag;
    const beginReplaySample = (at, status) => {
        recordFlag = true;
        appendTimestamp(at * 1000, status?.sample_window ?? null);
    };
    const isReplaying = () => replaying;
    function announce(text) {
        const indicator = document.getElementById("overview-history-indicator");
        if (indicator) { indicator.textContent = text; indicator.hidden = !isHistory(); }
    }
    async function reload({ skipIfFresh = false } = {}) {
        const id = ++generation;
        activeRequest?.abort();
        activeRequest = null;
        if (!isHistory()) {
            const hadHistory = loadedSignature !== "";
            loadedSignature = ""; cachedEntries = []; replaying = false; replayOwner = 0;
            timestamps = [];
            currentStep = 3; recordFlag = true; lastLoadedAt = 0;
            if (typeof rustProxyRateSampling !== "undefined") rustProxyRateSampling.replay(null);
            sync();
            if (hadHistory && typeof latestStatus !== "undefined") {
                window.rustProxyDashboardHistory?.reset?.();
                if (latestStatus) renderStatus(latestStatus, false);
            }
            return;
        }
        recordFlag = false;
        sync();
        if (typeof authenticated === "undefined" || !authenticated || !envelope ||
            typeof currentPanel === "undefined" || currentPanel !== "overview" ||
            typeof latestStatus === "undefined" || !latestStatus) return;
        const seconds = window.rustProxyOverviewSamples.getRange();
        const step = manual() ? selectedStep() : 0;
        const signature = `${seconds}:${step}`;
        if (skipIfFresh && signature === loadedSignature &&
            Date.now() - lastLoadedAt < refreshInterval()) return;
        announce(label("localMetricsLoading", "Loading saved history…"));
        lastLoadedAt = Date.now();
        const request = new AbortController();
        activeRequest = request;
        try {
            const reuse = signature === loadedSignature && cachedEntries.length > 0;
            const url = `/api/metrics/local/history?seconds=${seconds}&step=${step}&view=overview`;
            let result = await api(url + (reuse ? `&after=${cachedEntries.at(-1).at}` : ""),
                { signal: request.signal });
            if (id !== generation || !isHistory() || currentPanel !== "overview") return;
            if (reuse && Number(result.step_seconds) !== currentStep) {
                result = await api(url, { signal: request.signal });
                if (id !== generation || !isHistory() || currentPanel !== "overview") return;
            }
            const interval = Number(result.step_seconds) || 3;
            const updates = Array.isArray(result.samples) ? result.samples : [];
            const nextEntries = mergeEntries(
                reuse && interval === currentStep ? cachedEntries : [], updates, interval, seconds);
            const entriesChanged = nextEntries.length !== cachedEntries.length || nextEntries.some((entry, i) => entry !== cachedEntries[i]);
            const appendOnly = reuse && interval === currentStep && nextEntries.length > cachedEntries.length &&
                cachedEntries.every((entry, i) => nextEntries[i] === entry);
            const replayFrom = appendOnly ? cachedEntries.length : 0;
            const precedingAt = appendOnly ? cachedEntries.at(-1).at : null;
            cachedEntries = nextEntries;
            loadedSignature = signature;
            currentStep = interval;
            if (!entriesChanged) {
                announce(cachedEntries.length ? `${cachedEntries.length} ${label("localMetricsPoints", "points")} · ${duration(interval)} ${label("localMetricsHistoryStep", "history")}`
                    : label("localMetricsNoData", "No saved history yet"));
                return;
            }
            const history = window.rustProxyDashboardHistory;
            if (!history) return;
            replaying = true;
            replayOwner = id;
            if (!appendOnly) {
                timestamps = [];
                history.reset();
            }
            const baseAt = Date.now(), baseClock = performance.now();
            let earlier = precedingAt;
            try {
                for (let index = replayFrom; index < cachedEntries.length; index++) {
                    if (id !== generation || !isHistory() || currentPanel !== "overview") return;
                    const entry = cachedEntries[index];
                    const at = Number(entry.at);
                    if (!Number.isFinite(at) || !entry.status?.metrics) continue;
                    const clock = baseClock - (baseAt - at * 1000);
                    const distance = earlier === null ? interval : Math.max(1, at - earlier);
                    earlier = at;
                    rustProxyRateSampling.replay(clock, distance);
                    beginReplaySample(at, entry.status);
                    const status = { ...entry.status, revision: latestStatus?.revision ?? entry.status.revision };
                    history.replay(status);
                }
            } finally {
                if (replayOwner === id) {
                    rustProxyRateSampling.replay(null);
                    replaying = false;
                    replayOwner = 0;
                    recordFlag = false;
                }
            }
            if (id !== generation || !isHistory() || currentPanel !== "overview") return;
            history.redraw();
            announce(cachedEntries.length ? `${timestamps.length} ${label("localMetricsPoints", "points")} · ${duration(interval)} ${label("localMetricsHistoryStep", "history")}`
                : label("localMetricsNoData", "No saved history yet"));
            if (latestStatus) renderStatus(latestStatus, false);
        } catch (error) {
            if (id !== generation || request.signal.aborted) return;
            announce(`${label("localMetricsLoadError", "Cannot read saved history")}: ${error.message}`);
            if (error.status === 401 && typeof lock === "function") lock();
        } finally {
            if (activeRequest === request) activeRequest = null;
            if (id === generation) sync();
        }
    }
    function init() {
        document.getElementById("overview-history-downsampling")?.addEventListener("click", () => {
            manualOverride = !manual();
            try { localStorage.setItem(modeKey, manualOverride ? "manual" : "auto"); } catch { }
            sync(); scheduleReload();
        });
        document.getElementById("overview-history-step")?.addEventListener("change", event => {
            const step = Number(event.target.value);
            if (!steps.includes(step)) return;
            stepOverride = step;
            try { localStorage.setItem(stepKey, String(step)); } catch { }
            scheduleReload();
        });
        sync();
    }
    if (document.readyState === "complete") queueMicrotask(init);
    else document.addEventListener("DOMContentLoaded", init, { once: true });
    return { configure, reload, rememberLive, recordNow, isReplaying, timestampAt, sampleWindowAt, timelineX, sync };
})();
