window.rustProxyDashboardLayout = (() => {
    const dialog = $("overview-layout-dialog");
    const visibleRoot = $("overview-layout-visible");
    const hiddenRoot = $("overview-layout-hidden");
    const saveButton = $("overview-layout-save");
    const cancelButton = $("overview-layout-cancel");
    const search = $("overview-layout-search");
    const typeFilter = $("overview-layout-type-filter");
    const message = $("overview-layout-message");
    const defaultButton = $("overview-layout-default");
    const resetButton = $("overview-layout-reset");
    const resetConfirm = $("overview-reset-confirm");
    const resetCancel = $("overview-reset-cancel");
    const resetApply = $("overview-reset-apply");
    let draft = null;
    let dragging = null;
    let saving = false;
    let opening = false;

    function initialDraft() {
        const prefs = window.rustProxyPreferences?.current?.() || ADMIN_APPEARANCE_DEFAULTS;
        const order = normalizeDashboardWidgets(prefs.dashboard_widgets);
        return {
            order, hidden: new Set(normalizeHiddenDashboardWidgets(prefs.dashboard_hidden_widgets, prefs.dashboard_widgets)),
            sizes: normalizeDashboardWidgetSizes(prefs.dashboard_widget_sizes)
        };
    }
    function defaultDraft() {
        return {
            order: [...ADMIN_DASHBOARD_WIDGETS],
            hidden: new Set(ADMIN_DEFAULT_HIDDEN_WIDGETS),
            sizes: null,
        };
    }
    function label(id) {
        const widget = ADMIN_DASHBOARD_BY_ID.get(id);
        return widget ? `${t(widget.label_key)}${widget.instance > 1 ? ` #${widget.instance}` : ""}` : id;
    }
    function visibleIds() {
        return dashboardVisualOrder(draft.order, draft.sizes)
            .filter(id => !draft.hidden.has(id));
    }
    function enterFreeLayout() {
        if (draft.sizes === null) {
            draft.order = dashboardVisualOrder(draft.order, null);
            draft.sizes = {};
        }
    }
    function reorderVisible(nextVisible) {
        enterFreeLayout();
        const iter = nextVisible.values();
        draft.order = draft.order.map(id => draft.hidden.has(id) ? id : iter.next().value);
        render();
    }
    function move(id, target, after = false) {
        const next = visibleIds();
        if (id === target || !next.includes(id) || !next.includes(target)) return;
        next.splice(next.indexOf(id), 1);
        next.splice(next.indexOf(target) + (after ? 1 : 0), 0, id);
        reorderVisible(next);
    }
    function nudge(id, direction) {
        const next = visibleIds(), index = next.indexOf(id), other = index + direction;
        if (index < 0 || other < 0 || other >= next.length) return;
        [next[index], next[other]] = [next[other], next[index]];
        reorderVisible(next);
        visibleRoot.querySelector(`[data-preview-widget="${id}"] .overview-layout-up`)?.focus();
    }
    function resize(id, delta) {
        if (!draft) return;
        const widths = dashboardAllowedWidths(id);
        const next = widths[widths.indexOf(dashboardWidgetWidth(id, draft.sizes)) + delta];
        if (next === undefined) return;
        enterFreeLayout();
        if (next === dashboardDefaultWidth(id)) delete draft.sizes[id];
        else draft.sizes[id] = next;
        render();
        visibleRoot.querySelector(`[data-preview-widget="${id}"] .${delta < 0 ? "overview-layout-narrow" : "overview-layout-widen"}`)?.focus();
    }
    function preview(id) {
        const original = document.querySelector(`#panel-overview [data-dashboard-widget="${id}"]`);
        if (!original) return el("article", label(id), "stat");
        if (ADMIN_DASHBOARD_BY_ID.get(id)?.category === "panels") {
            const card = el("article", undefined, "overview-layout-panel-preview");
            card.append(el("strong", label(id)));
            const chart = id === "backend_tiny" || id === "backend_table" ? null : original.querySelector?.("svg");
            if (chart) {
                const graphic = chart.cloneNode(true);
                for (const node of [graphic, ...graphic.querySelectorAll("[id]")]) node.removeAttribute("id");
                graphic.removeAttribute("data-i18n-aria");
                graphic.setAttribute("aria-hidden", "true");
                card.append(graphic);
            }
            const detailKey = ADMIN_DASHBOARD_BY_ID.get(id)?.description_key;
            if (detailKey) card.append(el("small", t(detailKey)));
            card.setAttribute("aria-hidden", "true");
            return card;
        }
        const copy = original.cloneNode(true);
        copy.hidden = false;
        copy.removeAttribute("data-dashboard-widget");
        for (const node of [copy, ...copy.querySelectorAll("[id]")]) node.removeAttribute("id");
        for (const node of copy.querySelectorAll("[aria-labelledby], [aria-describedby]")) {
            node.removeAttribute("aria-labelledby"); node.removeAttribute("aria-describedby");
        }
        copy.classList.add("overview-layout-card-preview");
        copy.setAttribute("aria-hidden", "true");
        return copy;
    }
    function render() {
        if (!draft || !dialog) return;
        const visible = visibleIds();
        const tiles = visible.map((id, index) => {
            const tile = el("div", undefined, "overview-layout-tile");
            tile.dataset.previewWidget = id;
            tile.dataset.dashboardSpan = String(dashboardWidgetWidth(id, draft.sizes));
            if (ADMIN_DASHBOARD_BY_ID.get(id)?.category === "panels") tile.classList.add("is-panel");
            tile.draggable = true;
            tile.setAttribute("role", "listitem");
            tile.setAttribute("aria-label", label(id));
            const toolbar = el("div", undefined, "overview-layout-tile-toolbar");
            const grip = el("span", "⠿", "overview-layout-grip");
            grip.setAttribute("aria-hidden", "true");
            const up = el("button", "←", "quiet overview-layout-up");
            up.type = "button"; up.disabled = index === 0;
            up.setAttribute("aria-label", `${t("moveUp")}: ${label(id)}`);
            up.addEventListener("click", () => nudge(id, -1));
            const down = el("button", "→", "quiet overview-layout-down");
            down.type = "button"; down.disabled = index === visible.length - 1;
            down.setAttribute("aria-label", `${t("moveDown")}: ${label(id)}`);
            down.addEventListener("click", () => nudge(id, 1));
            const hide = el("button", t("overviewLayoutEditorHide"), "quiet overview-layout-hide");
            hide.type = "button";
            hide.setAttribute("aria-label", `${t("overviewLayoutEditorHide")}: ${label(id)}`);
            hide.addEventListener("click", () => { draft.hidden.add(id); render(); });
            const widths = dashboardAllowedWidths(id);
            const width = dashboardWidgetWidth(id, draft.sizes);
            const at = widths.indexOf(width);
            const narrow = el("button", "−", "quiet overview-layout-narrow");
            narrow.type = "button"; narrow.disabled = at <= 0;
            narrow.setAttribute("aria-label", `${t("overviewLayoutNarrow")}: ${label(id)}`);
            narrow.addEventListener("click", () => resize(id, -1));
            const widen = el("button", "+", "quiet overview-layout-widen");
            widen.type = "button"; widen.disabled = at === widths.length - 1;
            widen.setAttribute("aria-label", `${t("overviewLayoutWiden")}: ${label(id)}`);
            widen.addEventListener("click", () => resize(id, 1));
            const widthValue = el("span", `${width}/12`, "overview-layout-width-value");
            widthValue.title = t("overviewLayoutWidth");
            const sizeActions = el("span", undefined, "overview-layout-size-actions");
            sizeActions.append(narrow, widthValue, widen);
            const orderActions = el("span", undefined, "overview-layout-order-actions");
            orderActions.append(up, down, hide);
            const controls = el("span", undefined, "overview-layout-controls");
            controls.append(sizeActions, orderActions);
            toolbar.append(grip, dashboardWidgetTypeBadge(id), controls);
            tile.append(toolbar, preview(id));
            tile.addEventListener("dragstart", event => {
                if (event.target !== tile) return;
                dragging = id;
                event.dataTransfer?.setData("text/plain", id);
                if (event.dataTransfer) event.dataTransfer.effectAllowed = "move";
                tile.classList.add("is-dragging");
            });
            tile.addEventListener("dragover", event => {
                if (!dragging || dragging === id) return;
                event.preventDefault();
                if (event.dataTransfer) event.dataTransfer.dropEffect = "move";
                tile.classList.add("is-drop-target");
            });
            tile.addEventListener("dragleave", () => tile.classList.remove("is-drop-target"));
            tile.addEventListener("drop", event => {
                event.preventDefault();
                tile.classList.remove("is-drop-target");
                if (dragging && dragging !== id) {
                    const startIndex = visibleIds().indexOf(dragging);
                    const targetIndex = visibleIds().indexOf(id);
                    move(dragging, id, startIndex < targetIndex);
                }
                dragging = null;
            });
            tile.addEventListener("dragend", () => { dragging = null; tile.classList.remove("is-dragging", "is-drop-target"); });
            return tile;
        });
        visibleRoot.replaceChildren(...(tiles.length ? tiles : [el("p", t("overviewLayoutEditorEmpty"), "fine")]));
        const query = (search?.value || "").trim().toLocaleLowerCase();
        const docker = window.rustProxyDockerDashboard;
        const hiddenLabel = id => docker?.isDocker?.(id) ? dashboardWidgetBaseLabel(id) : label(id);
        const collapsed = docker?.collapseHidden?.(draft.order.filter(id => draft.hidden.has(id))) || draft.order.filter(id => draft.hidden.has(id));
        const hidden = collapsed.filter(id => (typeFilter?.value === "all" || !typeFilter?.value || dashboardWidgetType(id) === typeFilter.value)
            && (`${hiddenLabel(id)} ${dashboardWidgetTypeLabel(id)}`).toLocaleLowerCase().includes(query));
        const hiddenItems = hidden.map(id => {
            const item = el("div", undefined, "overview-layout-hidden-item");
            item.setAttribute("role", "listitem");
            const name = el("span", hiddenLabel(id));
            const meta = ADMIN_DASHBOARD_BY_ID.get(id)?.description_key;
            if (meta) name.title = t(meta);
            const picker = docker?.agentPicker?.(id);
            const add = el("button", t("overviewLayoutEditorShow"), "outline");
            add.type = "button";
            add.setAttribute("aria-label", `${t("overviewLayoutEditorShow")}: ${hiddenLabel(id)}`);
            add.addEventListener("click", async () => { const slot = docker?.slotFor?.(id, draft.hidden) || id; add.disabled = true; try { await docker?.addWithScope?.(slot, picker); } finally { add.disabled = false; } draft.hidden.delete(slot); render(); });
            item.append(name, dashboardWidgetTypeBadge(id));
            if (picker) item.append(picker);
            item.append(add);
            return item;
        });
        hiddenRoot.replaceChildren(...(hiddenItems.length || query ? hiddenItems : [el("p", t("overviewLayoutEditorHiddenEmpty"), "fine")]));
    }
    async function open() {
        if (dialog?.open || opening || window.rustProxyInlineLayout?.isEditing?.()) return;
        opening = true;
        try { await window.rustProxyPreferences?.load?.(); }
        catch (error) { if (error?.status === 401) { opening = false; return; } }
        opening = false;
        draft = initialDraft();
        dragging = null;
        search.value = "";
        if (typeFilter) typeFilter.value = "all";
        message.textContent = "";
        render();
        dialog.showModal();
        cancelButton.focus();
    }
    function setSaving(value) {
        saving = value;
        for (const control of [saveButton, cancelButton, defaultButton, resetButton, resetCancel, resetApply])
            if (control) control.disabled = value;
    }
    function restoreDefaultPreview() {
        if (saving || !draft) return;
        draft = defaultDraft();
        dragging = null;
        if (search) search.value = "";
        if (typeFilter) typeFilter.value = "all";
        message.textContent = t("overviewLayoutDefaultLoaded");
        render();
    }
    async function resetToDefault() {
        if (saving || !draft) return;
        setSaving(true);
        message.textContent = t("overviewLayoutEditorSaving");
        const defaults = defaultDraft();
        try {
            await window.rustProxyPreferences.update({
                dashboard_widgets: [...defaults.order], dashboard_hidden_widgets: [...defaults.hidden],
                dashboard_widget_sizes: null, dashboard_widget_heights: null,
            });
            resetConfirm.close();
            dialog.close();
            toast(t("overviewLayoutResetSaved"));
        } catch (error) { message.textContent = error.message; }
        finally { setSaving(false); }
    }
    async function save() {
        if (saving || !draft) return;
        setSaving(true);
        message.textContent = t("overviewLayoutEditorSaving");
        try {
            await window.rustProxyPreferences.update({
                dashboard_widgets: [...draft.order], dashboard_hidden_widgets: [...draft.hidden],
                dashboard_widget_sizes: draft.sizes === null ? null : { ...draft.sizes },
            });
            dialog.close();
            toast(t("overviewLayoutEditorSaved"));
        } catch (error) { message.textContent = error.message; }
        finally { setSaving(false); }
    }
    for (const id of ["overview-layout-open", "overview-layout-open-settings"]) $(id)?.addEventListener("click", () => { void open(); });
    cancelButton.addEventListener("click", () => { if (!saving) dialog.close(); });
    saveButton.addEventListener("click", () => { void save(); });
    defaultButton?.addEventListener("click", restoreDefaultPreview);
    resetButton?.addEventListener("click", () => {
        if (!saving && draft && !resetConfirm.open) resetConfirm.showModal();
    });
    resetCancel?.addEventListener("click", () => { if (!saving) resetConfirm.close(); });
    resetApply?.addEventListener("click", () => { void resetToDefault(); });
    resetConfirm?.addEventListener("cancel", event => { if (saving) event.preventDefault(); });
    search.addEventListener("input", render);
    typeFilter?.addEventListener("change", render);
    dialog.addEventListener("cancel", event => { if (saving || resetConfirm.open) event.preventDefault(); });
    dialog.addEventListener("close", () => { draft = null; dragging = null; message.textContent = ""; });
    return { open, refresh: () => { if (dialog.open) render(); } };
})();
