window.rustProxyLocalHistory = (() => {
    const steps = [1, 2, 5, 10, 15, 30, 60, 120, 300, 600, 900, 1800, 3600,
        7200, 14400, 28800, 43200, 86400];
    let configuration = { downsampling: "auto", manual_step_seconds: 60 };
    let manualOverride = null;
    let stepOverride = null;
    let currentStep = 3;
    let recordFlag = true;
    let lastLoadedAt = 0;
    let replaying = false;
    let replayOwner = 0;
    let generation = 0;
    let loadedSignature = "";
    let lastRecordedAt = null;
    let scheduled = false;
    // Real wall-clock timestamps of the Overview samples (up to 600 entries).
    // Chart series use a common history stream; shorter series align to its end.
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
        if (changed) { manualOverride = null; stepOverride = null; scheduleReload(); }
        sync();
    }
    function rememberLive() {
        if (!isHistory()) { recordFlag = true; timestamps = []; return; }
        if (replaying) { recordFlag = false; return; }
        recordFlag = true;
        appendTimestamp(Date.now());
        const activeRange = window.rustProxyOverviewSamples.getRange();
        const refreshAfter = Math.min(8 * 60 * 1000, Math.max(15000, activeRange * 1000 / 3));
        if (loadedSignature && !scheduled && Date.now() - lastLoadedAt >= refreshAfter)
            scheduleReload();
        if (typeof authenticated !== "undefined" && authenticated &&
            typeof currentPanel !== "undefined" && currentPanel === "overview" &&
            !loadedSignature) scheduleReload();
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
    async function reload() {
        const id = ++generation;
        if (!isHistory()) {
            const hadHistory = loadedSignature !== "";
            loadedSignature = ""; replaying = false; replayOwner = 0; lastRecordedAt = null;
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
        sync();
        if (typeof authenticated === "undefined" || !authenticated || !envelope ||
            typeof currentPanel === "undefined" || currentPanel !== "overview" ||
            typeof latestStatus === "undefined" || !latestStatus) return;
        const seconds = window.rustProxyOverviewSamples.getRange();
        const step = manual() ? selectedStep() : 0;
        const signature = `${seconds}:${step}`;
        announce(label("localMetricsLoading", "Loading saved history…"));
        lastLoadedAt = Date.now();
        try {
            const result = await api(`/api/metrics/local/history?seconds=${seconds}&step=${step}`);
            if (id !== generation || !isHistory() || currentPanel !== "overview") return;
            const entries = Array.isArray(result.samples) ? result.samples : [];
            const interval = Number(result.step_seconds) || 3;
            const history = window.rustProxyDashboardHistory;
            if (!history) return;
            replaying = true;
            replayOwner = id;
            loadedSignature = signature;
            currentStep = interval;
            lastRecordedAt = null;
            timestamps = [];
            history.reset();
            const baseAt = Date.now(), baseClock = performance.now();
            let earlier = null;
            try {
                for (let index = 0; index < entries.length; index++) {
                    if (id !== generation || !isHistory() || currentPanel !== "overview") return;
                    const entry = entries[index];
                    const at = Number(entry.at);
                    if (!Number.isFinite(at) || !entry.status?.metrics) continue;
                    const clock = baseClock - (baseAt - at * 1000);
                    const distance = earlier === null ? interval : Math.max(1, at - earlier);
                    earlier = at;
                    rustProxyRateSampling.replay(clock, distance);
                    beginReplaySample(at, entry.status);
                    const status = { ...entry.status, revision: latestStatus?.revision ?? entry.status.revision };
                    history.replay(status);
                    if (index % 16 === 15) await new Promise(resolve => setTimeout(resolve, 0));
                }
            } finally {
                if (replayOwner === id) {
                    rustProxyRateSampling.replay(null);
                    replaying = false;
                    replayOwner = 0;
                    recordFlag = true;
                }
            }
            if (id !== generation || !isHistory() || currentPanel !== "overview") return;
            history.redraw();
            lastRecordedAt = earlier;
            announce(entries.length ? `${entries.length} ${label("localMetricsPoints", "points")} · ${duration(interval)} ${label("localMetricsHistoryStep", "history")} + live`
                : label("localMetricsNoData", "No saved history yet"));
            if (latestStatus) renderStatus(latestStatus, false);
        } catch (error) {
            if (id !== generation) return;
            loadedSignature = signature;
            announce(`${label("localMetricsLoadError", "Cannot read saved history")}: ${error.message}`);
            if (error.status === 401 && typeof lock === "function") lock();
        } finally {
            if (id === generation) sync();
        }
    }
    function init() {
        document.getElementById("overview-history-downsampling")?.addEventListener("click", () => {
            manualOverride = !manual();
            sync(); scheduleReload();
        });
        document.getElementById("overview-history-step")?.addEventListener("change", event => {
            const step = Number(event.target.value);
            if (!steps.includes(step)) return;
            stepOverride = step; scheduleReload();
        });
        sync();
    }
    if (document.readyState === "complete") queueMicrotask(init);
    else document.addEventListener("DOMContentLoaded", init, { once: true });
    return { configure, reload, rememberLive, recordNow, isReplaying, timestampAt, sampleWindowAt, sync };
})();
