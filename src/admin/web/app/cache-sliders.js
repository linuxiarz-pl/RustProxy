// Range sliders with recommended zones for numeric cache settings (HOT memory and COLD tier).
// The number input stays the source of truth (saved, validated, editable inline); the slider only
// writes to it and dispatches "input", so dirty tracking and preset badges keep working.
window.rustProxyCacheSliders = (() => {
    const STEPS = 1000;
    const memoryPresets = () => {
        const detected = typeof effectiveCacheMemory === "function" ? effectiveCacheMemory() : null;
        if (!detected || detected.bytes < 256 * 1048576) return null;
        return Object.fromEntries(CACHE_MEMORY_PRESETS.map(kind => [kind, cachePresetValues(kind, detected.bytes)]));
    };
    const coldPresets = () => {
        const bytes = typeof effectiveCacheMemory === "function" ? effectiveCacheMemory()?.bytes : undefined;
        const transient = Number($("cache-transient-memory")?.value);
        return Object.fromEntries(CACHE_COLD_PRESETS.map(kind => [kind, cacheColdPresetValues(kind, bytes, transient)]));
    };
    const usableMiB = () => {
        const detected = typeof effectiveCacheMemory === "function" ? effectiveCacheMemory() : null;
        return detected ? Math.round(cacheUsableMiB(detected.bytes / 1048576)) : null;
    };
    // zone: [low, high] of the recommended range, warn: value above which the setting is risky.
    const fromMemory = (field, unitMax) => context => {
        const p = context.memory; if (!p) return { max: unitMax?.(context) };
        return {
            recommended: p.recommended[field], zone: [p.conservative[field], p.performance[field]],
            warn: p.dedicated[field], max: unitMax?.(context),
            marks: CACHE_MEMORY_PRESETS.map(kind => ({ value: p[kind][field], label: cacheMemoryPresetName(kind) })),
        };
    };
    const fromCold = field => context => {
        const p = context.cold;
        return {
            recommended: p.recommended[field], zone: [p.light[field], p.large[field]].sort((a, b) => a - b),
            marks: CACHE_COLD_PRESETS.map(kind => ({ value: p[kind][field], label: cacheColdPresetName(kind) })),
        };
    };
    const fixed = (recommended, zone, warn) => () => ({ recommended, zone, warn, marks: [{ value: recommended, label: t("cachePresetRecommended") }] });
    const FIELDS = [
        { id: "cache-memory", unit: "MiB", min: 16, spec: fromMemory("hot", c => c.usable) },
        { id: "cache-transient-memory", unit: "MiB", min: 16, spec: fromMemory("transient", c => c.usable ? Math.min(c.usable, 8192) : 8192) },
        { id: "cache-object", unit: "KiB", min: 64, spec: fromMemory("objectKiB", () => Math.max(1024, Number($("cache-transient-memory")?.value) * 1024 || 0)) },
        { id: "cache-entries", unit: "", min: 1024, spec: fromMemory("entries") },
        { id: "cache-eviction-limit", unit: "", min: 1, max: 4096, spec: fromMemory("eviction") },
        { id: "cache-auto-trim-after", unit: "s", min: 10, max: 86400, spec: fixed(300, [120, 3600]) },
        { id: "cache-auto-trim-target", unit: "%", min: 50, max: 95, linear: true, spec: fixed(80, [70, 90]) },
        { id: "cache-ttl", unit: "s", min: 60, max: 604800, spec: fixed(86400, [3600, 604800]) },
        { id: "cache-cold-bytes", unit: "MiB", min: 64, max: 1048576, spec: fromCold("diskMiB") },
        { id: "cache-cold-entries", unit: "", min: 1000, spec: fromCold("entries") },
        { id: "cache-cold-after", unit: "s", min: 5, max: 86400, spec: fromCold("after") },
        { id: "cache-cold-max-hot", unit: "s", min: 60, max: 2592000, spec: fixed(3600, [900, 86400]) },
        { id: "cache-cold-gc-interval", unit: "s", min: 5, max: 3600, spec: fromCold("gcInterval") },
        { id: "cache-cold-gc-max-delete", unit: "", min: 1, spec: fromCold("gcDelete") },
        { id: "cache-cold-queue-bytes", unit: "MiB", min: 1, spec: context => ({
            ...fromCold("queue")(context), max: Math.max(8, Number($("cache-transient-memory")?.value) || 0),
            warn: Number($("cache-transient-memory")?.value) || undefined,
        }) },
    ];
    const mounted = new Map();
    const finite = value => Number.isFinite(value) && value > 0 ? value : null;
    function nice(value, linear) {
        if (linear || value < 100) return Math.round(value);
        const magnitude = 10 ** (Math.floor(Math.log10(value)) - 1);
        return Math.round(value / magnitude) * magnitude;
    }
    function bounds(field, input, spec) {
        const min = Math.max(field.min, Number(input.min) || 0);
        const attrMax = finite(Number(input.max));
        const marks = (spec.marks || []).map(mark => mark.value).filter(finite);
        let max = field.max ?? spec.max ?? null;
        if (!finite(max)) max = Math.max(...marks, min * 64) * 2;
        if (attrMax) max = Math.min(max, attrMax);
        const current = Number(input.value);
        if (finite(current) && current > max) max = attrMax ? Math.min(attrMax, current) : current;
        return { min, max: Math.max(max, min + 1) };
    }
    const toPosition = (value, b, linear) => {
        const v = Math.min(b.max, Math.max(b.min, value));
        const ratio = linear ? (v - b.min) / (b.max - b.min) : Math.log(v / b.min) / Math.log(b.max / b.min);
        return Math.round(ratio * STEPS);
    };
    const fromPosition = (position, b, linear) => {
        const ratio = position / STEPS;
        return linear ? b.min + ratio * (b.max - b.min) : b.min * (b.max / b.min) ** ratio;
    };
    const format = (value, unit) => {
        if (unit === "s") return value >= 86400 && value % 3600 === 0 ? `${fmt(value / 86400, 1)} d` : value >= 3600 && value % 60 === 0 ? `${fmt(value / 3600, 1)} h` : value >= 60 && value % 60 === 0 ? `${value / 60} min` : `${value} s`;
        if (unit === "MiB") return value >= 1024 ? `${fmt(value / 1024, 1)} GiB` : `${fmt(value, 0)} MiB`;
        if (unit === "KiB") return value >= 1024 ? `${fmt(value / 1024, 1)} MiB` : `${fmt(value, 0)} KiB`;
        return `${Number(value).toLocaleString()}${unit ? ` ${unit}` : ""}`;
    };
    function mount(field) {
        const input = $(field.id); if (!input || mounted.has(field.id)) return mounted.get(field.id);
        const row = el("div", undefined, "cache-slider-row");
        const range = el("input"); range.type = "range"; range.min = "0"; range.max = String(STEPS); range.step = "1";
        range.className = "cache-slider";
        const label = document.querySelector(`label[for="${field.id}"]`);
        if (label) range.setAttribute("aria-label", label.textContent.trim());
        const marks = el("div", undefined, "cache-slider-marks");
        const track = el("div", undefined, "cache-slider-track"); track.append(range, marks);
        input.classList.add("cache-slider-number");
        input.before(row); row.append(track, input);
        const hint = el("div", undefined, "cache-slider-hint");
        row.after(hint);
        const state = { input, range, marks, hint, bounds: null, spec: null };
        range.addEventListener("input", () => {
            if (!state.bounds) return;
            let value = nice(fromPosition(Number(range.value), state.bounds, field.linear), field.linear);
            value = Math.min(state.bounds.max, Math.max(state.bounds.min, value));
            const snap = (state.spec?.marks || []).find(mark => Math.abs(toPosition(mark.value, state.bounds, field.linear) - Number(range.value)) <= 8);
            if (snap) value = snap.value;
            if (String(value) === input.value) return;
            input.value = String(value);
            input.dispatchEvent(new Event("input", { bubbles: true }));
            input.dispatchEvent(new Event("change", { bubbles: true }));
        });
        input.addEventListener("input", () => paint(field, state));
        new MutationObserver(() => paint(field, state)).observe(input, { attributes: true, attributeFilter: ["disabled"] });
        mounted.set(field.id, state);
        return state;
    }
    function paint(field, state) {
        const { input, range, marks, hint } = state;
        const spec = state.spec || {}, b = state.bounds; if (!b) return;
        const value = Number(input.value);
        range.value = String(finite(value) ? toPosition(value, b, field.linear) : 0);
        range.disabled = input.disabled;
        const pct = value => `${toPosition(value, b, field.linear) / STEPS * 100}%`;
        if (spec.zone && spec.zone.every(finite)) {
            range.style.setProperty("--zone-start", pct(spec.zone[0])); range.style.setProperty("--zone-end", pct(spec.zone[1]));
        } else { range.style.setProperty("--zone-start", "0%"); range.style.setProperty("--zone-end", "0%"); }
        range.style.setProperty("--warn-start", finite(spec.warn) ? pct(spec.warn) : "100%");
        let level = "ok";
        if (finite(spec.warn) && value > spec.warn) level = "warn";
        else if (spec.zone && finite(value) && (value < spec.zone[0] || value > spec.zone[1])) level = "outside";
        range.dataset.level = level;
        hint.dataset.level = level;
        hint.textContent = finite(spec.recommended)
            ? `${t("cacheSliderRecommended")}: ${format(spec.recommended, field.unit)}${spec.zone?.every(finite) ? ` · ${t("cacheSliderRange")} ${format(spec.zone[0], field.unit)}–${format(spec.zone[1], field.unit)}` : ""}${level === "warn" ? ` · ${t("cacheSliderAbove")}` : ""}`
            : "";
        const signature = JSON.stringify([spec.marks, spec.recommended, b, input.disabled]);
        if (state.signature === signature) return;
        state.signature = signature;
        marks.replaceChildren(...(spec.marks || []).filter(mark => finite(mark.value)).map(mark => {
            const button = el("button", undefined, "cache-slider-mark"); button.type = "button"; button.dataset.uiIconName = "none";
            button.style.left = pct(mark.value); button.title = `${mark.label}: ${format(mark.value, field.unit)}`;
            button.setAttribute("aria-label", button.title); button.disabled = input.disabled;
            if (mark.value === spec.recommended) button.classList.add("is-recommended");
            button.addEventListener("click", () => {
                input.value = String(mark.value);
                input.dispatchEvent(new Event("input", { bubbles: true }));
                input.dispatchEvent(new Event("change", { bubbles: true }));
            });
            return button;
        }));
    }
    function refresh() {
        const context = { memory: memoryPresets(), cold: coldPresets(), usable: usableMiB() };
        for (const field of FIELDS) {
            const state = mount(field); if (!state) continue;
            state.spec = field.spec(context) || {};
            state.bounds = bounds(field, state.input, state.spec);
            paint(field, state);
        }
    }
    return { refresh };
})();
