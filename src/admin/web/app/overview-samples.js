// The legacy sample-count preference remains unchanged when disk history is off.
// With history on the same picker selects a time window; in-memory charts are
// bounded to 600 points irrespective of the selected retention period.
window.rustProxyOverviewSamples = (() => {
    const allowed = new Set([60, 120, 300, 600]);
    const storageKey = "rustproxy.overview.liveChartSamples";
    const rangeKey = "rustproxy.overview.historyRangeSeconds";
    const factory = typeof ADMIN_DASHBOARD_DEFAULTS === "object" ? Number(ADMIN_DASHBOARD_DEFAULTS.overview_samples) : 60;
    let preference = allowed.has(factory) ? factory : 60;
    let range = 600;
    let historyEnabled = false;
    let retention = 86400;
    // Points in the loaded history window; every chart trims to this so new
    // buckets slide the window instead of growing it.
    let historyLimit = 600;
    try {
        const stored = Number(localStorage.getItem(storageKey));
        if (allowed.has(stored)) preference = stored;
        const savedRange = Number(localStorage.getItem(rangeKey));
        if (Number.isInteger(savedRange) && savedRange >= 60) range = savedRange;
    } catch { /* localStorage may be unavailable */ }
    const callbacks = new Set();
    const getLimit = () => historyEnabled ? historyLimit : preference;
    const setHistoryLimit = value => {
        const next = Math.trunc(Number(value));
        historyLimit = Number.isFinite(next) ? Math.min(600, Math.max(2, next)) : 600;
    };
    const getPreference = () => preference;
    const getRange = () => historyEnabled ? range : preference;
    const isHistory = () => historyEnabled;
    const trim = array => {
        if (Array.isArray(array) && array.length > getLimit()) array.splice(0, array.length - getLimit());
        return array;
    };
    const duration = seconds => {
        if (seconds < 3600) return `${seconds / 60} min`;
        if (seconds < 86400) return `${seconds / 3600} h`;
        return `${seconds / 86400} d`;
    };
    const defaultOptions = [60, 120, 300, 600];
    const ranges = [60, 120, 300, 600, 900, 1800, 3600, 10800, 21600, 43200,
        86400, 172800, 259200, 604800, 1209600, 2592000, 7776000, 15552000, 31536000];
    function sync() {
        const select = document.getElementById("overview-live-samples");
        if (!select) return;
        const list = historyEnabled
            ? [...new Set([...ranges.filter(n => n <= retention), retention])].sort((a, b) => a - b)
            : defaultOptions;
        const key = `${historyEnabled}:${retention}`;
        if (select.dataset.optionsKey !== key) {
            select.replaceChildren(...list.map(value => {
                const option = document.createElement("option");
                option.value = String(value);
                option.textContent = historyEnabled ? duration(value) : String(value);
                return option;
            }));
            select.dataset.optionsKey = key;
        }
        if (historyEnabled && !list.includes(range)) range = list.filter(n => n <= range).at(-1) || list[0];
        select.value = String(historyEnabled ? range : preference);
        const label = select.closest("label")?.querySelector("span");
        if (label) { label.dataset.i18n = historyEnabled ? "localMetricsWindow" : "liveChartSamples";
            label.textContent = typeof t === "function" ? t(label.dataset.i18n) : (historyEnabled ? "Range" : "Samples"); }
        const button = document.getElementById("overview-history-downsampling");
        if (button) button.hidden = !historyEnabled;
    }
    function emit() { for (const callback of callbacks) callback(getLimit()); }
    function setLimit(value, persist = false) {
        const count = Number(value);
        if (!allowed.has(count)) return false;
        const changed = count !== preference;
        preference = count;
        if (persist) {
            try { localStorage.setItem(storageKey, String(count)); }
            catch { if (typeof toast === "function") toast(t("overviewSamplesStorageUnavailable"), true); }
        }
        if (changed && !historyEnabled) emit();
        sync();
        return true;
    }
    function setRange(value, persist = true) {
        const next = Number(value);
        if (!historyEnabled || !Number.isInteger(next) || next < 60 || next > retention) return false;
        const changed = next !== range;
        range = next;
        if (persist) { try { localStorage.setItem(rangeKey, String(next)); } catch { } }
        sync();
        if (changed) window.rustProxyLocalHistory?.reload?.();
        return true;
    }
    function configure(settings = {}) {
        const enabled = settings.enabled === true;
        const max = Math.min(31536000, Math.max(3600, (Number(settings.retention_hours) || 24) * 3600));
        const changed = enabled !== historyEnabled || max !== retention;
        historyEnabled = enabled;
        retention = max;
        if (range > retention) range = retention;
        sync();
        if (changed) {
            emit();
            window.rustProxyLocalHistory?.reload?.();
        }
    }
    function init() {
        const select = document.getElementById("overview-live-samples");
        select?.addEventListener("change", () => {
            if (historyEnabled) setRange(select.value);
            else setLimit(select.value, true);
        });
        sync();
    }
    if (document.readyState !== "complete") document.addEventListener("DOMContentLoaded", init, { once: true });
    else queueMicrotask(init);
    return { getLimit, setHistoryLimit, getPreference, getRange, isHistory, trim, setLimit, setRange, configure,
        onChange: callback => callbacks.add(callback), sync };
})();
