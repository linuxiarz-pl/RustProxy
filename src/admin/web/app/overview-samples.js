window.rustProxyOverviewSamples = (() => {
    const allowed = new Set([60, 120, 300, 600]);
    const storageKey = "rustproxy.overview.liveChartSamples";
    const factory = typeof ADMIN_DASHBOARD_DEFAULTS === "object" ? Number(ADMIN_DASHBOARD_DEFAULTS.overview_samples) : 60;
    let saved = allowed.has(factory) ? factory : 60;
    try {
        const stored = Number(localStorage.getItem(storageKey));
        if (allowed.has(stored)) saved = stored;
    } catch { /* Private browsing or storage policy: temporary selection still works. */ }
    let limit = saved;
    const callbacks = new Set();
    let confirmationTimer = null;
    const getLimit = () => limit;
    const trim = array => {
        if (Array.isArray(array) && array.length > limit) array.splice(0, array.length - limit);
        return array;
    };
    // The status is shown only for a temporary choice, a storage problem or briefly after saving.
    function sync(messageKey = limit === saved ? null : "overviewSamplesTemporary", confirmation = false) {
        const select = document.getElementById("overview-live-samples");
        if (select) select.value = String(limit);
        const state = document.getElementById("overview-samples-state");
        if (state) {
            clearTimeout(confirmationTimer);
            if (messageKey) {
                state.dataset.i18n = messageKey;
                state.textContent = t(messageKey);
                state.style.visibility = "visible";
            } else {
                state.style.visibility = "hidden";
            }
            if (confirmation) confirmationTimer = setTimeout(() => { state.style.visibility = "hidden"; }, 2500);
        }
        const save = document.getElementById("overview-samples-save");
        if (save) save.disabled = limit === saved;
    }
    function setLimit(value, persist = false) {
        const count = Number(value);
        if (!allowed.has(count)) return false;
        if (persist) {
            try {
                localStorage.setItem(storageKey, String(count));
                saved = count;
            } catch {
                const changed = count !== limit;
                limit = count;
                if (changed) for (const callback of callbacks) callback(limit);
                sync("overviewSamplesStorageUnavailable");
                return false;
            }
        }
        const changed = count !== limit;
        limit = count;
        if (changed) for (const callback of callbacks) callback(limit);
        if (persist) sync("overviewSamplesSaved", true); else sync();
        return true;
    }
    function init() {
        const select = document.getElementById("overview-live-samples");
        const save = document.getElementById("overview-samples-save");
        select?.addEventListener("change", () => setLimit(select.value));
        save?.addEventListener("click", () => setLimit(select.value, true));
        sync();
    }
    if (document.readyState !== "complete") document.addEventListener("DOMContentLoaded", init, { once: true });
    else queueMicrotask(init);
    return { getLimit, trim, setLimit, onChange: callback => callbacks.add(callback) };
})();
