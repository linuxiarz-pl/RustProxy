"use strict";
(() => {
    let sourceUiRef = null, job = null, pending = false, loading = false, renewalLogs = {}, resetIssueFormJob = null, runtimeAvailable = true;
    const keyChangeDrafts = new Map();
    const keyAlgorithm = cert => {
        const actual = typeof certificateInventory !== "undefined" ? certificateInventory.get(cert.id)?.key_algorithm : null;
        const configured = cert.issuer?.certificate_key_type;
        const choice = actual === "ECDSA P-256" ? "ecdsa_p256" : actual === "ECDSA P-384" ? "ecdsa_p384" : actual === "RSA 2048" ? "rsa_2048" : (!actual ? configured : null);
        return { actual: actual || (configured === "ecdsa_p384" ? "ECDSA P-384" : configured === "ecdsa_p256" ? "ECDSA P-256" : configured === "rsa_2048" ? "RSA 2048" : t("certificateKeyUnknown")), choice };
    };
    const picker = $("certificate-provider");
    // Suggest the certificate ID from the first requested SAN, but allow a
    // deliberate manual ID and avoid IDs already present in the TLS store.
    function attachAcmeCertificateId() {
        window.rustProxyAutoId.attach($("acme-name"), {
            elements: [$("acme-domains")],
            text: () => $("acme-domains").value.split(/[\n,]/).map(value => value.trim()).find(Boolean) || "",
            taken: () => (envelope?.config.tls?.certificates || []).map(cert => cert.id)
        }).refresh();
    }
    attachAcmeCertificateId();
    const secrets = ["acme-secret", "acme-cf-token", "acme-ovh-application-key", "acme-ovh-application-secret", "acme-ovh-consumer-key"];
    const tabs = [...document.querySelectorAll("[data-certificate-tab]")];
    const requested = typeof location !== "undefined" && location.pathname === "/tls" ? new URLSearchParams(location.search).get("tab") : null;
    let activeTab = tabs.some(button => button.dataset.certificateTab === requested) ? requested : "installed";

    function syncLocation() {
        if (typeof location === "undefined" || location.pathname !== "/tls" || !["http:", "https:"].includes(location.protocol)) return;
        const url = new URL(location.href); url.search = ""; url.searchParams.set("tab", activeTab);
        history.replaceState({ ...(history.state || {}), panel: "tls", certificateTab: activeTab }, "", `${url.pathname}${url.search}${url.hash}`);
    }
    function selectTab(name, focus = false, persist = true) {
        if (!tabs.some(button => button.dataset.certificateTab === name)) return;
        activeTab = name;
        for (const button of tabs) {
            const selected = button.dataset.certificateTab === name;
            button.setAttribute("aria-selected", String(selected)); button.tabIndex = selected ? 0 : -1;
            if (selected && focus) button.focus();
        }
        document.querySelectorAll("[data-certificate-page]").forEach(page => { page.hidden = page.dataset.certificatePage !== name; });
        syncRuntimeVisibility();
        if (persist) syncLocation();
    }
    for (const button of tabs) {
        button.addEventListener("click", () => selectTab(button.dataset.certificateTab));
        button.addEventListener("keydown", event => {
            const index = tabs.indexOf(button); let next;
            if (event.key === "ArrowRight" || event.key === "ArrowDown") next = (index + 1) % tabs.length;
            else if (event.key === "ArrowLeft" || event.key === "ArrowUp") next = (index + tabs.length - 1) % tabs.length;
            else if (event.key === "Home") next = 0;
            else if (event.key === "End") next = tabs.length - 1;
            else return;
            event.preventDefault(); selectTab(tabs[next].dataset.certificateTab, true);
        });
    }

    function syncRuntimeVisibility() { const card = $("acme-runtime-card"); if (card) card.hidden = activeTab !== "generate" && card.dataset.state !== "unavailable"; }
    const clearSecrets = () => { for (const id of secrets) $(id).value = ""; };
    function resetIssueForm() {
        $("acme-form").reset();
        attachAcmeCertificateId();
        $("acme-environment").value = "production";
        $("acme-confirm-production").required = true;
        clearSecrets();
        syncProvider();
    }
    function syncSubmitState() {
        $("acme-submit").disabled = pending || job?.status === "running" || !runtimeAvailable;
    }
    function syncProvider() {
        const provider = picker.value, acme = !["import", "existing"].includes(provider);
        $("certificate-acme-editor").hidden = !acme;
        $("certificate-upload-form").hidden = provider !== "import";
        $("certificate-advanced").hidden = provider !== "existing";
        const hint = $("certificate-provider-hint"); hint.dataset.i18n = `providerHint_${provider}`; hint.textContent = t(hint.dataset.i18n);
        for (const node of document.querySelectorAll("[data-acme-provider]")) {
            const visible = acme && (node.dataset.acmeProvider === provider || (node.dataset.acmeProvider === "dns" && provider !== "http01"));
            node.hidden = !visible;
            for (const input of node.querySelectorAll("input,select")) input.disabled = !visible;
        }
        $("acme-domains").placeholder = provider === "http01" ? "example.org, www.example.org" : "example.org, *.example.org";
        syncSubmitState();
        sourceUiRef?.sync();
    }
    function open(provider = "http01") {
        selectTab("generate"); picker.value = provider;
        if (provider !== "existing") { $("acme-environment").value = "production"; $("acme-confirm-production").required = true; }
        syncProvider();
    }
    function close() { clearSecrets(); selectTab("installed"); }
    picker.addEventListener("change", () => { clearSecrets(); syncProvider(); });
    sourceUiRef = (() => {
        const label = picker.closest("label"); if (!label) return { sync() { } };
        label.classList.add("provider-picker-legacy"); label.hidden = true;
        const box = el("div", undefined, "certificate-source");
        const modes = el("div", undefined, "certificate-source-modes"); modes.setAttribute("role", "radiogroup");
        const modeDefs = [["acme", "certificateSourceAcme"], ["import", "certificateSourceImport"], ["existing", "certificateSourceExisting"]];
        const modeButtons = modeDefs.map(([mode, key]) => {
            const button = el("button", t(key)); button.type = "button"; button.dataset.i18n = key; button.dataset.sourceMode = mode; button.dataset.uiIconName = "none"; button.setAttribute("role", "radio");
            button.addEventListener("click", () => {
                if (mode === "acme") setProvider(["import", "existing"].includes(picker.value) ? (lastAcme || "http01") : picker.value);
                else setProvider(mode);
            });
            modes.append(button); return button;
        });
        const acmeRow = el("div", undefined, "certificate-source-acme");
        const validationField = el("label"), validationLabel = el("span", t("certificateSourceValidation")); validationLabel.dataset.i18n = "certificateSourceValidation";
        const validation = el("select"); validation.id = "certificate-validation";
        for (const [value, key] of [["dns01", "certificateValidationDns"], ["http01", "certificateValidationHttp"]]) { const option = el("option", t(key)); option.value = value; option.dataset.i18n = key; validation.append(option); }
        validationField.append(validationLabel, validation);
        const providerField = el("div", undefined, "certificate-dns-provider"), providerLabel = el("span", t("certificateDnsProvider")); providerLabel.dataset.i18n = "certificateDnsProvider";
        const combo = el("div", undefined, "provider-combo");
        const input = el("input"); input.id = "certificate-dns-provider"; input.type = "text"; input.autocomplete = "off"; input.setAttribute("role", "combobox"); input.setAttribute("aria-expanded", "false"); input.setAttribute("aria-controls", "certificate-dns-provider-list");
        const list = el("ul", undefined, "provider-combo-list"); list.id = "certificate-dns-provider-list"; list.setAttribute("role", "listbox"); list.hidden = true;
        combo.append(input, list); providerField.append(providerLabel, combo);
        acmeRow.append(validationField, providerField);
        box.append(modes, acmeRow); label.after(box);
        const dnsProviders = () => [...picker.options].map(option => option.value).filter(value => !["http01", "import", "existing"].includes(value));
        const providerName = value => { const option = [...picker.options].find(item => item.value === value); return String(option?.textContent || value).replace(/^Let's Encrypt\s*[-–]\s*/i, "").replace(/\s*\(DNS-01\)\s*$/i, ""); };
        let lastAcme = "http01", lastDns = dnsProviders()[0] || "cloudflare", active = -1;
        function setProvider(value) { if (picker.value === value) { sync(); return; } picker.value = value; picker.dispatchEvent(new Event("change", { bubbles: true })); }
        function renderList(filter = "") {
            const query = filter.trim().toLowerCase();
            const items = dnsProviders().filter(value => !query || `${value} ${providerName(value)}`.toLowerCase().includes(query));
            list.replaceChildren(...items.map((value, index) => {
                const item = el("li", providerName(value)); item.setAttribute("role", "option"); item.dataset.value = value; item.id = `certificate-dns-provider-${value}`;
                item.setAttribute("aria-selected", String(value === picker.value)); item.classList.toggle("is-active", index === active);
                item.addEventListener("mousedown", event => { event.preventDefault(); choose(value); });
                return item;
            }));
            if (!items.length) list.append(el("li", t("certificateDnsProviderNone"), "provider-combo-empty"));
        }
        function openList() { active = -1; renderList(""); list.hidden = false; input.setAttribute("aria-expanded", "true"); input.select?.(); }
        function closeList() { list.hidden = true; input.setAttribute("aria-expanded", "false"); input.value = providerName(lastDns); }
        function choose(value) { lastDns = value; closeList(); setProvider(value); }
        input.addEventListener("focus", openList); input.addEventListener("click", () => { if (list.hidden) openList(); });
        input.addEventListener("input", () => { active = -1; renderList(input.value); list.hidden = false; input.setAttribute("aria-expanded", "true"); });
        input.addEventListener("blur", () => setTimeout(closeList, 0));
        input.addEventListener("keydown", event => {
            const options = [...list.querySelectorAll("[data-value]")];
            if (event.key === "ArrowDown" || event.key === "ArrowUp") { event.preventDefault(); if (list.hidden) openList(); active = options.length ? (active + (event.key === "ArrowDown" ? 1 : options.length - 1) + (active < 0 && event.key === "ArrowUp" ? 1 : 0)) % options.length : -1; options.forEach((node, index) => node.classList.toggle("is-active", index === active)); if (options[active]) input.setAttribute("aria-activedescendant", options[active].id); }
            else if (event.key === "Enter") { event.preventDefault(); const pick = options[active >= 0 ? active : 0]; if (pick) choose(pick.dataset.value); }
            else if (event.key === "Escape") { event.preventDefault(); closeList(); }
        });
        validation.addEventListener("change", () => setProvider(validation.value === "http01" ? "http01" : lastDns));
        function sync() {
            const value = picker.value, mode = value === "import" || value === "existing" ? value : "acme";
            if (mode === "acme") lastAcme = value;
            if (dnsProviders().includes(value)) lastDns = value;
            for (const button of modeButtons) { const on = button.dataset.sourceMode === mode; button.setAttribute("aria-checked", String(on)); button.classList.toggle("is-selected", on); }
            acmeRow.hidden = mode !== "acme";
            validation.value = value === "http01" ? "http01" : "dns01";
            providerField.hidden = mode !== "acme" || value === "http01";
            if (list.hidden) input.value = providerName(lastDns);
        }
        return { sync, translate() { for (const node of box.querySelectorAll("[data-i18n]")) node.textContent = t(node.dataset.i18n); sync(); } };
    })();
    $("certificate-new").addEventListener("click", () => open());

    const stateKey = value => ({ running: "certificateStateRunning", ready: "certificateStateReady", complete: "certificateStateComplete", failed: "certificateStateFailed" }[value?.status] || "certificateStateIdle");
    function renderRuntime(value) {
        const status = value?.status || "checking", mode = value?.mode || "none";
        runtimeAvailable = status !== "unavailable";
        $("acme-runtime-card").dataset.state = status; syncRuntimeVisibility();
        $("acme-runtime-message").textContent = t(value?.message || "acme.runtime_checking");
        $("acme-runtime-state").textContent = t(status === "unavailable" ? "certificateRuntimeUnavailable" : status === "ready" && mode === "managed" ? "certificateRuntimeManaged" : status === "ready" && mode === "system" ? "certificateRuntimeSystem" : "certificateRuntimePreparing");
        const path = value?.managed_directory;
        $("acme-runtime-path").hidden = !path;
        $("acme-runtime-path").textContent = path ? `${t("certificateRuntimePath")}: ${path}` : "";
        const availability = flag => t(flag === true ? "runtimeAvailable" : flag === false ? "runtimeUnavailable" : "certificateRuntimePreparing");
        $("acme-runtime-components").textContent = `${t("runtimePython")}: ${availability(value?.python)} · ${t("runtimePip")}: ${availability(value?.pip)} · ${t("runtimeCertbot")}: ${availability(value?.certbot)}`;
        syncSubmitState();
        if (typeof renderCertificateSummary === "function" && envelope) renderCertificateSummary(envelope.config.tls?.certificates || []);
    }
    function renderOperation(cardId, messageId, stateId, logId, value, idleKey) {
        const card = $(cardId), message = $(messageId), state = $(stateId), log = $(logId);
        card.dataset.state = value?.status || "idle";
        state.textContent = t(stateKey(value));
        if (!value) message.textContent = t(idleKey);
        else message.textContent = `${value.certificate_id} · ${value.provider} / ${value.environment} · ${t(value.message)}`;
        const showLog = value?.status === "failed" && !!value.log_directory;
        log.hidden = !showLog;
        log.textContent = showLog ? `${t("certbotLogs")}: ${value.log_directory}` : "";
    }
    function render(value) {
        job = value;
        if (resetIssueFormJob && value?.kind === "issue" && value.id === resetIssueFormJob) {
            if (value.status === "ready") { resetIssueForm(); resetIssueFormJob = null; }
            else if (value.status === "failed") resetIssueFormJob = null;
        }
        syncSubmitState();
        const issue = value?.kind === "issue" ? value : null;
        const renewal = value?.kind?.startsWith("renewal") ? value : null;
        renderOperation("acme-issue-status-card", "acme-job", "acme-issue-state", "acme-log-path", issue, "acmeIdle");
        renderOperation("acme-renewal-status-card", "acme-renewal-job", "acme-renewal-state", "acme-renewal-log", renewal, "certificateNoRenewalOperation");
        const installed = issue?.certificate && envelope?.config.tls?.certificates?.some(c => c.id === issue.certificate.id && c.cert_file === issue.certificate.cert_file && c.key_file === issue.certificate.key_file);
        $("acme-import").hidden = issue?.status !== "ready" || !issue.certificate || !!installed;
    }
    function renewalMeta(parent, key, value) {
        const item = el("div", undefined, "renewal-meta-item");
        item.append(el("span", t(key), "small-label"), el("strong", value)); parent.append(item);
    }
    function renderRenewals(values = {}, logs = {}) {
        renewalLogs = logs || {};
        const list = $("renewal-list");
        // Poll every three seconds, but never destroy the key-algorithm menu while
        // the administrator is choosing a replacement for an existing certificate.
        if (list.contains(document.activeElement) &&
            document.activeElement.tagName === "SELECT" &&
            document.activeElement.closest(".certificate-key-change")) return;
        // Refresh the list without collapsing disclosures the operator opened.
        // A newly loaded certificate still starts with its algorithm editor closed.
        const expandedKeyChanges = new Set([...list.querySelectorAll(".certificate-key-change[open]")]
            .map(node => node.dataset.certificateId));
        list.replaceChildren();
        const certificates = envelope?.config.tls?.certificates || [];
        const stamp = value => value ? formatDateTime(value * 1000) : "-";
        for (const cert of certificates.filter(c => c.issuer)) {
            const state = values[cert.id], enabled = cert.issuer.auto_renew !== false;
            const entry = el("div", undefined, "renewal-entry"); entry.dataset.state = state?.status || "idle";
            const head = el("div", undefined, "renewal-entry-head"), identity = el("div", undefined, "renewal-entry-identity");
            const dot = el("span", undefined, "certificate-state-dot"); dot.dataset.tone = state?.status === "failed" ? "bad" : enabled ? "ok" : "unknown";
            const key = keyAlgorithm(cert);
            identity.append(dot, el("strong", cert.id), el("span", `${cert.issuer.provider} / ${cert.issuer.environment}`, "pill"),
                el("span", t("certificateKeyCurrentLabel").replace("{algorithm}", key.actual), "pill"));
            const mode = el("span", t(enabled ? "renewalEnabled" : "renewalDisabled"), `pill${enabled ? " live" : ""}`); head.append(identity, mode); entry.append(head);
            const meta = el("div", undefined, "renewal-meta");
            renewalMeta(meta, "renewalLast", stamp(state?.last_checked));
            meta.append(el("span", "→", "renewal-meta-arrow"));
            renewalMeta(meta, "renewalNext", enabled ? stamp(state?.next_check) : "-");
            meta.append(el("span", "→", "renewal-meta-arrow"));
            renewalMeta(meta, "renewalExpires", stamp(state?.not_after));
            entry.append(meta);
            if (state?.message) {
                const note = el("p", t(state.message), `fine renewal-message${state.status === "failed" ? " status-error" : ""}`); entry.append(note);
                if (state.status === "failed" && renewalLogs[cert.id]) entry.append(el("p", `${t("certbotLogs")}: ${renewalLogs[cert.id]}`, "fine certificate-log-path"));
            }
            const controls = el("div", undefined, "renewal-actions");
            const b = (key, handler) => { const node = el("button", t(key), "quiet"); node.type = "button"; node.dataset.action = key; node.addEventListener("click", handler); controls.append(node); return node; };
            b(enabled ? "renewalDisable" : "renewalEnable", async () => {
                if (!envelope || busy) return;
                const epoch = authEpoch;
                try {
                    // Renewal may have published a new configuration revision since
                    // the last poll. Never save a stale TLS list: it would also
                    // restore the previous certificate paths/key algorithm.
                    const latest = await api("/api/config");
                    if (!authenticated || epoch !== authEpoch || busy) return;
                    const nextTls = structuredClone(latest.config.tls || {});
                    const target = nextTls.certificates?.find(item => item.id === cert.id);
                    if (!target?.issuer) { toast(t("stale"), true); return; }
                    target.issuer.auto_renew = !enabled;
                    if (latest.revision !== envelope.revision) {
                        envelope = latest;
                        configStorage = latest.storage || { error: true };
                        renderConfigStorage();
                    }
                    if (await saveSection("tls", nextTls)) void refresh();
                } catch (error) {
                    if (authenticated && epoch === authEpoch) toast(error.message, true);
                }
            });
            for (const [key, dry_run, force] of [["renewalNow", false, false], ["renewalForce", false, true], ["renewalDryRun", true, false]]) {
                const node = b(key, async () => {
                    if (force && !(await appConfirm(t("renewalForceConfirm"), { danger: true }))) return;
                    node.disabled = true; const epoch = authEpoch;
                    try {
                        const data = await api("/api/acme/renew", { method: "POST", body: JSON.stringify({ certificate_id: cert.id, dry_run, force }) });
                        if (epoch === authEpoch && authenticated) { render(data.job); selectTab("renewal"); toast(t(force ? "acme.renewing_forced" : "acme.renewing")); }
                    } catch (error) {
                        if (epoch === authEpoch) toast(error.message, true);
                    } finally { node.disabled = false; }
                });
                node.disabled = job?.status === "running" || !runtimeAvailable;
            }
            entry.append(controls);
            // Keep the less common key migration collapsed by default. Normal and
            // forced renewals remain immediately available in the actions above.
            const change = el("details", undefined, "certificate-key-change");
            change.dataset.certificateId = cert.id;
            change.open = expandedKeyChanges.has(cert.id);
            const summary = el("summary", t("certificateKeyChangeTitle"), "certificate-key-change-title");
            const description = el("p", t("certificateKeyChangeHelp"), "fine");
            const changeControls = el("div", undefined, "certificate-key-change-controls");
            const label = el("label"), labelText = el("span", t("certificateKeyChoice"));
            const select = el("select"); select.setAttribute("aria-label", t("certificateKeyChoice"));
            const placeholder = el("option", t("certificateKeySelect")); placeholder.value = "";
            select.append(placeholder);
            for (const [value, translation] of [["ecdsa_p256", "certificateKeyP256"], ["ecdsa_p384", "certificateKeyP384"], ["rsa_2048", "certificateKeyRsa2048"]]) {
                const option = el("option", t(translation)); option.value = value; select.append(option);
            }
            const draft = keyChangeDrafts.get(cert.id);
            if (draft && draft !== key.choice) select.value = draft;
            else { keyChangeDrafts.delete(cert.id); select.value = key.choice || ""; }
            label.append(labelText, select);
            const changeButton = el("button", t("certificateKeyChangeAction"), "outline"); changeButton.type = "button";
            changeButton.dataset.uiIconName = "key";
            const result = el("p", "", "fine certificate-key-change-result");
            const changeDisabled = () => {
                const different = !!select.value && select.value !== key.choice;
                changeButton.disabled = !different || job?.status === "running" || !runtimeAvailable;
                result.textContent = t(different ? "certificateKeyChangeResult" : "certificateKeyNoChange");
            };
            changeDisabled();
            select.addEventListener("change", () => { keyChangeDrafts.set(cert.id, select.value); changeDisabled(); });
            changeButton.addEventListener("click", async () => {
                if (changeButton.disabled) return;
                const name = select.value === "rsa_2048" ? "RSA 2048 (SHA-256)" : select.value === "ecdsa_p384" ? "ECDSA P-384" : "ECDSA P-256";
                const confirmation = t("certificateKeyChangeConfirm").replace("{id}", cert.id).replace("{algorithm}", name);
                if (!(await appConfirm(confirmation, { danger: true }))) return;
                changeButton.disabled = true;
                const epoch = authEpoch;
                try {
                    const data = await api("/api/acme/renew", {
                        method: "POST", body: JSON.stringify({
                            certificate_id: cert.id, force: true, certificate_key_type: select.value
                        })
                    });
                    if (epoch === authEpoch && authenticated) { render(data.job); selectTab("renewal"); toast(t("acme.changing_key")); }
                } catch (error) {
                    if (epoch === authEpoch) toast(error.message, true);
                } finally { changeDisabled(); }
            });
            changeControls.append(label, changeButton);
            change.append(summary, description, changeControls, result);
            entry.append(change); list.append(entry);
        }
        if (!list.children.length) list.append(el("p", t("renewalNone"), "empty"));
    }

    async function syncLiveCertificates({ signal, isCurrent, epoch }) {
        if (!envelope || busy) return;
        // Unlike /api/acme, this endpoint includes the configuration revision
        // and freshly inspected PEM metadata (expiry, key algorithm, renewal status).
        let snapshot = await api("/api/certificates", { signal });
        const stillCurrent = () => isCurrent() && epoch === authEpoch && authenticated && !busy;
        if (!stillCurrent()) return;
        let latestConfig = null;
        if (snapshot.revision > envelope.revision) {
            latestConfig = await api("/api/config", { signal });
            if (!stillCurrent() || latestConfig.revision < envelope.revision) return;
            // A second renewal may have completed between the two requests.
            // Avoid displaying metadata from a different configuration revision.
            if (snapshot.revision !== latestConfig.revision) {
                snapshot = await api("/api/certificates", { signal });
                if (!stillCurrent()) return;
            }
        }
        if (snapshot.revision !== (latestConfig?.revision ?? envelope.revision)) return;
        const inventory = new Map((snapshot.certificates || []).map(cert => [cert.id, cert]));
        const changed = JSON.stringify([...certificateInventory]) !== JSON.stringify([...inventory]);
        certificateInventory = inventory;
        if (latestConfig && latestConfig.revision !== envelope.revision) {
            envelope = latestConfig;
            configStorage = latestConfig.storage || { error: true };
            renderConfigStorage();
            renderConfig();
        } else if (changed) {
            renderCertificates();
        }
    }
    async function loadAcme({ signal, isCurrent }) {
        if (!authenticated || currentPanel !== "tls" || loading) return;
        loading = true;
        const epoch = authEpoch;
        try {
            const data = await api("/api/acme", { signal });
            if (!isCurrent() || epoch !== authEpoch) return;
            renderRuntime(data.runtime);
            render(data.job);
            try {
                await syncLiveCertificates({ signal, isCurrent, epoch });
            } catch (error) {
                if (error?.status === 401 || error?.name === "AbortError") throw error;
                console.warn("Certificate live refresh failed:", error);
            }
            if (isCurrent() && epoch === authEpoch) renderRenewals(data.renewals, data.log_directories);
        } catch (error) {
            if (error?.name !== "AbortError" && epoch === authEpoch && isCurrent()) {
                toast(error.message, true);
                if (error.status === 401) lock();
            }
        } finally { loading = false; }
    }
    function refresh() { return rustProxyRefresh.manual("acme"); }
    $("acme-environment").addEventListener("change", () => { $("acme-confirm-production").required = $("acme-environment").value === "production"; });
    $("acme-form").addEventListener("submit", async event => {
        event.preventDefault(); if (!authenticated || pending || job?.status === "running" || !runtimeAvailable) return;
        const provider = picker.value, input = {
            provider, certificate_id: $("acme-name").value.trim(), email: $("acme-email").value.trim(), domains: $("acme-domains").value.split(/[,\n]/).map(v => v.trim()).filter(Boolean), environment: $("acme-environment").value,
            agree_tos: $("acme-tos").checked, confirm_production: $("acme-confirm-production").checked,
            certificate_key_type: $("acme-certificate-key-type").value
        };
        if (provider === "rfc2136") Object.assign(input, { dns_server: $("acme-dns").value.trim(), dns_port: Number($("acme-port").value), key_name: $("acme-key-name").value.trim(), key_secret: $("acme-secret").value, key_algorithm: $("acme-algorithm").value, sign_query: $("acme-sign-query").checked });
        else if (provider === "cloudflare") input.api_token = $("acme-cf-token").value;
        else if (provider === "ovh") Object.assign(input, { endpoint: $("acme-ovh-endpoint").value, application_key: $("acme-ovh-application-key").value, application_secret: $("acme-ovh-application-secret").value, consumer_key: $("acme-ovh-consumer-key").value });
        else if (provider !== "http01") return;
        if (provider !== "http01") input.propagation_seconds = Number($("acme-propagation").value);
        if (provider === "http01" && input.domains.some(d => d.startsWith("*."))) { toast(t("acme.http01_no_wildcard"), true); return; }
        if (input.environment === "production" && !input.confirm_production) { toast(t("acme.production_confirmation"), true); return; }
        pending = true; $("acme-submit").disabled = true; const epoch = authEpoch;
        try {
            const value = await api("/api/acme/issue", { method: "POST", body: JSON.stringify(input) });
            if (epoch === authEpoch && authenticated) { resetIssueFormJob = value.job?.id || null; render(value.job); selectTab("generate"); toast(t("acme.working")); }
        } catch (error) { if (epoch === authEpoch) toast(error.message, true); }
        finally {
            for (const key of ["key_secret", "api_token", "application_key", "application_secret", "consumer_key"]) delete input[key];
            clearSecrets(); pending = false; syncSubmitState();
        }
    });
    $("acme-refresh").addEventListener("click", () => void refresh());
    $("acme-import").addEventListener("click", async () => {
        if (!envelope || !authenticated || !job?.certificate) return;
        const cert = structuredClone(job.certificate), next = structuredClone(envelope.config); next.tls ||= {}; next.tls.certificates ||= [];
        const index = next.tls.certificates.findIndex(c => c.id === cert.id);
        if (index >= 0) { if (!(await appConfirm(t("acmeReplace"), { danger: true }))) return; cert.hosts = next.tls.certificates[index].hosts || []; next.tls.certificates[index] = cert; }
        else next.tls.certificates.push(cert);
        if (await saveSection("tls", next.tls || {})) { toast(t("acmeImported")); $("acme-import").hidden = true; selectTab("installed"); }
    });
    rustProxyRefresh.register("acme", {
        interval: () => 3, active: () => currentPanel === "tls", run: loadAcme
    });
    window.rustProxyAcme = {
        refresh,
        select: selectTab,
        syncLocation,
        current: () => activeTab,
        reset() {
            job = null; renewalLogs = {}; resetIssueFormJob = null; runtimeAvailable = true;
            keyChangeDrafts.clear(); $("renewal-list").replaceChildren(); resetIssueForm();
            renderRuntime(null); render(null); selectTab("installed", false, false);
        }
    };
    window.rustProxyCertificates = { open, close, select: selectTab, syncSource: () => sourceUiRef?.sync(), reset() { clearSecrets(); picker.value = "http01"; syncProvider(); selectTab("installed", false, false); } };
    syncProvider(); selectTab(activeTab, false, false);
})();
