const rustProxyRateSampling = (() => {
    let generation = 0;
    let historyAt = null;
    let historyInterval = 3;
    const now = () => historyAt === null ? performance.now() : historyAt;
    function replay(at, intervalSeconds = 3) { historyAt = at; historyInterval = Math.max(1, intervalSeconds); }
    const pause = () => { generation += 1; };
    document.addEventListener?.("visibilitychange", () => { if (document.hidden) pause(); });
    window.addEventListener?.("pagehide", pause);
    function cadence(key) {
        if (historyAt !== null) return historyInterval;
        const value = window.rustProxyRefresh?.current?.()?.[key];
        const fallback = key === "cache_seconds" ? 5 : 3;
        return Number.isFinite(value) && value > 0 ? value : fallback;
    }
    function stamp(at) { return { at, generation }; }
    function continuous(previous, at, intervalSeconds = 3) {
        const seconds = Number.isFinite(intervalSeconds) && intervalSeconds > 0 ? intervalSeconds : 3;
        const live = historyAt === null;
        return Boolean(previous && (!live || (!document.hidden && previous.generation === generation)) &&
            Number.isFinite(at) && Number.isFinite(previous.at) && at > previous.at &&
            at - previous.at <= Math.max(10000, seconds * 3000));
    }
    function difference(previous, values, at, intervalSeconds = 3) {
        if (previous && previous.generation === generation && Number.isFinite(at) &&
            Number.isFinite(previous.at) && at >= previous.at && at - previous.at < 250) {
            return { next: previous, deltas: null, seconds: null, rapid: true };
        }
        const next = { ...stamp(at), values: [...values] };
        if (!continuous(previous, at, intervalSeconds) ||
            values.some((value, i) => !Number.isFinite(value) || value < 0 ||
                !Number.isFinite(previous.values[i]) || value < previous.values[i])) {
            return { next, deltas: null, seconds: null };
        }
        return { next, deltas: values.map((value, i) => value - previous.values[i]),
            seconds: (at - previous.at) / 1000 };
    }
    return { cadence, stamp, continuous, difference, now, replay };
})();
