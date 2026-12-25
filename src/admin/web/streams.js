"use strict";
(() => {
  const sortColumns = ["name", "id", "protocol", "listen", "upstream", "status", "maxConnections", "idleTimeout"];
  let editing = null, revision = null, dirty = false, initialized = false, listPrefs = { sort: "name", descending: false };
  const chartHistory = new Map();
  function normalizeListPrefs(preferences) { return { sort: sortColumns.includes(preferences?.stream_list_sort) ? preferences.stream_list_sort : "name", descending: preferences?.stream_list_descending === true }; }
  function syncSortDirection() { const control = $("stream-sort-direction"); if (!control) return; control.textContent = listPrefs.descending ? "↓" : "↑"; control.setAttribute("aria-label", t(listPrefs.descending ? "backendSortDescending" : "backendSortAscending")); }
  function applyPreferences(preferences) { listPrefs = normalizeListPrefs(preferences); if ($("stream-sort")) $("stream-sort").value = listPrefs.sort; syncSortDirection(); render(); }
  async function saveListPrefs() { if (!authenticated) return; try { listPrefs = normalizeListPrefs(await window.rustProxyPreferences.update({ stream_list_sort: listPrefs.sort, stream_list_descending: listPrefs.descending })); if ($("stream-sort")) $("stream-sort").value = listPrefs.sort; syncSortDirection(); } catch (error) { if (error.status !== 401) toast(error.message, true); } }
  const dialog = $("stream-dialog"), form = $("stream-form"), container = $("stream-fields");
  const text = (tag, key, cls) => { const node = el(tag, t(key), cls); node.dataset.i18n = key; return node; };
  const button = (key, callback, cls = "quiet") => { const node = text("button", key, cls); node.type = "button"; node.addEventListener("click", callback); return node; };
  const field = (parent, name, key, value, type = "text", options = {}) => {
    const label = el("label", undefined, type === "checkbox" ? "check vh-check" : "vh-field");
    const input = document.createElement(type === "select" ? "select" : "input"); input.name = name;
    if (type === "select") for (const [val, optionKey] of options.values || []) { const option = text("option", optionKey); option.value = val; input.append(option); }
    else input.type = type;
    if (type === "checkbox") input.checked = Boolean(value); else input.value = value ?? "";
    for (const attr of ["min", "max", "step", "maxLength", "required", "pattern", "readOnly"]) if (Object.hasOwn(options, attr)) input[attr] = options[attr];
    if (options.switch) input.classList.add("switch");
    if (type === "checkbox") label.append(input, text("span", key)); else label.append(text("span", key), input);
    parent.append(label); return input;
  };
  const setStreamLive = value => { $("stream-live-summary").textContent = value; const tab = $("stream-live-summary-tab"); if (tab) { tab.textContent = value; tab.hidden = !value; } };
  const group = (key, tab) => { const box = el("fieldset", undefined, "vh-group"); box.dataset.tab = tab; box.append(text("legend", key)); const body = el("div", undefined, "vh-grid"); box.append(body); container.append(box); return body; };
  const note = (parent, key) => parent.append(text("p", key, "fine vh-wide"));
  const legendInfo = (body, ...keys) => withInfo(body.parentElement?.querySelector(":scope > legend"), ...keys);
  const read = name => form.querySelector(`[name="${name}"]`);
  const str = name => read(name).value.trim();
  const num = name => { const value = Number(str(name)); if (!Number.isSafeInteger(value)) throw new Error(t("vhJsonInvalid")); return value; };
  const yes = name => read(name).checked;
  const changed = () => { dirty = true; };
  const defaults = () => ({ id: "", name: "", enabled: true, protocol: "tcp", listen: "0.0.0.0:10000", upstream: "127.0.0.1:10001", connect_timeout_seconds: 5, idle_timeout_seconds: 300, max_connections: 1024 });
  const pluralKey = (base, count) => { let kind = "other"; try { kind = new Intl.PluralRules(locale()).select(count); } catch { } return `${base}${kind === "one" ? "One" : kind === "few" ? "Few" : "Many"}`; };
  async function toggleEnabled(stream) {
    if (busy) return;
    if (stream.enabled !== false && !(await appConfirm(t("streamDisableConfirm"), { danger: true, confirmLabel: t("redirectDisable") }))) return;
    const next = structuredClone(envelope.config.streams || []), index = next.findIndex(item => item.id === stream.id); if (index < 0) return;
    next[index].enabled = stream.enabled === false;
    if (await saveSection("streams", next)) render();
  }
  const allowDiscard = async () => { if (!dirty) return true; if (!(await appConfirm(t("vhUnsaved"), { danger: true, confirmLabel: t("discardAction") }))) return false; dirty = false; return true; };

  function activateTab(name) {
    document.querySelectorAll("#stream-tabs button").forEach(node => { node.classList.toggle("active", node.dataset.tab === name); node.setAttribute("aria-pressed", String(node.dataset.tab === name)); });
    container.querySelectorAll(":scope > .vh-group").forEach(groupNode => groupNode.hidden = groupNode.dataset.tab !== name);
    container.scrollTop = 0;
  }
  function initTabs() {
    const tabs = $("stream-tabs"); tabs.replaceChildren();
    for (const [name, key] of [["details", "streamDetailsTab"], ["network", "streamNetworkTab"], ["backends", "streamBackendsTab"], ["health", "streamHealthTab"], ["limits", "streamLimitsTab"]]) {
      const node = button(key, () => activateTab(name)); node.dataset.tab = name;
      if (name === "backends") { const count = el("span", "", "vh-tab-count stream-backend-count"); node.append(" ", count); }
      tabs.append(node);
    }
    activateTab("details");
  }
  function updateBackendCount() { const count = document.querySelector("#stream-tabs .stream-backend-count"); if (count && backendList) count.textContent = `/ ${backendList.children.length}`; }
  function socketChipField(parent, value) {
    const wrapper = el("div", undefined, "vh-field vh-wide host-chip-field"); wrapper.append(text("span", "streamListen"));
    const box = el("div", undefined, "host-chip-editor stream-socket-editor"), input = document.createElement("input"); input.type = "text"; input.maxLength = 128; input.placeholder = "0.0.0.0:6788 / [::]:6788"; input.setAttribute("aria-label", t("streamListenAdd"));
    let current = value || "";
    const sync = () => { box.querySelectorAll(".host-chip").forEach(node => node.remove()); if (current) { const chip = el("span", undefined, "host-chip"); chip.append(el("span", current)); const remove = el("button", "×"); remove.type = "button"; remove.setAttribute("aria-label", `${t("remove")} ${current}`); remove.addEventListener("click", () => { current = ""; sync(); changed(); input.focus(); }); chip.append(remove); box.insertBefore(chip, input); } input.hidden = Boolean(current); };
    const commit = () => { const candidate = input.value.trim(); if (!candidate) return; if (candidate.length > 128 || /[\s,]/.test(candidate)) throw new Error(t("streamListenInvalid")); current = candidate; input.value = ""; sync(); changed(); };
    input.addEventListener("keydown", event => { if (event.key === "Enter" || event.key === ",") { event.preventDefault(); try { commit(); } catch (error) { toast(error.message, true); } } });
    input.addEventListener("blur", () => { if (!input.value.trim()) return; try { commit(); } catch (error) { toast(error.message, true); } });
    box.append(input); wrapper.append(box); withInfo(wrapper, "streamListenHelp"); parent.append(wrapper); sync();
    return () => { if (input.value.trim()) commit(); if (!current) throw new Error(t("streamListenRequired")); return current; };
  }

  const backendDefaults = (index = 0, address = "127.0.0.1:10001") => ({
    id: index ? `backend-${index + 1}` : "primary", name: index ? `Backend ${index + 1}` : "Primary",
    address, enabled: true, drain: false, weight: 1, max_sessions: null, metrics_enabled: null,
    health: { mode: "off", interval_seconds: 10, timeout_ms: 1000, rise: 2, fall: 2, payload_hex: "", expect_hex: null }
  });
  let backendList = null, healthList = null;
  function renderBackendEditor(parent, backend, protocol, open = false) {
    if (backendList?.children.length >= 32) { toast(t("streamBackendLimit"), true); return; }
    const row = el("details", undefined, "vh-location stream-backend-row"); row.open = open;
    const summary = el("summary", undefined, "location-summary stream-backend-summary");
    const sumOrder = el("span", "", "loc-order"), sumState = el("span", undefined, "loc-state"), sumId = el("span", "", "loc-id"), sumWeight = el("span", "", "loc-match"), sumAddress = el("span", "", "loc-path"), sumLive = el("span", "", "loc-action stream-backend-live"), sumChips = el("span", undefined, "loc-chips");
    sumState.setAttribute("role", "img"); summary.append(sumOrder, sumState, sumId, sumWeight, sumAddress, sumLive, sumChips); row.append(summary);
    const body = el("div", undefined, "location-body"), controls = el("div", undefined, "vh-grid"); body.append(controls); row.append(body);
    const backendSection = (key, holder) => {
      const section = el("section", undefined, "vh-wide vh-setting-section stream-backend-section");
      const heading = el("h3"); heading.append(text("span", key)); section.append(heading);
      const grid = el("div", undefined, "vh-grid"); section.append(grid); holder.append(section);
      return [grid, section, heading];
    };
    const [connectionFields] = backendSection("streamBackendConnectionSection", controls);
    const idInput = field(connectionFields, "backend-id", "streamBackendId", backend.id, "text", { required: true, maxLength: 64, pattern: "[A-Za-z0-9_\\-]{1,64}" });
    field(connectionFields, "backend-name", "streamBackendName", backend.name || "", "text", { maxLength: 96 });
    field(connectionFields, "backend-address", "streamBackendAddress", backend.address, "text", { required: true, maxLength: 128 });
    field(connectionFields, "backend-weight", "streamBackendWeight", backend.weight ?? 1, "number", { min: 1, max: 16, required: true });
    field(connectionFields, "backend-max", "streamBackendMaxSessions", backend.max_sessions ?? "", "number", { min: 1, max: 65535 });
    field(connectionFields, "backend-enabled", "enableSetting", backend.enabled !== false, "checkbox", { switch: true });
    field(connectionFields, "backend-drain", "streamBackendDrain", backend.drain === true, "checkbox", { switch: true });
    const detail = backend.metrics_enabled == null ? "inherit" : String(backend.metrics_enabled);
    field(connectionFields, "backend-metrics", "streamBackendDetailMetrics", detail, "select", { values: [["inherit", "streamMetricsFromStream"], ["true", "streamMetricsOn"], ["false", "streamMetricsOff"]] });
    const hc = backend.health || backendDefaults().health;
    const [healthFields, healthSection, healthHeading] = backendSection("streamBackendHealthSection", healthList || controls);
    healthSection.classList.add("stream-backend-health"); const healthTitle = el("code", "", "stream-health-backend"); healthHeading.append(" ", healthTitle);
    const healthMode = field(healthFields, "backend-health-mode", "streamHealthMode", hc.mode || "off", "select", { values: [["off", "streamHealthOff"], [protocol === "tcp" ? "tcp_connect" : "udp_probe", protocol === "tcp" ? "streamHealthTcp" : "streamHealthUdp"]] });
    const probeFields = el("div", undefined, "vh-wide vh-grid stream-health-probe-fields");
    healthFields.append(probeFields);
    const syncProbeFields = () => {
      const inactive = healthMode.value === "off";
      probeFields.hidden = inactive;
      probeFields.querySelectorAll("input, select, textarea").forEach(input => { input.disabled = inactive; });
    };
    healthMode.addEventListener("change", syncProbeFields);
    field(probeFields, "backend-health-interval", "streamHealthInterval", hc.interval_seconds ?? 10, "number", { min: 1, max: 3600, required: true });
    field(probeFields, "backend-health-timeout", "streamHealthTimeout", hc.timeout_ms ?? 1000, "number", { min: 50, max: 30000, required: true });
    field(probeFields, "backend-health-rise", "streamHealthRise", hc.rise ?? 2, "number", { min: 1, max: 10, required: true });
    field(probeFields, "backend-health-fall", "streamHealthFall", hc.fall ?? 2, "number", { min: 1, max: 10, required: true });
    if (protocol === "udp") {
      field(probeFields, "backend-health-payload", "streamHealthPayload", hc.payload_hex || "", "text", { maxLength: 256 });
      field(probeFields, "backend-health-expected", "streamHealthExpected", hc.expect_hex || "", "text", { maxLength: 256 });
    }
    syncProbeFields();
    row._health = healthSection;
    const actions = el("div", undefined, "redirect-rule-actions");
    actions.append(button("copyEntry", () => {
      const copy = readBackend(row), used = new Set([...backendList.children].map(item => get(item, "backend-id").value.trim()));
      let id = `${copy.id}-copy`, index = 2; while (used.has(id)) id = `${copy.id}-copy-${index++}`;
      copy.id = id; copy.name = copy.name ? `${copy.name} (${t("copySuffix")})` : "";
      const added = renderBackendEditor(backendList, copy, read("protocol").value, true); if (added) { row.after(added); healthSectionsInOrder(); syncBackendRows(); changed(); }
    }), button("remove", () => { if (backendList.children.length > 1) { row._health.remove(); row.remove(); syncBackendRows(); changed(); } }));
    body.append(actions);
    row.addEventListener("invalid", () => { row.open = true; activateTab("backends"); }, true);
    healthSection.addEventListener("invalid", () => activateTab("health"), true);
    const sync = () => syncBackendRow(row);
    row.addEventListener("input", sync); row.addEventListener("change", sync); healthSection.addEventListener("change", sync);
    row._summary = { sumOrder, sumState, sumId, sumWeight, sumAddress, sumLive, sumChips, healthTitle, idInput };
    backendList.append(row); syncBackendRow(row); return row;
  }
  const get = (row, name) => row.querySelector(`[name="${name}"]`) || row._health?.querySelector(`[name="${name}"]`);
  function healthSectionsInOrder() { if (!healthList) return; for (const row of backendList.children) healthList.append(row._health); }
  function syncBackendRow(row) {
    const s = row._summary; if (!s) return;
    const id = get(row, "backend-id").value.trim(), name = get(row, "backend-name").value.trim(), enabled = get(row, "backend-enabled").checked, drain = get(row, "backend-drain").checked;
    s.sumId.textContent = name && name !== id ? `${name} (${id || "-"})` : (id || "-"); s.healthTitle.textContent = id || "-";
    s.sumWeight.textContent = `${t("streamWeightShort")} ${get(row, "backend-weight").value || 1}`;
    s.sumAddress.textContent = get(row, "backend-address").value.trim() || "-";
    row.classList.toggle("is-disabled", !enabled); s.sumState.setAttribute("aria-label", t(enabled ? "enabled" : "vhDisabled"));
    const chips = [];
    if (drain) chips.push(t("streamChipDrain"));
    if (get(row, "backend-max").value) chips.push(`${t("streamChipMax")} ${get(row, "backend-max").value}`);
    const health = get(row, "backend-health-mode").value; chips.push(health === "off" ? t("streamChipNoHealth") : t(health === "tcp_connect" ? "streamHealthTcp" : "streamChipUdpProbe"));
    const metrics = get(row, "backend-metrics").value; if (metrics !== "inherit") chips.push(t(metrics === "true" ? "streamChipMetricsOn" : "streamChipMetricsOff"));
    s.sumChips.replaceChildren(...chips.map(label => el("span", label, "loc-chip")));
  }
  function syncBackendRows() { [...(backendList?.children || [])].forEach((row, index) => { if (row._summary) row._summary.sumOrder.textContent = String(index + 1); syncBackendRow(row); }); updateBackendCount(); }
  function readBackend(row) {
    return {
      id: get(row, "backend-id").value.trim(), name: get(row, "backend-name").value.trim(),
      address: get(row, "backend-address").value.trim(), weight: Number(get(row, "backend-weight").value),
      max_sessions: get(row, "backend-max").value === "" ? null : Number(get(row, "backend-max").value),
      enabled: get(row, "backend-enabled").checked, drain: get(row, "backend-drain").checked,
      metrics_enabled: optBool(get(row, "backend-metrics").value),
      health: {
        mode: get(row, "backend-health-mode").value, interval_seconds: Number(get(row, "backend-health-interval").value),
        timeout_ms: Number(get(row, "backend-health-timeout").value), rise: Number(get(row, "backend-health-rise").value),
        fall: Number(get(row, "backend-health-fall").value),
        payload_hex: get(row, "backend-health-payload")?.value.trim() || "",
        expect_hex: get(row, "backend-health-expected")?.value.trim() || null
      }
    };
  }
  const optBool = value => value === "inherit" ? null : value === "true";
  function collectBackends() {
    const rows = [...backendList.querySelectorAll(":scope > .stream-backend-row")];
    if (!rows.length) throw new Error(t("streamBackendRequired"));
    const selected = rows.map(readBackend);
    if (new Set(selected.map(b => b.id)).size !== selected.length) throw new Error(t("streamBackendDuplicate"));
    return selected;
  }
  let readListen = () => "", readListenerId = () => null;
  const STREAM_TLS_DEFAULT = "__default__";
  const streamListeners = () => (envelope?.config.listeners?.endpoints || []).filter(endpoint => endpoint.mode === "stream");
  function listenerChoiceField(parent, value) {
    const label = el("label", undefined, "vh-field vh-wide stream-listener-choice"), select = document.createElement("select"); select.name = "listener-id";
    label.append(text("span", "streamListenerSource"), select);
    const manual = text("option", "streamListenerManual"); manual.value = ""; select.append(manual);
    const known = streamListeners();
    for (const endpoint of known) { const option = el("option", `${endpoint.name || endpoint.id} / ${endpoint.binding?.address || "-"}${endpoint.enabled === false ? ` / ${t("vhDisabled")}` : ""}`); option.value = endpoint.id; select.append(option); }
    if (value.listener_id && !known.some(endpoint => endpoint.id === value.listener_id)) { const option = el("option", `${t("listenerMissing")}: ${value.listener_id}`); option.value = value.listener_id; select.append(option); }
    select.value = value.listener_id || "";
    withInfo(label, "streamListenerSourceHelp");
    const actions = el("div", undefined, "vh-wide stream-listener-actions"); actions.append(button("streamAddListener", openListenerSettings, "quiet"));
    parent.append(label, text("p", known.length ? "streamListenerShort" : "streamListenerNoneHelp", "fine vh-wide"), actions);
    return select;
  }
  function openListenerSettings() {
    const go = () => { setPanel("settings"); window.rustProxySettings?.select("listeners"); setTimeout(() => window.rustProxyIntegrations?.addStreamListener?.(), 0); };
    if (dialog.open) { if (!dirty) { dialog.close(); go(); return; } if (window.rustProxyDrafts.dock("stream")) go(); return; }
    go();
  }
  function load(value = defaults(), show = true) {
    editing = value.id || null; revision = envelope?.revision ?? null; dirty = false; initialized = true; container.replaceChildren(); initTabs();
    $("stream-editing").textContent = t(editing ? "streamEditLabel" : "streamNewLabel");
    let g = group("streamEditor", "details");
    const streamName = field(g, "name", "streamName", value.name, "text", { maxLength: 96 });
    const streamIdInput = field(g, "id", "streamId", value.id, "text", { required: true, maxLength: 64, pattern: "[A-Za-z0-9_\\-]{1,64}" });
    window.rustProxyAutoId.attach(streamIdInput, { elements: [streamName], taken: () => (envelope?.config.streams || []).map(item => item.id).filter(id => id !== editing), original: editing, inUse: () => [], renameKey: "idRenameHelpStream" });
    const protocol = field(g, "protocol", "streamProtocol", value.protocol || "tcp", "select", { values: [["tcp", "streamTcp"], ["udp", "streamUdp"]] });
    protocol.closest("label")?.setAttribute("data-row-start", "");
    const enabledControl = field(g, "enabled", "enableSetting", value.enabled !== false, "checkbox", { switch: true });
    window.rustProxyEnableControl(enabledControl);
    const enabledLabel = enabledControl.closest("label");
    enabledLabel?.querySelector(".vh-enable-hint")?.remove();
    enabledLabel?.classList.add("vh-enable-no-hint");
    note(g, "streamsHelp"); legendInfo(g, "streamRestartHelp");

    g = group("streamNetwork", "network");
    const listenerSelect = listenerChoiceField(g, value);
    const manualListen = socketChipField(g, value.listener_id ? "" : (value.listen || "0.0.0.0:10000"));
    const manualBox = g.lastElementChild;
    const syncListenerChoice = () => { manualBox.hidden = Boolean(listenerSelect.value); };
    listenerSelect.addEventListener("change", () => { syncListenerChoice(); changed(); }); syncListenerChoice();
    readListenerId = () => listenerSelect.value || null;
    const certificates = envelope?.config.tls?.certificates || [];
    const tlsInitial = value.tls ? (value.tls.certificate_id || STREAM_TLS_DEFAULT) : "";
    const tlsValues = [["", "streamTlsOff"], [STREAM_TLS_DEFAULT, "streamTlsDefault"], ...certificates.map(item => [item.id, item.id])];
    if (value.tls?.certificate_id && !certificates.some(item => item.id === value.tls.certificate_id)) tlsValues.push([value.tls.certificate_id, value.tls.certificate_id]);
    const tlsSelect = field(g, "stream-tls", "streamTlsTermination", tlsInitial, "select", { values: tlsValues });
    const defaultId = envelope?.config.tls?.default_certificate;
    for (const option of tlsSelect.options) {
      if (option.value === STREAM_TLS_DEFAULT) { option.textContent = `${t("streamTlsDefault")} (${defaultId || t("streamTlsBuiltIn")})`; delete option.dataset.i18n; continue; }
      if (!option.value) continue;
      const cert = certificates.find(item => item.id === option.value); option.textContent = cert ? `${cert.id}${cert.hosts?.length ? ` / ${cert.hosts.slice(0, 3).join(", ")}` : ""}` : `${t("listenerMissing")}: ${option.value}`; delete option.dataset.i18n;
    }
    withInfo(tlsSelect.closest("label"), "streamTlsHelp", certificates.length ? null : "streamTlsNoCertificates");
    note(g, "streamTlsShort");
    if (!certificates.length) { const manage = el("div", undefined, "vh-wide"); manage.append(button("certManage", async () => { if (dirty && !window.rustProxyDrafts.dock("stream")) return; if (dialog.open) dialog.close(); setPanel("tls"); }, "quiet")); g.append(manage); }
    readListen = () => { const id = listenerSelect.value; if (!id) return manualListen(); const endpoint = streamListeners().find(item => item.id === id); if (!endpoint) throw new Error(`${t("listenerMissing")}: ${id}`); return endpoint.binding.address; };
    const metricsSelect = field(g, "stream-metrics", "streamDetailMetrics", value.metrics_enabled == null ? "inherit" : String(value.metrics_enabled), "select", { values: [["inherit", "streamMetricsDefaultOff"], ["true", "streamMetricsOn"], ["false", "streamMetricsOff"]] });
    withInfo(metricsSelect.closest("label"), "streamMetricsHelp");

    g = group("streamBackendPool", "backends");
    { const live = el("p", "", "vh-live-summary vh-live-summary-tab vh-wide"); live.id = "stream-live-summary-tab"; g.append(live); }
    const toolbar = el("div", undefined, "vh-wide location-toolbar stream-backend-toolbar"); g.append(toolbar);
    field(toolbar, "balance", "streamBalance", value.balance || "round_robin", "select", { values: [["round_robin", "streamRoundRobin"], [protocol.value === "tcp" ? "least_connections" : "least_sessions", "streamLeastSessions"]] });
    healthList = el("div", undefined, "vh-wide stream-health-list");
    backendList = el("div", undefined, "vh-wide vh-locations stream-backend-list");
    toolbar.append(button("streamBackendAdd", () => { const added = renderBackendEditor(backendList, backendDefaults(backendList.children.length), protocol.value, true); if (added) { syncBackendRows(); changed(); added.querySelector('[name="backend-address"]')?.focus(); } }, "outline"));
    g.append(backendList);
    const initial = value.backends?.length ? value.backends : [backendDefaults(0, value.upstream || "127.0.0.1:10001")];
    for (const backend of initial) renderBackendEditor(backendList, backend, protocol.value);
    if (!editing && backendList.children.length === 1) backendList.firstElementChild.open = true;

    g = group("streamHealthTab", "health");
    legendInfo(g, "streamHealthUdpHelp"); g.append(healthList); healthSectionsInOrder(); syncBackendRows();

    g = group("streamLimits", "limits");
    const connectTimeout = field(g, "connect-timeout", "streamConnectTimeout", value.connect_timeout_seconds ?? 5, "number", { min: 1, max: 300, required: true });
    field(g, "idle-timeout", "streamIdleTimeout", value.idle_timeout_seconds ?? 300, "number", { min: 1, max: 86400, required: true });
    field(g, "max-connections", "streamMaxConnections", value.max_connections ?? 1024, "number", { min: 1, max: 65535, required: true });
    const acceptProxy = field(g, "accept-proxy-protocol", "acceptProxyProtocol", value.accept_proxy_protocol === true, "checkbox", { switch: true });
    withInfo(acceptProxy.closest("label"), "acceptProxyProtocolHelp");
    const sendProxy = field(g, "send-proxy-protocol", "sendProxyProtocol", value.send_proxy_protocol || "", "select", { values: [["", "vhOff"], ["v1", "proxyProtocolV1"], ["v2", "proxyProtocolV2"]] });
    withInfo(sendProxy.closest("label"), "streamSendProxyProtocolHelp");
    const sync = () => { connectTimeout.disabled = protocol.value !== "tcp"; if (protocol.value !== "tcp") { acceptProxy.checked = false; sendProxy.value = ""; } acceptProxy.disabled = sendProxy.disabled = protocol.value !== "tcp"; const tlsControl = read("stream-tls"); if (tlsControl) { if (protocol.value !== "tcp") tlsControl.value = ""; tlsControl.disabled = protocol.value !== "tcp"; } }; protocol.addEventListener("change", () => {
      sync();
      for (const row of backendList.children) {
        const mode = get(row, "backend-health-mode");
        if (mode?.value !== "off") mode.value = "off";
      }
      const currentBackends = collectBackends(); backendList.replaceChildren(); healthList.replaceChildren();
      currentBackends.forEach(backend => renderBackendEditor(backendList, backend, protocol.value));
      healthSectionsInOrder(); syncBackendRows();
      const balance = read("balance"); balance.replaceChildren();
      for (const [val, key] of [["round_robin", "streamRoundRobin"], [protocol.value === "tcp" ? "least_connections" : "least_sessions", "streamLeastSessions"]]) { const option = text("option", key); option.value = val; balance.append(option); }
      changed();
    }); sync();
    legendInfo(g, "streamLimitsHelp");
    if (show) { activateTab("details"); if (!dialog.open) dialog.showModal(); }
    setStreamLive(editing ? t("streamNoLiveMetrics") : "");
    if (latestStatus) renderStatus(latestStatus);
    dirty = false;
  }

  function collect() {
    const backends = collectBackends();
    return {
      id: str("id"), name: str("name"), enabled: yes("enabled"), protocol: str("protocol"),
      listener_id: readListenerId(), listen: readListen(), upstream: backends[0].address, backends, balance: str("balance"),
      metrics_enabled: optBool(str("stream-metrics")), tls: str("protocol") !== "tcp" || !str("stream-tls") ? null : str("stream-tls") === STREAM_TLS_DEFAULT ? {} : { certificate_id: str("stream-tls") }, connect_timeout_seconds: Number(str("connect-timeout") || 5),
      idle_timeout_seconds: num("idle-timeout"), max_connections: num("max-connections"),
      accept_proxy_protocol: yes("accept-proxy-protocol"), send_proxy_protocol: str("send-proxy-protocol") || null
    };
  }
  function suspendDraft() {
    const state = { editing, revision, label: $("stream-editing").textContent, fields: window.rustProxyDrafts.takeChildren(container), tabs: window.rustProxyDrafts.takeChildren($("stream-tabs")), readListen, readListenerId, backendList, healthList };
    const title = read("id")?.value.trim() || editing || t("draftUntitled"); editing = null; revision = null; dirty = false; dialog.close(); return { title, state };
  }
  function restoreDraft(state) {
    window.rustProxyDrafts.restoreChildren(container, state.fields); window.rustProxyDrafts.restoreChildren($("stream-tabs"), state.tabs); readListen = state.readListen; readListenerId = state.readListenerId || (() => null); backendList = state.backendList; healthList = state.healthList;
    editing = state.editing; revision = state.revision; initialized = true; dirty = true; $("stream-editing").textContent = state.label; if (!dialog.open) dialog.showModal(); if (latestStatus) renderStatus(latestStatus);
  }
  function closeEditor() { if (dirty) return window.rustProxyDrafts.dock("stream"); if (dialog.open) dialog.close(); return true; }

  const canonical = value => Array.isArray(value) ? `[${value.map(canonical).join(",")}]` : value && typeof value === "object" ? `{${Object.keys(value).sort().map(key => `${JSON.stringify(key)}:${canonical(value[key])}`).join(",")}}` : JSON.stringify(value ?? null);
  function liveState(stream, status = latestStatus) {
    const streamStatus = status?.streams || {}, live = (streamStatus.active || []).find(item => item.id === stream.id);
    const desired = (streamStatus.desired || []).find(item => item.id === stream.id) || stream;
    if (stream.enabled === false) return "disabled";
    if (!live || canonical(live) !== canonical(desired) || canonical(desired) !== canonical({ ...desired, ...stream })) return "pending";
    return "running";
  }
  function render() {
    if (!envelope) return;
    if (!initialized) load(defaults(), false);
    const configured = envelope.config.streams || [];
    const configuredIds = new Set(configured.map(stream => stream.id));
    for (const id of chartHistory.keys()) if (!configuredIds.has(id)) chartHistory.delete(id);
    const query = ($("stream-search")?.value || "").trim().toLowerCase();
    const streams = configured.filter(stream => !query || [stream.id, stream.name, stream.protocol, stream.listen, stream.upstream, ...(stream.backends || []).flatMap(b => [b.id, b.name, b.address])].filter(Boolean).join(" ").toLowerCase().includes(query));
    const active = new Map((latestStatus?.streams?.active || []).map(item => [item.id, item]));
    const sortValue = stream => {
      const state = liveState(stream);
      return ({ name: String(stream.name || stream.id || "").toLowerCase(), id: String(stream.id || "").toLowerCase(), protocol: String(stream.protocol || "tcp"), listen: String(stream.listen || "").toLowerCase(), upstream: String(stream.upstream || "").toLowerCase(), status: state === "disabled" ? 2 : state === "running" ? 0 : 1, maxConnections: Number(stream.max_connections || 0), idleTimeout: Number(stream.idle_timeout_seconds || 0) })[listPrefs.sort];
    };
    streams.sort((left, right) => { const a = sortValue(left), b = sortValue(right); const result = typeof a === "number" && typeof b === "number" ? a - b : compareText(a, b); return listPrefs.descending ? -result : result; });
    const cards = streams.map(stream => {
      const box = el("article", undefined, "vhost-card stream-card"); box.dataset.streamCard = stream.id;
      const head = el("div", undefined, "vhost-card-head"), identity = el("div", undefined, "vhost-card-identity"), title = el("div", undefined, "vhost-title-line");
      const state = liveState(stream), backends = stream.backends?.length ? stream.backends : [backendDefaults(0, stream.upstream)];
      const statePill = el("span", t({ disabled: "vhDisabled", pending: "streamPendingRestart", running: "streamRunning" }[state]), `pill${state === "running" ? " live" : state === "pending" ? " warn" : ""}`); statePill.dataset.streamStatePill = stream.id;
      title.append(el("strong", stream.name || stream.id, "entity-title"), statePill, el("span", String(stream.protocol || "tcp").toUpperCase(), "pill")); if (stream.tls) title.append(el("span", `TLS / ${stream.tls.certificate_id || t("streamTlsDefault").toLowerCase()}`, "pill live"));
      const balance = t(stream.balance === "least_connections" || stream.balance === "least_sessions" ? "streamLeastSessions" : "streamRoundRobin");
      identity.append(title, el("div", `${stream.id} / ${stream.listener_id ? `${stream.listener_id} (${stream.listen || "-"})` : (stream.listen || "-")} / ${backends.length} ${t(pluralKey("streamBackendCount", backends.length))} / ${balance}`, "vhost-hosts")); head.append(identity);
      const actions = el("div", undefined, "entity-actions");
      actions.append(button("edit", () => { window.rustProxyDrafts.prepare(); load(structuredClone(stream)); }), button("copyEntry", () => { window.rustProxyDrafts.prepare(); const copy = structuredClone(stream); copy.id = ""; copy.name = ""; copy.listen = ""; copy.listener_id = null; load(copy); }), button("remove", async () => {
        if (busy || !(await appConfirm(t("streamDelete"), { danger: true }))) return; const next = structuredClone(envelope.config); next.streams = (next.streams || []).filter(item => item.id !== stream.id); if (await saveSection("streams", next.streams || [])) { if (editing === stream.id) load(); render(); }
      }));
      const toggle = button(stream.enabled === false ? "redirectEnable" : "redirectDisable", () => toggleEnabled(stream)); if (stream.enabled !== false) toggle.classList.add("danger-quiet"); actions.prepend(toggle);
      head.append(actions); box.append(head);

      const details = el("div", undefined, "vhost-detail-strip");
      const checked = backends.filter(backend => backend.health?.mode && backend.health.mode !== "off").length;
      const healthValue = el("b", checked ? `${t(stream.protocol === "udp" ? "streamChipUdpProbe" : "streamHealthTcp")} / ${checked}/${backends.length}` : t("streamChipNoHealth")); healthValue.dataset.streamHealthSummary = stream.id;
      const metricsValue = stream.metrics_enabled == null ? t("streamMetricsDefaultOff") : t(stream.metrics_enabled ? "streamMetricsOn" : "streamMetricsOff");
      const limits = `${stream.max_connections} ${t("streamLimitConnections")} / ${t("streamIdleShort").toLowerCase()} ${stream.idle_timeout_seconds} s${stream.protocol === "tcp" ? ` / ${t("streamConnectShort")} ${stream.connect_timeout_seconds ?? 5} s` : ""}`;
      for (const [key, value] of [["streamHealthTab", healthValue], ["streamLimitsTab", el("b", limits)], ["streamDetailMetrics", el("b", metricsValue)], ["streamUpstream", el("b", stream.upstream || "-")]]) { const item = el("div", undefined, "vhost-detail"); item.append(text("span", key, "small-label"), value); details.append(item); }
      box.append(details);
      const backendBox = el("div", undefined, "redirect-rule-table stream-backend-status");
      for (const [index, backend] of backends.entries()) {
        const row = el("div", undefined, `redirect-rule-line stream-backend-status-row${backend.enabled === false ? " is-disabled" : ""}`);
        const dot = el("span", undefined, `loc-state${backend.enabled === false ? " is-off" : " is-unknown"}`); dot.dataset.streamBackendDot = `${stream.id}|${backend.id}`;
        const health = el("span", t("streamWidgetUnverified"), "fine stream-backend-health-text"); health.dataset.streamBackendStatus = `${stream.id}|${backend.id}`;
        const extra = [backend.drain ? t("streamChipDrain") : "", backend.max_sessions ? `${t("streamChipMax")} ${backend.max_sessions}` : ""].filter(Boolean).join(" / ");
        row.append(el("span", String(index + 1), "loc-order"), dot, el("span", backend.name || backend.id, "loc-id"), el("span", backend.address, "redirect-rule-target"), el("span", `${t("streamWeightShort")} ${backend.weight ?? 1}`, "fine"), health, el("span", extra, "fine"));
        backendBox.append(row);
      }
      box.append(backendBox);

      const live = el("div", undefined, "vhost-live-grid stream-live-grid");
      const metric = (key, suffix) => { const item = el("div", undefined, "vhost-live-metric"); item.append(text("span", key), el("strong", "-")); item.querySelector("strong").dataset[suffix] = stream.id; live.append(item); };
      metric("status", "streamState"); metric("streamActiveSessions", "streamActive"); metric("streamSessionsTotal", "streamSessions"); metric("streamErrors", "streamErrors"); metric("streamRejected", "streamRejected"); metric("streamTransferred", "streamTransferred"); box.append(live);

      const chart = el("div", undefined, "vhost-chart stream-chart"); const chartHead = el("div", undefined, "vhost-chart-head"); chartHead.append(text("span", "streamTrafficChart", "small-label")); const chartValue = el("span", "-", "fine"); chartValue.dataset.streamChartValue = stream.id; chartHead.append(chartValue); chart.append(chartHead);
      const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg"); svg.setAttribute("viewBox", "0 0 320 54"); svg.setAttribute("preserveAspectRatio", "none"); svg.dataset.streamChart = stream.id; svg.setAttribute("aria-label", t("streamTrafficChart"));
      for (const cls of ["stream-chart-rx", "stream-chart-tx"]) { const polyline = document.createElementNS("http://www.w3.org/2000/svg", "polyline"); polyline.setAttribute("class", cls); svg.append(polyline); }
      chart.append(svg); const legend = el("div", undefined, "stream-chart-legend"); legend.append(el("span", `RX / ${t("streamClientToUpstream")}`), el("span", `TX / ${t("streamUpstreamToClient")}`)); chart.append(legend); box.append(chart);
      return box;
    });
    $("stream-list").replaceChildren(...(cards.length ? cards : [text("p", query ? "streamSearchEmpty" : "streamEmpty", "fine")]));
    if (latestStatus) renderStatus(latestStatus);
  }

  function addPoint(history, rx, tx) {
    history.pendingRx += rx; history.pendingTx += tx; history.pendingCount += 1;
    if (history.pendingCount >= history.bucketSize) { history.points.push([history.pendingRx / history.pendingCount, history.pendingTx / history.pendingCount]); history.pendingRx = 0; history.pendingTx = 0; history.pendingCount = 0; }
    if (history.points.length >= 120) { const compacted = []; for (let i = 0; i < history.points.length; i += 2) { const a = history.points[i], b = history.points[i + 1] || a; compacted.push([(a[0] + b[0]) / 2, (a[1] + b[1]) / 2]); } history.points = compacted; history.bucketSize *= 2; }
  }
  function renderStatus(status) {
    const streamStatus = status.streams || {}, metrics = streamStatus.metrics || {}, active = new Map((streamStatus.active || []).map(item => [item.id, item]));
    $("stream-restart-banner").hidden = !streamStatus.restart_required; $("stream-restart-banner").textContent = listenerApplyText(streamStatus.apply_errors);
    const activeList = (streamStatus.active || []).filter(item => item.enabled !== false).map(item => `${String(item.protocol || "tcp").toUpperCase()} ${item.listen} / ${item.upstream}`);
    $("stream-active-summary").textContent = `${t("streamActive")}: ${activeList.join(" | ") || t("streamNone")}`;
    const now = performance.now();
    for (const desired of envelope?.config.streams || []) {
      const id = desired.id, live = active.get(id), data = metrics[id];
      for (const backend of data?.backends || []) {
        const key = `${id}|${backend.id}`, label = `${t(`streamHealthState_${backend.status}`)}${backend.health?.latency_ms != null ? ` / ${backend.health.latency_ms} ms` : ""} / ${fmt(backend.active)} ${t("streamActiveSessions").toLowerCase()}`;
        if (currentPanel === "streams") {
          const node = document.querySelector(`[data-stream-backend-status="${CSS.escape(key)}"]`); if (node) { node.textContent = label; node.title = backend.health?.last_error || ""; }
          const dot = document.querySelector(`[data-stream-backend-dot="${CSS.escape(key)}"]`); if (dot) { dot.classList.toggle("is-bad", backend.status === "unhealthy"); dot.classList.toggle("is-ok", backend.status === "healthy"); dot.classList.toggle("is-unknown", !["healthy", "unhealthy"].includes(backend.status)); }
        }
        if (editing === id && backendList) for (const row of backendList.children) if (row._summary && get(row, "backend-id").value.trim() === backend.id) { row._summary.sumLive.textContent = label; row._summary.sumState.classList.toggle("is-bad", backend.status === "unhealthy"); }
      }
      const stateKey = liveState(desired, status), state = t({ disabled: "vhDisabled", pending: "streamPendingRestart", running: "streamRunning" }[stateKey]);
      const applyError = (streamStatus.apply_errors || []).find(item => item.id === id);
      document.querySelectorAll(`[data-stream-state-pill="${CSS.escape(id)}"]`).forEach(node => { node.textContent = applyError ? t("streamApplyFailed") : state; node.title = applyError?.error || ""; node.className = `pill${stateKey === "running" ? " live" : applyError ? " danger" : stateKey === "pending" ? " warn" : ""}`; });
      const set = (suffix, value) => document.querySelectorAll(`[data-${suffix.replace(/[A-Z]/g, c => `-${c.toLowerCase()}`)}="${CSS.escape(id)}"]`).forEach(node => node.textContent = value);
      set("streamState", state); set("streamActive", data ? fmt(data.active) : "-"); set("streamSessions", data ? fmt(data.sessions_total) : "-"); set("streamErrors", data ? fmt(data.errors) : "-"); set("streamRejected", data ? fmt(data.rejected) : "-"); set("streamTransferred", data ? bytes((Number(data.bytes_in) || 0) + (Number(data.bytes_out) || 0)) : "-");
      if (!data || currentPanel !== "streams") continue;
      const history = chartHistory.get(id) || { last: null, points: [], bucketSize: 1, pendingRx: 0, pendingTx: 0, pendingCount: 0 };
      const sample = rustProxyRateSampling.difference(history.last, [Number(data.bytes_in) || 0, Number(data.bytes_out) || 0], now, rustProxyRateSampling.cadence("overview_seconds"));
      const pausedRate = history.last !== null && sample.deltas === null;
      history.last = sample.next;
      const rx = sample.deltas ? sample.deltas[0] / sample.seconds : 0, tx = sample.deltas ? sample.deltas[1] / sample.seconds : 0;
      if (!pausedRate) addPoint(history, rx, tx);
      chartHistory.set(id, history);
      const points = history.pendingCount ? [...history.points, [history.pendingRx / history.pendingCount, history.pendingTx / history.pendingCount]] : history.points;
      const peak = Math.max(1, ...points.flat()); const toPoints = index => points.map((pair, pointIndex) => `${pointIndex * 320 / Math.max(1, points.length - 1)},${50 - pair[index] / peak * 44}`).join(" ");
      const svg = document.querySelector(`[data-stream-chart="${CSS.escape(id)}"]`); svg?.querySelector(".stream-chart-rx")?.setAttribute("points", toPoints(0)); svg?.querySelector(".stream-chart-tx")?.setAttribute("points", toPoints(1));
      window.rustProxyChartScale.axes(svg, peak, "bytes/s", points.length,
        { top: 6 / 54, bottom: 50 / 54 });
      const label = document.querySelector(`[data-stream-chart-value="${CSS.escape(id)}"]`); if (label) label.textContent = pausedRate ? "RX - / TX -" : `RX ${bytes(Math.round(rx))}/s / TX ${bytes(Math.round(tx))}/s`;
    }
    if (editing) { const data = metrics[editing]; setStreamLive(data ? `${t("streamActiveSessions")}: ${fmt(data.active)} / RX ${bytes(data.bytes_in)} / TX ${bytes(data.bytes_out)} / ${t("streamErrors")}: ${fmt(data.errors)}` : t("streamNoLiveMetrics")); }
  }

  form.addEventListener("input", changed); form.addEventListener("change", changed);
  form.addEventListener("submit", async event => {
    event.preventDefault(); if (!envelope || busy) return;
    const invalid = [...form.elements].find(input => input.willValidate && !input.checkValidity()); if (invalid) { activateTab(invalid.closest(".vh-group")?.dataset.tab || "details"); invalid.reportValidity(); return; }
    if (revision !== envelope.revision) { toast(t("stale"), true); return; }
    try {
      const value = collect(), next = structuredClone(envelope.config); next.streams ||= [];
      if (next.streams.some(stream => stream.id === value.id && stream.id !== editing)) throw new Error(t("streamDuplicate"));
      if (!editing && next.streams.length >= 128) throw new Error(t("streamLimit"));
      const index = next.streams.findIndex(stream => stream.id === editing); if (index < 0) next.streams.push(value); else next.streams[index] = value;
      if (await saveSection("streams", next.streams || [])) { dirty = false; load(value, false); dialog.close(); render(); }
    } catch (error) { toast(error.message, true); }
  });
  $("stream-new").addEventListener("click", () => { window.rustProxyDrafts.prepare(); load(); });
  $("stream-listener-add").addEventListener("click", openListenerSettings);
  $("stream-search").addEventListener("input", render);
  $("stream-sort")?.addEventListener("change", event => { listPrefs.sort = event.target.value; void saveListPrefs(); render(); });
  $("stream-sort-direction")?.addEventListener("click", () => { listPrefs.descending = !listPrefs.descending; syncSortDirection(); void saveListPrefs(); render(); });
  $("stream-close").addEventListener("click", closeEditor);
  $("stream-reset").addEventListener("click", async () => { if (await allowDiscard()) load(editing ? structuredClone((envelope?.config.streams || []).find(item => item.id === editing) || defaults()) : defaults()); });
  dialog.addEventListener("cancel", event => { event.preventDefault(); closeEditor(); });
  window.rustProxyDrafts.register("stream", { labelKey: "streams", isOpen: () => dialog.open, isDirty: () => dirty, suspend: suspendDraft, restore: restoreDraft, close: () => { dirty = false; if (dialog.open) dialog.close(); } });
  window.rustProxyStreams = { render, renderStatus, applyPreferences, reset() { dialog.close(); editing = null; revision = null; dirty = false; initialized = false; listPrefs = { sort: "name", descending: false }; chartHistory.clear(); container.replaceChildren(); $("stream-search").value = ""; $("stream-list").replaceChildren(); if ($("stream-sort")) $("stream-sort").value = listPrefs.sort; syncSortDirection(); } };
  if (envelope) render(); if (latestStatus) renderStatus(latestStatus);
})();
