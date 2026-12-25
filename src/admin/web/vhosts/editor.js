function basicAuthEditor(parent, settings = {}) {
  const realm = field(parent, "basic-realm", "basicRealm", settings.realm || "Restricted", "text", { maxLength: 128 });
  const secure = field(parent, "basic-tls", "basicRequireTls", settings.require_tls !== false, "checkbox", { switch: true }), forward = field(parent, "basic-forward", "basicForward", settings.forward_credentials, "checkbox", { switch: true });
  const rows = el("div", undefined, "vh-wide basic-users"); parent.append(rows); let sequence = 0;
  function add(user = {}) {
    if (rows.children.length >= 64) { toast(t("basic.too_many_users"), true); return; } const row = el("div", undefined, "basic-user");
    const username = field(row, "basic-username", "username", user.username || "", "text", { maxLength: 128 });
    const password = field(row, "basic-password", "basicPassword", "", "password", { maxLength: 128 }); password.autocomplete = "new-password"; password.placeholder = user.password_hash ? t("basicKeepPassword") : t("basicPassword");
    const state = el("span", user.password_hash ? t("basicHashSaved") : t("basicHashRequired"), "fine"); row.append(state, button("remove", () => { row.remove(); changed(); })); row.userHash = user.password_hash || ""; row.sequence = ++sequence; rows.append(row);
    row.prepare = async () => { if (!password.value) { if (!row.userHash) throw new Error(t("basicHashRequired")); return; } const name = username.value.trim(), secret = password.value, epoch = draftEpoch; const result = await api("/api/basic-auth/hash", { method: "POST", body: JSON.stringify({ username: name, password: secret }) }); if (epoch !== draftEpoch || !row.isConnected || password.value !== secret || username.value.trim() !== name) throw new Error(t("vhUnsaved")); row.userHash = result.password_hash; password.value = ""; password.placeholder = t("basicKeepPassword"); state.textContent = t("basicHashSaved"); };
  }
  for (const user of settings.users || []) add(user); parent.append(button("basicAddUser", () => { add(); changed(); })); note(parent, "basicHelp");
  return { async prepare() { for (const row of rows.children) await row.prepare(); }, read: () => ({ enabled: selectedAuthentication().provider === "basic", realm: realm.value.trim(), require_tls: secure.checked, forward_credentials: forward.checked, users: [...rows.children].map(row => ({ username: str("basic-username", row), password_hash: row.userHash })) }) };
}

function hostTagEditor(parent, hosts = [], onUpdate = () => { }) {
  const wrapper = el("div", undefined, "vh-field vh-wide host-chip-field"); wrapper.append(text("span", "vhHosts"));
  const hidden = document.createElement("textarea"); hidden.name = "hosts"; hidden.hidden = true;
  const box = el("div", undefined, "host-chip-editor"), input = document.createElement("input"); input.type = "text"; input.maxLength = 253; input.placeholder = "app.example.com / *.example.com"; input.setAttribute("aria-label", t("vhHostAdd"));
  const values = [];
  const normalize = raw => {
    let value = raw.trim().toLowerCase().replace(/\.$/, ""); if (!value) return null; const wildcard = value.startsWith("*."); const base = wildcard ? value.slice(2) : value;
    if (base.length > 253 || !/^[a-z0-9.-]+$/.test(base) || base.startsWith(".") || base.endsWith(".") || base.split(".").some(part => !part || part.length > 63 || part.startsWith("-") || part.endsWith("-"))) throw new Error(t("vhHostInvalid"));
    if (wildcard && !base.includes(".")) throw new Error(t("vhHostInvalid")); return wildcard ? `*.${base}` : base;
  };
  const sync = () => { hidden.value = values.join("\n"); onUpdate([...values]); box.querySelectorAll(".host-chip").forEach(node => node.remove()); for (const value of values) { const chip = el("span", undefined, "host-chip"); chip.append(el("span", value)); const remove = el("button", "×"); remove.type = "button"; remove.setAttribute("aria-label", `${t("remove")} ${value}`); remove.addEventListener("click", () => { values.splice(values.indexOf(value), 1); sync(); changed(); }); chip.append(remove); box.insertBefore(chip, input); } };
  const add = raw => { const value = normalize(raw); if (!value || values.includes(value)) return; values.push(value); sync(); changed(); };
  const consume = raw => { for (const part of raw.split(/[\s,]+/).filter(Boolean)) add(part); input.value = ""; };
  input.addEventListener("keydown", event => { if (event.key === "Enter" || event.key === ",") { event.preventDefault(); try { consume(input.value); } catch (error) { toast(error.message, true); } } });
  input.addEventListener("blur", () => { if (!input.value.trim()) return; try { consume(input.value); } catch (error) { toast(error.message, true); } });
  input.addEventListener("paste", event => { const textValue = event.clipboardData?.getData("text") || ""; if (!/[\s,]/.test(textValue.trim())) return; event.preventDefault(); try { consume(textValue); } catch (error) { toast(error.message, true); } });
  box.append(input); wrapper.append(hidden, box, text("p", "vhHostsHelp", "fine")); parent.append(wrapper); for (const host of hosts) { try { add(host); } catch { } } dirty = false;
  return () => { if (input.value.trim()) consume(input.value); if (!values.length) throw new Error(t("vhHostRequired")); return [...values]; };
}

const authMethodsByProvider = {
  none: [], basic: ["basic"], tinyauth: ["forward_auth", "oidc"],
  authelia: ["forward_auth", "oidc"], authentik: ["forward_auth", "oidc"],
  pocket_id: ["oidc"], custom: ["oidc"]
};
function inferredAuthentication(value) {
  if (value.authentication?.provider && value.authentication?.method) return value.authentication;
  if (value.basic_auth?.enabled) return { provider: "basic", method: "basic" };
  for (const provider of ["tinyauth", "authelia", "authentik"]) {
    if (value[provider]?.enabled) return { provider, method: "forward_auth" };
  }
  if (value.oidc?.enabled) return { provider: "custom", method: "oidc" };
  return { provider: "none", method: "none" };
}
function selectedAuthentication() {
  const provider = str("auth-provider"), method = str("auth-method");
  return provider === "none" ? { provider, method: "none" } : { provider, method };
}

function readForwardProvider(id) {
  const value = key => str(`${id}-${key}`);
  return {
    enabled: selectedAuthentication().provider === id && selectedAuthentication().method === "forward_auth",
    url: value("url"), login_url: id === "authelia" ? value("login") : "",
    allow_private: yes(`${id}-private`), redirect_forbidden: yes(`${id}-redirect-forbidden`),
    connect_timeout_seconds: num(`${id}-connect`), timeout_seconds: num(`${id}-timeout`),
    request_headers: lines(value("request-headers")), response_headers: lines(value("response-headers")),
    address_allowlist: lines(value("allowlist")), tls_ca_pem: nullable(`${id}-ca`),
  };
}

function load(value = defaults(), migrationIds = [], show = true) {
  draftEpoch++; stagedCertificates = []; uploading = false; backendHealthEditorControl = null;
  editing = value.id || null; revision = envelope?.revision ?? null; dirty = false; initialized = true;
  container.replaceChildren(); $("vhost-editing").textContent = t(editing ? "vhEditLabel" : "vhNewLabel");
  let g = group("vhEditor"); const basicFields = subsection(g, "vhGeneralDetailsSection");
  const vhostIdInput = field(basicFields, "id", "vhId", value.id, "text", { required: true, maxLength: 64, pattern: "[A-Za-z0-9_\\-]{1,64}" }); if (editing) note(basicFields, "vhIdRenameHelp");
  let refreshCanonical = () => { }, vhostAutoId = null, vhostAutoCertificate = null;
  vhostAutoId = window.rustProxyAutoId.attach(vhostIdInput, { text: () => lines(read("hosts")?.value || "")[0] || "", taken: () => (envelope?.config.vhosts || []).map(item => item.id), resettable: !editing });
  const enabledControl = field(basicFields, "enabled", "enableSetting", value.enabled !== false, "checkbox", { switch: true });
  window.rustProxyEnableControl(enabledControl, "vhEnableHint");
  const enabledLabel = enabledControl.closest("label");
  enabledLabel?.querySelector(".vh-enable-hint")?.remove();
  enabledLabel?.classList.add("vh-enable-no-hint");
  const mainSource = field(basicFields, "source-type", "sourceType", value.source?.type || "reverse_proxy", "select", { values: [["reverse_proxy", "sourceReverseProxy"], ["web_server", "sourceWebServer"]] });
  const mainWebService = field(basicFields, "source-web-service", "webService", value.source?.web_service_id || "", "select"); fillWebServices(mainWebService, value.source?.web_service_id || "");
  const syncMainSource = () => { const web = mainSource.value === "web_server"; mainWebService.disabled = !web; mainWebService.required = web; }; mainSource.addEventListener("change", syncMainSource); syncMainSource();
  note(basicFields, "sourceHelp");
  const websocketFields = subsection(g, "vhWebsocketOptionsSection");
  const websocketEnabled = field(websocketFields, "websockets", "vhWebsockets", value.websockets !== false, "checkbox", { switch: true });
  const websocketModeValue = value.websocket_rfc8441 === true && value.websocket_rfc9220 === true ? "h2h3" : value.websocket_rfc8441 === true ? "h2" : value.websocket_rfc9220 === true ? "h3" : "h1";
  const websocketMode = field(websocketFields, "websocket-mode", "vhWebsocketMode", websocketModeValue, "select", { values: [["h1", "vhWebsocketH1"], ["h2", "vhWebsocketH2Fallback"], ["h3", "vhWebsocketH3Fallback"], ["h2h3", "vhWebsocketH2H3Fallback"]] });
  note(websocketFields, "vhWebsocketTransportHelp");
  const websocketLegacy = field(websocketFields, "websocket-legacy-support", "vhWebsocketLegacySupport", value.websocket_legacy_support === true, "checkbox", { switch: true });
  note(websocketFields, "vhWebsocketLegacySupportHelp");
  g = group("vhFrontends");
  readHosts = hostTagEditor(g, value.frontend?.hosts || [], hosts => { refreshCanonical(hosts); vhostAutoId?.refresh(); vhostAutoCertificate?.refresh(hosts); });
  if (!editing) g.lastElementChild?.after(vhostIdInput.closest("label"));
  const bindingControl = window.rustProxyIntegrations.bindings(g, value.frontend?.listener_ids || [], !editing); readBindings = bindingControl.read;
  note(g, "listenerDefaultPortsHint");
  field(g, "force-ssl", "vhForceSsl", value.force_ssl === true, "checkbox", { switch: true });
  note(g, "vhForceSslHelp");
  const wwwPanel = el("section", undefined, "vh-wide vh-www-panel");
  const wwwHeader = el("div", undefined, "vh-www-header");
  const wwwTitle = text("strong", "vhWwwPanelTitle", "vh-www-title");
  const wwwHostCount = el("span", "", "vh-www-host-count");
  const wwwRedirect = field(wwwHeader, "www-redirect", "vhWwwEnable", value.www_redirect === true, "checkbox", { switch: true });
  wwwRedirect.closest("label").classList.add("vh-www-toggle");
  wwwHeader.prepend(wwwTitle, wwwHostCount);
  const wwwInactive = text("p", "vhWwwInactive", "fine vh-www-inactive");
  const wwwDetails = el("div", undefined, "vh-www-details");
  wwwDetails.id = "vh-www-details";
  wwwRedirect.setAttribute("aria-controls", wwwDetails.id);
  const wwwLabel = text("p", "vhWwwRedirectTarget", "vh-www-option-title");
  const wwwChoices = el("div", undefined, "vh-www-choices");
  wwwChoices.setAttribute("role", "radiogroup");
  wwwChoices.setAttribute("aria-label", t("vhWwwRedirectTarget"));
  const wwwTarget = document.createElement("input");
  wwwTarget.type = "hidden"; wwwTarget.name = "www-redirect-target";
  const wwwNoHosts = text("p", "vhWwwNoHosts", "fine vh-www-no-hosts");
  const wwwOther = el("div", undefined, "vh-www-other");
  const wwwHelp = text("p", "vhWwwRedirectHelp", "fine vh-www-help");
  wwwDetails.append(wwwLabel, wwwChoices, wwwNoHosts, wwwOther, wwwHelp);
  wwwPanel.append(wwwHeader, wwwInactive, wwwDetails, wwwTarget);
  g.append(wwwPanel);
  let selectedCanonical = value.www_redirect_target || (value.frontend?.hosts || []).find(host => !host.startsWith("*.")) || "";
  const syncCanonical = () => {
    const allHosts = lines(read("hosts").value);
    const exactHosts = allHosts.filter(host => !host.startsWith("*.") && !/^[\d.:]+$/.test(host));
    const bases = [...new Set(exactHosts.map(host => host.startsWith("www.") ? host.slice(4) : host))]
      .filter(base => !/^[\d.:]+$/.test(base) && `www.${base}`.length <= 253);
    const options = bases.flatMap(base => [base, `www.${base}`]);
    if (!options.includes(selectedCanonical)) selectedCanonical = exactHosts[0] || "";
    wwwTarget.value = selectedCanonical;
    wwwHostCount.textContent = t("vhWwwSharedCount").replace("{count}", String(allHosts.length));
    wwwChoices.replaceChildren();
    for (const base of bases) {
      const pair = el("div", undefined, "vh-www-domain-pair");
      pair.append(el("strong", base, "vh-www-domain-label"));
      const directions = el("div", undefined, "vh-www-pair-directions");
      for (const target of [base, `www.${base}`]) {
        const companion = target === base ? `www.${base}` : base;
        const choice = el("label", undefined, "vh-www-choice");
        if (target === selectedCanonical) choice.classList.add("is-selected");
        const radio = document.createElement("input"); radio.type = "radio"; radio.name = "www-canonical-choice";
        radio.value = target; radio.checked = target === selectedCanonical;
        const copy = el("span", undefined, "vh-www-choice-copy");
        copy.append(el("strong", target), el("span", `${companion} \u2192 ${target}`, "vh-www-route"));
        choice.append(radio, copy);
        radio.addEventListener("change", () => {
          if (!radio.checked) return;
          selectedCanonical = target;
          syncCanonical();
          changed();
        });
        directions.append(choice);
      }
      pair.append(directions); wwwChoices.append(pair);
    }
    const companion = selectedCanonical.startsWith("www.") ? selectedCanonical.slice(4) : `www.${selectedCanonical}`;
    const aliases = allHosts.filter(host => host !== selectedCanonical && host !== companion);
    wwwOther.replaceChildren();
    if (aliases.length) {
      wwwOther.append(text("span", "vhWwwOtherDomains"));
      for (const host of aliases) wwwOther.append(el("code", host, "vh-www-alias"));
    }
    wwwNoHosts.hidden = bases.length > 0;
    wwwRedirect.disabled = !bases.length;
    if (!bases.length) wwwRedirect.checked = false;
    wwwDetails.hidden = false;
    wwwInactive.hidden = wwwRedirect.checked;
    wwwRedirect.setAttribute("aria-expanded", "true");
    wwwPanel.classList.toggle("is-enabled", wwwRedirect.checked);
  };
  refreshCanonical = syncCanonical;
  wwwRedirect.addEventListener("change", () => { syncCanonical(); changed(); });
  syncCanonical();
  field(g, "forward-client-ip", "vhForwardClientIp", value.forward_client_ip !== false, "checkbox", { switch: true });
  note(g, "vhForwardClientIpHelp");
  field(g, "cloudflare-client-ip", "vhCloudflareClientIp", value.cloudflare_client_ip === true, "checkbox", { switch: true });
  const protocolRow = el("div", undefined, "vh-wide protocol-toggle-row"); g.append(protocolRow);
  const h2Enabled = field(protocolRow, "http2-enabled", "vhHttp2Enabled", value.http2_enabled !== false, "checkbox", { switch: true });
  const h3Enabled = field(protocolRow, "http3-enabled", "vhHttp3Enabled", value.http3_enabled !== false, "checkbox", { switch: true });
  note(g, "vhFrontendProtocolsHelp"); note(g, "vhFrontendSelectionOnly");
  const syncFrontendTransports = () => {
    const capabilities = bindingControl.capabilities();
    h2Enabled.disabled = !capabilities.http2; h3Enabled.disabled = !capabilities.http3;
    if (!capabilities.http2) h2Enabled.checked = false;
    if (!capabilities.http3) h3Enabled.checked = false;
    const h2Available = capabilities.http2 && h2Enabled.checked;
    const h3Available = capabilities.http3 && h3Enabled.checked;
    websocketMode.disabled = !websocketEnabled.checked;
    websocketLegacy.disabled = !websocketEnabled.checked;
    const optionH2 = websocketMode.querySelector('option[value="h2"]');
    const optionH3 = websocketMode.querySelector('option[value="h3"]');
    const optionH2H3 = websocketMode.querySelector('option[value="h2h3"]');
    optionH2.disabled = !h2Available;
    optionH3.disabled = !h3Available;
    optionH2H3.disabled = !h2Available || !h3Available;
    const selected = websocketMode.value;
    if ((selected === "h2" && !h2Available) || (selected === "h3" && !h3Available) || (selected === "h2h3" && (!h2Available || !h3Available))) {
      websocketMode.value = selected === "h2h3" && h2Available ? "h2" : selected === "h2h3" && h3Available ? "h3" : "h1";
    }
  };
  websocketEnabled.addEventListener("change", syncFrontendTransports);
  bindingControl.onChange(syncFrontendTransports);
  h2Enabled.addEventListener("change", syncFrontendTransports);
  h3Enabled.addEventListener("change", syncFrontendTransports);
  syncFrontendTransports();
  g = group("vhBackendPool"); const members = el("div", undefined, "vh-wide vh-members"); g.append(members);
  (value.backends || []).forEach(m => memberRow(members, m)); g.append(button("vhAddBackend", () => { memberRow(members); changed(); }));
  g = group("vhHeadersPreview"); headersPreviewControl = headersPreview(g);
  g = group("vhBackendDiagnostics");
  const diagnosticCards = el("div", undefined, "vh-wide hdr-cards"); g.append(diagnosticCards);
  diagnosticCard(diagnosticCards, {
    name: "timing-headers", key: "vhTimingHeaders", checked: value.timing_headers === true, header: "Server-Timing", example: "proxy;dur=1.8, upstream;dur=12.4", help: "hdrCardTimingHelp", extra: body => {
      field(body, "timing-header-names", "vhTimingHeaderNames", value.timing_header_names || "standard", "select", { values: [["standard", "vhTimingHeaderNamesStandard"], ["cdn", "vhTimingHeaderNamesCdn"], ["legacy", "vhTimingHeaderNamesLegacy"]] });
      field(body, "timing-allow-origin", "vhTimingAllowOrigin", (value.timing_allow_origin || []).join(", "), "text", { maxLength: 2048 }).placeholder = "https://app.example.com";
    }
  });
  diagnosticCard(diagnosticCards, { name: "backend-header", key: "vhBackendHeader", checked: value.backend_header === true, header: "X-Rust-Proxy-Backend", example: `${value.id || "vhost"}/${(value.backends || [])[0]?.id || "origin-1"}`, help: "hdrCardBackendHelp" });
  diagnosticCard(diagnosticCards, { name: "backend-timing-header", key: "vhBackendTimingHeader", checked: value.backend_timing_header === true, header: "X-RustProxy-Backend-Time", example: "12.40ms", help: "hdrCardBackendTimeHelp" });
  note(g, "vhBackendDiagnosticsHelp");
  const diagnosticPresets = el("div", undefined, "vh-wide hdr-presets"); diagnosticPresets.append(text("span", "hdrPresets", "hdr-vars-label"));
  const presetButtons = [];
  const syncPresets = () => { const current = safeHeaders(); for (const [preset, node] of presetButtons) { const exists = (current[preset.direction] || []).some(rule => rule.name?.toLowerCase() === preset.rule.name.toLowerCase()); node.disabled = exists; node.classList.toggle("is-added", exists); node.title = exists ? t("hdrPresetExists").replace("{name}", preset.rule.name) : `${t(preset.direction === "request" ? "hdrPreviewRequest" : "hdrPreviewResponse")}: ${preset.rule.name}: ${preset.rule.value}`; } };
  const safeHeaders = () => { try { return vhostHeadersControl?.read() || {}; } catch { return {}; } };
  for (const preset of DIAGNOSTIC_PRESETS) {
    const node = button(preset.key, () => {
      if (!vhostHeadersControl) return;
      vhostHeadersControl.add(preset.direction, { ...preset.rule }); toast(t("hdrPresetAdded").replace("{name}", preset.rule.name)); syncPresets();
      container.querySelector(".hdr-rules-anchor")?.scrollIntoView({ behavior: "smooth", block: "start" });
    }, "quiet lb-preset");
    presetButtons.push([preset, node]); diagnosticPresets.append(node);
  }
  g.append(diagnosticPresets); note(g, "hdrPresetsHelp");
  presetsRefresh = syncPresets;
  const proxyTimeouts = { ...defaultProxyTimeouts(), ...(value.proxy_timeouts || {}) };
  g = group("vhProxyTimeouts");
  field(g, "proxy-connect-timeout", "vhProxyConnectTimeout", proxyTimeouts.connect_timeout_seconds ?? 10, "number", { required: true, min: 1, max: 300 });
  field(g, "proxy-header-timeout", "vhProxyHeaderTimeout", proxyTimeouts.response_header_timeout_seconds ?? 120, "number", { required: true, min: 1, max: 86400 });
  field(g, "proxy-read-timeout", "vhProxyReadTimeout", proxyTimeouts.read_timeout_seconds ?? 60, "number", { required: true, min: 1, max: 86400 });
  field(g, "proxy-send-timeout", "vhProxySendTimeout", proxyTimeouts.send_timeout_seconds ?? 60, "number", { required: true, min: 1, max: 86400 });
  note(g, "vhProxyTimeoutsHelp");
  const settings = value.load_balancing || {}, health = settings.health_check || {}, keepalive = settings.keepalive || {}, retry = settings.retry || {}, sticky = settings.sticky || {};
  g = group("vhBalancing");
  const schedulingFields = subsection(g, "vhBalancerAlgorithmSection");
  vhostBalancingControl = balancingEditor(schedulingFields, { names: "", value: settings, members: balancingMembers, poolId: () => str("id"), onChange: changed });
  members.addEventListener("input", () => vhostBalancingControl?.refresh()); members.addEventListener("change", () => vhostBalancingControl?.refresh());
  field(schedulingFields, "slow-start", "vhSlowStart", settings.slow_start_seconds ?? 10, "number", { required: true, min: 0, max: 300 });
  const retryFields = subsection(g, "vhBalancerRetrySection");
  field(retryFields, "retry-max", "vhRetryMax", retry.max_retries ?? 1, "number", { required: true, min: 0, max: 3 });
  field(retryFields, "retry-connect", "vhRetryConnect", retry.retry_connect_errors !== false, "checkbox", { switch: true });
  field(retryFields, "retry-timeouts", "vhRetryTimeouts", retry.retry_timeouts !== false, "checkbox", { switch: true });
  field(retryFields, "retry-statuses", "vhRetryStatuses", (retry.retry_statuses || [502, 503, 504]).join(", "), "text", { maxLength: 64 });
  note(retryFields, "vhRetryHelp");
  const keepaliveFields = subsection(g, "vhBalancerKeepaliveSection");
  field(keepaliveFields, "keepalive", "vhKeepalive", keepalive.enabled !== false, "checkbox", { switch: true });
  field(keepaliveFields, "idle-timeout", "vhIdleTimeout", keepalive.idle_timeout_seconds ?? 30, "number", { required: true, min: 1, max: 3600 });
  field(keepaliveFields, "max-idle", "vhMaxIdle", keepalive.max_idle_per_host ?? 64, "number", { required: true, min: 1, max: 64 });
  field(keepaliveFields, "tcp-keepalive", "vhTcpKeepalive", keepalive.tcp_keepalive_seconds ?? 30, "number", { required: true, min: 1, max: 3600 });
  field(keepaliveFields, "pool-recycle-requests", "vhPoolRecycleRequests", keepalive.pool_recycle_requests ?? 25000, "number", { required: true, min: 0, max: 10000000 });
  field(keepaliveFields, "pool-recycle-seconds", "vhPoolRecycleSeconds", keepalive.pool_recycle_seconds ?? 3600, "number", { required: true, min: 0, max: 604800 });
  field(keepaliveFields, "http1-max-buffer", "vhHttp1MaxBuffer", keepalive.http1_max_buffer_bytes ?? 131072, "number", { required: true, min: 8192, max: 1048576 });
  note(keepaliveFields, "vhPoolRecycleHelp");
  g = group("vhHealth"); { const live = el("p", $("vhost-health-live")?.textContent || "", "vh-live-summary vh-live-summary-tab vh-wide"); live.id = "vhost-health-live-tab"; live.hidden = $("vhost-health-live")?.hidden === true; g.append(live); }
  const healthMode = field(g, "health-mode", "vhHealthMode", health.mode || "tcp", "select", { values: [["off", "vhOff"], ["tcp", "vhTcp"], ["http", "vhHttp"]] });
  const healthOffWarning = note(g, "vhHealthOffWarning"); const syncHealthWarning = () => { healthOffWarning.hidden = healthMode.value !== "off"; }; healthMode.addEventListener("change", syncHealthWarning); syncHealthWarning();
  field(g, "health-path", "vhHealthPath", health.path || "/", "text", { required: true, maxLength: 1024 });
  field(g, "health-host", "vhHealthHost", health.host || "", "text", { maxLength: 260 });
  field(g, "health-port", "vhHealthPort", health.port ?? "", "number", { min: 1, max: 65535, step: 1 }).placeholder = t("vhHealthPortPlaceholder");
  field(g, "health-expect-body", "vhHealthExpectBody", health.expect_body || "", "text", { maxLength: 256 });
  for (const [name, key, val, min, max] of [["interval", "vhInterval", health.interval_ms ?? 5000, 250, 300000], ["timeout", "vhTimeout", health.timeout_ms ?? 2000, 50, 60000], ["slow", "vhSlow", health.slow_response_ms ?? 1500, 0, 60000], ["fall", "vhFall", health.fall ?? 3, 1, 20], ["rise", "vhRise", health.rise ?? 2, 1, 20], ["status-min", "vhStatusMin", health.expected_status_min ?? 200, 100, 599], ["status-max", "vhStatusMax", health.expected_status_max ?? 399, 100, 599]]) field(g, name, key, val, "number", { required: true, min, max }); note(g, "vhHealthNote");
  backendHealthEditorControl = backendHealthEditor(g, members);
  note(g, "backendHealthOverridesHelp");
  const passive = settings.passive_health || {};
  g = group("vhPassiveHealth");
  const passiveEnabled = field(g, "passive-enabled", "vhPassiveEnabled", passive.enabled === true, "checkbox", { switch: true });
  note(g, "vhPassiveHelp");
  const passiveFields = [
    field(g, "passive-connect", "vhPassiveConnect", passive.count_connect_errors !== false, "checkbox", { switch: true }),
    field(g, "passive-timeouts", "vhPassiveTimeouts", passive.count_timeouts !== false, "checkbox", { switch: true }),
    field(g, "passive-io", "vhPassiveIo", passive.count_io_errors !== false, "checkbox", { switch: true }),
    field(g, "passive-5xx", "vhPassive5xx", passive.count_http_5xx !== false, "checkbox", { switch: true }),
    field(g, "passive-slow", "vhPassiveSlow", passive.count_slow_responses === true, "checkbox", { switch: true }),
    field(g, "passive-fall", "vhPassiveFall", passive.fall ?? "", "number", { min: 1, max: 20 }),
    field(g, "passive-rise", "vhPassiveRise", passive.rise ?? "", "number", { min: 1, max: 20 })
  ];
  const passive5xx = passiveFields[3], passiveSlow = passiveFields[4];
  const passive5xxWarning = note(g, "vhPassive5xxWarning");
  const passiveSlowWarning = note(g, "vhPassiveSlowWarning");
  const syncPassive = () => {
    passiveFields.forEach(control => { control.disabled = !passiveEnabled.checked; const label = control.closest("label"); if (label) label.hidden = !passiveEnabled.checked; });
    passive5xxWarning.hidden = !passiveEnabled.checked || !passive5xx.checked;
    passiveSlowWarning.hidden = !passiveEnabled.checked || !passiveSlow.checked;
  };
  passiveEnabled.addEventListener("change", syncPassive);
  passive5xx.addEventListener("change", syncPassive);
  passiveSlow.addEventListener("change", syncPassive);
  syncPassive();
  g = group("vhSticky"); field(g, "sticky-mode", "vhStickyMode", sticky.mode || "off", "select", { values: [["off", "vhOff"], ["cookie", "vhCookie"], ["ip_hash", "vhIpHash"]] });
  field(g, "cookie-name", "vhCookieName", sticky.cookie_name || "", "text", { maxLength: 96, pattern: "[A-Za-z0-9_\\-]*" });
  field(g, "cookie-ttl", "vhCookieTtl", sticky.ttl_seconds ?? 3600, "number", { required: true, min: 60, max: 604800 }); note(g, "vhStickyNote");
  const rate = value.rate_limit || {}, access = rate.country_access || {}, methodPolicy = value.method_policy || {};
  g = group("vhTrafficPolicy");
  const aclFields = subsection(g, "vhAclProfile");
  const selectedProfiles = new Set([value.acl_profile_id, ...(value.acl_profile_ids || [])].filter(Boolean));
  const profileBox = el("div", undefined, "vh-wide vh-acl-profile-picker");
  const choices = window.rustProxyAclPicker.create([...selectedProfiles], "vh-acl-profile-choices");
  profileBox.append(choices);
  const multiWarning = text("p", "multiAclWarning", "fine acl-stack-warning");
  const syncMultiWarning = () => { multiWarning.hidden = choices.querySelectorAll('input:checked').length < 2; };
  choices.addEventListener("change", syncMultiWarning); syncMultiWarning();
  profileBox.append(multiWarning); aclFields.append(profileBox); note(aclFields, "vhAclProfileHelp");

  const bypassAccessFields = subsection(g, "vhSecurityBypassSection");
  const bypassList = field(bypassAccessFields, "security-bypass-cidrs", "vhSecurityBypassList", (value.security_bypass_cidrs || []).join("\n"), "textarea", { rows: 3, maxLength: 4096 });
  bypassList.placeholder = "192.0.2.10\n10.20.0.0/16\n2001:db8::/48";
  note(bypassAccessFields, "vhSecurityBypassHelp");

  const inlineAclFields = subsection(g, "vhIpAccess");
  const aclJson = jsonDrawer(inlineAclFields, { name: "acl", titleKey: "vhAclJson", helpKey: "vhAclJsonHelp", value: value.acl ?? null, maxLength: 32768, validate: validateInlineAcl, apply: data => aclControl.set(data) });
  aclControl = aclEditor(inlineAclFields, value.acl, () => { if (aclControl) { aclJson.target.value = JSON.stringify(aclControl.read(), null, 2); aclJson.refresh(); changed(); } });
  note(inlineAclFields, "vhInlineAclHelp");
  inlineAclFields.append(aclJson.node);

  const methodFields = subsection(g, "vhTrafficMethodsSection");
  field(methodFields, "method-mode", "vhMethodMode", methodPolicy.mode || "off", "select", { values: [["off", "vhOff"], ["allow", "locationMethodAllow"], ["block", "locationMethodBlock"]] });
  window.rustProxyMethodPicker?.attach(field(methodFields, "method-list", "vhMethodList", (methodPolicy.methods || []).join("\n"), "textarea", { rows: 3, maxLength: 1024 }));
  note(methodFields, "vhMethodHelp");

  const mimePolicy = value.content_type_policy || {};
  const mimeFields = subsection(g, "vhContentTypeSection");
  const mimeEnabled = field(mimeFields, "content-type-block-enabled", "vhContentTypeBlock", mimePolicy.enabled === true, "checkbox", { switch: true });
  const mimeList = field(mimeFields, "content-type-block-list", "vhContentTypeList", (mimePolicy.blocked || []).join("\n"), "textarea", { rows: 3, maxLength: 8192 });
  mimeList.placeholder = "multipart/form-data\napplication/*";
  const syncMime = () => { mimeList.disabled = !mimeEnabled.checked; };
  mimeEnabled.addEventListener("change", syncMime); syncMime();
  note(mimeFields, "vhContentTypeHelp");

  const rateFields = subsection(g, "vhTrafficRateSection");
  field(rateFields, "rate-enabled", "vhRateEnabled", rate.enabled === true, "checkbox", { switch: true });
  field(rateFields, "rate-requests", "vhRateRequests", rate.requests ?? 120, "number", { required: true, min: 1, max: 1000000 });
  field(rateFields, "rate-window", "vhRateWindow", rate.window_seconds ?? 60, "number", { required: true, min: 1, max: 3600 });
  field(rateFields, "rate-burst", "vhRateBurst", rate.burst ?? 30, "number", { required: true, min: 0, max: 1000000 });
  note(rateFields, "vhRateHelp");

  const countryFields = subsection(g, "vhTrafficCountrySection");
  const countryMode = field(countryFields, "country-mode", "vhCountryMode", access.mode || "off", "select", { values: [["off", "vhOff"], ["block", "vhCountryBlock"], ["allow", "vhCountryAllow"]] });
  const countryList = field(countryFields, "country-list", "vhCountryList", (access.countries || []).join("\n"), "textarea", { rows: 3, maxLength: 1024 });
  window.rustProxyCountryPicker?.attach(countryList);
  const syncCountryPicker = () => { countryList.disabled = countryMode.value === "off"; };
  countryMode.addEventListener("change", syncCountryPicker); syncCountryPicker();
  note(countryFields, "vhCountryPolicyHelp");

  const countryRateFields = subsection(g, "vhTrafficCountryRatesSection");
  countryRatesReader = countryRateEditor(countryRateFields, rate.country_limits || []);
  const uaRateFields = subsection(g, "vhUaRateTitle");
  uaRatesReader = userAgentRateEditor(uaRateFields, rate.user_agent_limits || [], false);
  const security = value.security_headers || {}, hsts = security.hsts || {};
  g = group("vhSecurity");
  const hstsFields = subsection(g, "vhSecurityHstsSection");
  const hstsOverride = field(hstsFields, "hsts-override", "vhHstsOverride", security.hsts_override === true || hsts.enabled === true, "checkbox", { switch: true });
  const hstsEnabled = field(hstsFields, "hsts", "vhHsts", hsts.enabled === true, "checkbox", { switch: true });
  const hstsAge = field(hstsFields, "hsts-age", "vhHstsAge", hsts.max_age_seconds ?? 31536000, "number", { required: true, min: 0, max: 63072000 });
  const hstsSub = field(hstsFields, "hsts-sub", "vhHstsSub", hsts.include_subdomains === true, "checkbox", { switch: true });
  const hstsPreload = field(hstsFields, "hsts-preload", "vhHstsPreload", hsts.preload === true, "checkbox", { switch: true });
  note(hstsFields, "vhHstsOverrideHelp");
  const syncHsts = () => {
    hstsEnabled.disabled = !hstsOverride.checked;
    for (const control of [hstsAge, hstsSub, hstsPreload]) control.disabled = !hstsOverride.checked || !hstsEnabled.checked;
  };
  hstsOverride.addEventListener("change", syncHsts);
  hstsEnabled.addEventListener("change", syncHsts);
  syncHsts();
  const headersFields = subsection(g, "vhSecurityHeadersSection");
  field(headersFields, "nosniff", "vhNosniff", security.nosniff, "checkbox", { switch: true });
  field(headersFields, "frame", "vhFrame", security.frame_options || "preserve", "select", { values: [["preserve", "vhPreserve"], ["deny", "vhDeny"], ["sameorigin", "vhSameorigin"]] });
  field(headersFields, "referrer", "vhReferrer", security.referrer_policy || "", "text", { maxLength: 8192 });
  field(headersFields, "csp", "vhCsp", security.content_security_policy || "", "textarea", { rows: 2, maxLength: 8192 });
  field(headersFields, "permissions", "vhPermissions", security.permissions_policy || "", "text", { maxLength: 8192 });
  const uaBlock = value.user_agent_blocking || {};
  const uaBlockingFields = subsection(g, "vhUaBlockSection");
  field(uaBlockingFields, "ua-block-enabled", "vhUaBlockEnabled", uaBlock.enabled === true, "checkbox", { switch: true });
  field(uaBlockingFields, "ua-block-patterns", "vhUaBlockPatterns", (uaBlock.patterns || []).join("\n"), "textarea", { rows: 4, maxLength: 32768 });
  note(uaBlockingFields, "vhUaBlockHelp");
  g = group("vhLocations");
  const fallbackFields = subsection(g, "vhErrorFallbackSection");
  errorFallbackFields(fallbackFields, "main-error", value.error_fallback, { target: "vhErrorFallbackTarget", statuses: "vhErrorFallbackStatuses" });
  note(fallbackFields, "vhErrorFallbackHelp");
  const pathsJson = jsonDrawer(g, { name: "paths", titleKey: "vhLocationsJson", helpKey: "vhLocationsJsonHelp", value: value.routes || [], maxLength: 131072, validate: validateLocations, apply: data => locationsReader.set(data) });
  locationsReader = locationsEditor(g, value.routes || [], () => { changed(); pathsJson.refresh(); });
  g.append(pathsJson.node);
  g = group("vhSsl");
  const certificateRow = el("div", undefined, "vh-wide vh-certificate-select-row"); g.append(certificateRow);
  const selector = field(certificateRow, "certificate-id", "vhCertificate", value.certificate_id || "", "select");
  const fillCertificates = () => { const selected = selector.value || value.certificate_id || ""; const inherit = text("option", "vhCertificateDefault"); inherit.value = ""; selector.replaceChildren(inherit, ...[...(envelope?.config.tls?.certificates || []), ...stagedCertificates].map(c => { const o = el("option", c.id); o.value = c.id; return o; })); selector.value = selected; }; fillCertificates();
  vhostAutoCertificate = window.rustProxyAutoCertificate.attach(selector, { auto: !editing, anchor: certificateRow, hosts: () => { try { return readHosts(); } catch { return []; } }, certificates: () => [...(envelope?.config.tls?.certificates || []), ...stagedCertificates] }); vhostAutoCertificate.refresh();
  certificateRow.append(button("certManage", async () => { if (!(await closeEditor())) return; setPanel("tls"); }));
  note(g, "certSelectHint");
  const mismatch = field(g, "allow-certificate-mismatch", "vhCertificateMismatchForce", value.allow_certificate_mismatch === true, "checkbox", { switch: true });
  const mismatchHint = note(g, "vhCertificateMismatchWarning");
  const syncMismatch = () => { mismatch.disabled = !selector.value; if (!selector.value) mismatch.checked = false; mismatchHint.hidden = !mismatch.checked; };
  selector.addEventListener("change", syncMismatch); mismatch.addEventListener("change", syncMismatch); syncMismatch();
  g = group("vhSslSettings");
  const inheritedTlsPolicy = envelope?.config.tls?.policy || { tls12: true, tls13: true, cipher_suites: [] };
  const tlsPolicy = value.tls_policy || inheritedTlsPolicy;
  const customTlsPolicy = field(g, "tls-policy-custom", "vhTlsOverride", value.tls_policy != null, "checkbox", { switch: true }); customTlsPolicy.closest("label")?.classList.add("vh-wide");
  const tls12 = field(g, "tls-policy-12", "tls12", tlsPolicy.tls12 !== false, "checkbox", { switch: true });
  const tls13 = field(g, "tls-policy-13", "tls13", tlsPolicy.tls13 !== false, "checkbox", { switch: true });
  const tlsCiphers = field(g, "tls-policy-ciphers", "tlsCiphers", (tlsPolicy.cipher_suites || []).join("\n"), "textarea", { rows: 7, maxLength: 8192 });
  const tlsPqc = field(g, "tls-policy-pqc", "tlsPqcLabel", tlsPolicy.post_quantum === true, "checkbox", { switch: true });
  const defaultGroups = ["secp384r1", "X25519", "secp256r1"];
  const globalGroups = inheritedTlsPolicy.key_exchange_groups?.length ? inheritedTlsPolicy.key_exchange_groups : defaultGroups.filter(name => name !== "secp384r1" || inheritedTlsPolicy.secp384r1 !== false);
  const policyGroups = tlsPolicy.key_exchange_groups?.length ? tlsPolicy.key_exchange_groups : globalGroups.filter(name => name !== "secp384r1" || tlsPolicy.secp384r1 !== false);
  const tlsP384 = field(g, "tls-policy-p384", "tlsP384Label", policyGroups.includes("secp384r1"), "checkbox", { switch: true });
  const tlsX25519 = field(g, "tls-policy-x25519", "tlsKxX25519", policyGroups.includes("X25519"), "checkbox", { switch: true });
  const tlsP256 = field(g, "tls-policy-p256", "tlsKxP256", policyGroups.includes("secp256r1"), "checkbox", { switch: true });
  const tlsEarly = field(g, "tls-policy-early", "tlsEarlyLabel", tlsPolicy.early_data === true, "checkbox", { switch: true });
  const tlsPolicyTip = (...keys) => {
    const details = el("details", undefined, "metric-info tls-policy-info");
    const summary = el("summary", "i"); summary.dataset.i18nAria = "tlsMoreInfo"; summary.setAttribute("aria-label", t("tlsMoreInfo"));
    const popup = el("div", undefined, "metric-info-popover"); popup.setAttribute("role", "note");
    for (const key of keys) popup.append(text("p", key, "fine"));
    details.append(summary, popup); return details;
  };
  const overrideRow = el("div", undefined, "vh-wide tls-override-row");
  const overrideLabel = customTlsPolicy.closest("label"); overrideLabel.classList.remove("vh-wide");
  overrideRow.append(overrideLabel, tlsPolicyTip("vhTlsOverrideHelp"));
  g.prepend(overrideRow);
  const keyPanel = el("section", undefined, "vh-wide tls-policy-section tls-key-panel");
  const keyTitle = el("div", undefined, "tls-policy-section-title");
  keyTitle.append(text("h3", "tlsKeyGroupsTitle"), tlsPolicyTip("tlsP384Help", "tlsP384VhostHelp"));
  const keyOptions = el("div", undefined, "tls-key-options");
  const keyOption = (input, titleKey, helpKey) => {
    const row = el("div", undefined, "tls-key-option");
    const heading = el("div", undefined, "tls-policy-section-title");
    heading.append(text("strong", titleKey), tlsPolicyTip(helpKey));
    const copy = el("div", undefined, "tls-option-copy");
    copy.append(heading, text("p", helpKey, "fine tls-option-meta"));
    const label = input.closest("label"); label.className = "check tls-feature-toggle";
    label.replaceChildren(input, text("span", "tlsOptionEnable"));
    row.append(copy, label); keyOptions.append(row);
  };
  keyOption(tlsP384, "tlsKxP384Name", "tlsKxP384Meta");
  keyOption(tlsX25519, "tlsKxX25519Name", "tlsKxX25519Meta");
  keyOption(tlsP256, "tlsKxP256Name", "tlsKxP256Meta");
  keyPanel.append(keyTitle, keyOptions); g.append(keyPanel);
  const featurePanel = (input, titleKey, ...helpKeys) => {
    const panel = el("section", undefined, "tls-policy-section tls-feature-panel");
    const head = el("div", undefined, "tls-feature-head");
    const main = el("div", undefined, "tls-feature-main");
    const heading = el("div", undefined, "tls-policy-section-title");
    heading.append(text("h3", titleKey), tlsPolicyTip(...helpKeys));
    main.append(heading, text("p", titleKey === "tlsPqcLabel" ? "tlsPqcMeta" : "tlsEarlyMeta", "fine tls-option-meta"));
    const label = input.closest("label"); label.className = "check tls-feature-toggle";
    label.replaceChildren(input, text("span", "tlsOptionEnable"));
    head.append(main, label); panel.append(head); return panel;
  };
  const features = el("div", undefined, "vh-wide tls-feature-grid");
  features.append(featurePanel(tlsPqc, "tlsPqcLabel", "tlsPqcHelp", "tlsPqcVhostHelp"),
    featurePanel(tlsEarly, "tlsEarlyLabel", "tlsEarlyHelp", "tlsEarlyVhostHelp"));
  g.append(features);
  const tlsConfigurator = window.rustProxyTlsConfigurator?.mount({
    textarea: tlsCiphers, box12: tls12, box13: tls13, pqc: tlsPqc, p384: tlsP384,
    classicGroups: { X25519: tlsX25519, secp256r1: tlsP256 }, early: tlsEarly,
    global: () => envelope?.config.tls?.policy || null,
    hsts: () => window.rustProxyTlsConfigurator.effectiveHsts(
      envelope?.config?.global_security?.security_headers?.hsts,
      { enabled: hstsOverride.checked && hstsEnabled.checked, max_age_seconds: hstsAge.value, include_subdomains: hstsSub.checked, preload: hstsPreload.checked },
      hstsOverride.checked),
    certificates: () => { const id = selector.value || envelope?.config.tls?.default_certificate; const cert = id ? certificateInventory.get(id) : null; return cert ? [cert] : []; },
    active: () => customTlsPolicy.checked,
  });
  tlsConfigurator?.root.classList.add("vh-wide");
  selector.addEventListener("change", () => tlsConfigurator?.refresh());
  for (const control of [hstsOverride, hstsEnabled, hstsAge, hstsSub, hstsPreload]) {
    control.addEventListener("input", () => tlsConfigurator?.refresh());
  }
  const syncTlsPolicy = () => {
    for (const [control, name] of [[tlsP384, "secp384r1"], [tlsX25519, "X25519"], [tlsP256, "secp256r1"]]) {
      if (!globalGroups.includes(name)) control.checked = false;
      control.disabled = !customTlsPolicy.checked || !globalGroups.includes(name);
    }
    for (const input of [tls12, tls13, tlsCiphers, tlsPqc, tlsEarly]) input.disabled = !customTlsPolicy.checked;
    if (!customTlsPolicy.checked) {
      tls12.checked = inheritedTlsPolicy.tls12 !== false; tls13.checked = inheritedTlsPolicy.tls13 !== false;
      tlsCiphers.value = (inheritedTlsPolicy.cipher_suites || []).join("\n");
      tlsPqc.checked = inheritedTlsPolicy.post_quantum === true; tlsEarly.checked = inheritedTlsPolicy.early_data === true;
      tlsP384.checked = globalGroups.includes("secp384r1"); tlsX25519.checked = globalGroups.includes("X25519"); tlsP256.checked = globalGroups.includes("secp256r1");
    }
    tlsConfigurator?.refresh();
  };
  customTlsPolicy.addEventListener("change", syncTlsPolicy); syncTlsPolicy();
  g = group("vhTinyauth"); const auth = value.tinyauth || {};
  const initialAuth = inferredAuthentication(value);
  const authProvider = field(g, "auth-provider", "authProvider", initialAuth.provider, "select", { values: [["none", "authNone"], ["tinyauth", "authTinyauth"], ["authelia", "authAuthelia"], ["authentik", "authAuthentik"], ["pocket_id", "authPocketId"], ["custom", "authCustomOidc"], ["basic", "authBasic"]] });
  const authMethod = field(g, "auth-method", "authMethod", initialAuth.method, "select", { values: [["forward_auth", "authForwardAuth"], ["oidc", "authOidc"], ["basic", "authBasic"]] });
  note(g, "authModeHelp");

  const taBody = el("section", undefined, "vh-wide auth-subcard"), basicBody = el("section", undefined, "vh-wide auth-subcard"); g.append(taBody, basicBody);
  taBody.append(text("h3", "authTinyauth"));
  const taPrimary = el("div", undefined, "vh-grid"); taBody.append(taPrimary);
  const authUrl = field(taPrimary, "auth-url", "taUrl", auth.url || "", "url", { maxLength: 2048 });
  const loginUrl = field(taPrimary, "auth-login", "taLogin", auth.login_url || "", "url", { maxLength: 2048 });
  authUrl.placeholder = "http://10.87.7.99:3000"; loginUrl.placeholder = "https://auth.example.com/login";
  const taOptions = el("div", undefined, "vh-wide auth-provider-options"); taPrimary.append(taOptions);
  field(taOptions, "auth-private", "vhPrivate", auth.allow_private, "checkbox", { switch: true });
  field(taOptions, "auth-redirect-forbidden", "taRedirectForbidden", auth.redirect_forbidden !== false, "checkbox", { switch: true });
  note(taBody, "taHelp");

  const taAdvanced = el("details", undefined, "vh-wide auth-advanced"); taAdvanced.append(text("summary", "taAdvanced"));
  const taAdvancedGrid = el("div", undefined, "vh-grid"); taAdvanced.append(taAdvancedGrid); taBody.append(taAdvanced);
  field(taAdvancedGrid, "auth-connect", "taConnect", auth.connect_timeout_seconds ?? 5, "number", { required: true, min: 1, max: 30 });
  field(taAdvancedGrid, "auth-timeout", "taTimeout", auth.timeout_seconds ?? 10, "number", { required: true, min: 1, max: 60 });
  field(taAdvancedGrid, "auth-request-headers", "taRequestHeaders", (auth.request_headers || ["cookie", "authorization", "x-api-key", "user-agent", "accept"]).join("\n"), "textarea", { rows: 3, maxLength: 8192 });
  field(taAdvancedGrid, "auth-response-headers", "taResponseHeaders", (auth.response_headers || ["remote-user", "remote-email"]).join("\n"), "textarea", { rows: 3, maxLength: 8192 });
  field(taAdvancedGrid, "auth-allowlist", "vhAddressAllowlist", (auth.address_allowlist || []).join("\n"), "textarea", { rows: 2, maxLength: 8192 });
  field(taAdvancedGrid, "auth-ca", "vhCa", auth.tls_ca_pem || "", "textarea", { rows: 2, maxLength: 65536 });

  const forwardEditors = {};
  for (const id of ["authelia", "authentik"]) {
    const current = value[id] || {}, title = id === "authelia" ? "authAuthelia" : "authAuthentik";
    const body = el("section", undefined, "vh-wide auth-subcard"); g.append(body);
    body.append(text("h3", title));
    const primary = el("div", undefined, "vh-grid"); body.append(primary);
    const url = field(primary, `${id}-url`, "forwardAuthUrl", current.url || "", "url", { maxLength: 2048 });
    url.placeholder = id === "authelia" ? "http://authelia:9091" : "http://authentik:9000";
    let login = null;
    if (id === "authelia") {
      login = field(primary, `${id}-login`, "forwardAuthLogin", current.login_url || "", "url", { maxLength: 2048 });
      login.placeholder = "https://auth.example.com";
    }
    const options = el("div", undefined, "vh-wide auth-provider-options"); primary.append(options);
    field(options, `${id}-private`, "vhPrivate", current.allow_private, "checkbox", { switch: true });
    field(options, `${id}-redirect-forbidden`, "taRedirectForbidden", current.redirect_forbidden === true, "checkbox", { switch: true });
    note(body, id === "authelia" ? "autheliaHelp" : "authentikHelp");
    const advanced = el("details", undefined, "vh-wide auth-advanced"); advanced.append(text("summary", "forwardAuthAdvanced"));
    const details = el("div", undefined, "vh-grid"); advanced.append(details); body.append(advanced);
    field(details, `${id}-connect`, "taConnect", current.connect_timeout_seconds ?? 5, "number", { required: true, min: 1, max: 30 });
    field(details, `${id}-timeout`, "taTimeout", current.timeout_seconds ?? 10, "number", { required: true, min: 1, max: 60 });
    field(details, `${id}-request-headers`, "taRequestHeaders", (current.request_headers || ["cookie", "authorization", "user-agent", "accept", "accept-language"]).join("\n"), "textarea", { rows: 3, maxLength: 8192 });
    const autheliaHeaders = ["remote-user", "remote-groups", "remote-name", "remote-email"];
    const authentikHeaders = ["x-authentik-username", "x-authentik-email", "x-authentik-name", "x-authentik-groups", "x-authentik-uid", "x-authentik-entitlements"];
    field(details, `${id}-response-headers`, "taResponseHeaders", (current.response_headers || [...autheliaHeaders, ...authentikHeaders]).join("\n"), "textarea", { rows: 4, maxLength: 8192 });
    field(details, `${id}-allowlist`, "vhAddressAllowlist", (current.address_allowlist || []).join("\n"), "textarea", { rows: 2, maxLength: 8192 });
    field(details, `${id}-ca`, "vhCa", current.tls_ca_pem || "", "textarea", { rows: 2, maxLength: 65536 });
    forwardEditors[id] = { body, url, login };
  }

  const oidc = value.oidc || {};
  const oidcBody = el("section", undefined, "vh-wide auth-subcard"); g.append(oidcBody);
  oidcBody.append(text("h3", "authOidc"));
  const oidcPrimary = el("div", undefined, "vh-grid"); oidcBody.append(oidcPrimary);
  const oidcIssuer = field(oidcPrimary, "oidc-issuer", "oidcIssuer", oidc.issuer_url || "", "url", { maxLength: 2048 });
  oidcIssuer.placeholder = "https://auth.example.com";
  const oidcBackend = field(oidcPrimary, "oidc-backend", "oidcBackend", oidc.backend_url || "", "url", { maxLength: 2048 });
  oidcBackend.placeholder = "http://172.17.0.20:9091";
  const oidcRedirect = field(oidcPrimary, "oidc-redirect", "oidcRedirect", oidc.redirect_url || (value.frontend?.hosts || []).filter(host => !host.startsWith("*.")).map(host => `https://${host}/_rustproxy/oidc/callback`)[0] || "", "url", { maxLength: 2048 });
  oidcRedirect.placeholder = "https://app.example.com/_rustproxy/oidc/callback";
  const oidcClient = field(oidcPrimary, "oidc-client", "oidcClient", oidc.client_id || "", "text", { maxLength: 256 });
  const oidcSecret = field(oidcPrimary, "oidc-secret", "oidcSecret", oidc.client_secret || "", "password", { maxLength: 2048 });
  oidcSecret.autocomplete = "new-password";
  const oidcSession = field(oidcPrimary, "oidc-session", "oidcSession", oidc.session_secret || "", "password", { maxLength: 4096 });
  oidcSession.autocomplete = "new-password";
  const oidcScopes = field(oidcPrimary, "oidc-scopes", "oidcScopes", oidc.scopes || "openid profile email", "text", { maxLength: 1024 });
  const oidcOptions = el("div", undefined, "vh-wide auth-provider-options"); oidcPrimary.append(oidcOptions);
  field(oidcOptions, "oidc-private", "vhPrivate", oidc.allow_private === true, "checkbox", { switch: true });
  note(oidcBody, "oidcHelp");
  const oidcAdvanced = el("details", undefined, "vh-wide auth-advanced"); oidcAdvanced.append(text("summary", "forwardAuthAdvanced"));
  const oidcAdvancedGrid = el("div", undefined, "vh-grid"); oidcAdvanced.append(oidcAdvancedGrid); oidcBody.append(oidcAdvanced);
  field(oidcAdvancedGrid, "oidc-connect", "taConnect", oidc.connect_timeout_seconds ?? 5, "number", { min: 1, max: 30, required: true });
  field(oidcAdvancedGrid, "oidc-timeout", "taTimeout", oidc.timeout_seconds ?? 10, "number", { min: 1, max: 60, required: true });
  field(oidcAdvancedGrid, "oidc-ttl", "oidcTtl", oidc.session_ttl_seconds ?? 3600, "number", { min: 60, max: 86400, required: true });
  field(oidcAdvancedGrid, "oidc-allowlist", "vhAddressAllowlist", (oidc.address_allowlist || []).join("\n"), "textarea", { rows: 2, maxLength: 8192 });
  field(oidcAdvancedGrid, "oidc-ca", "vhCa", oidc.tls_ca_pem || "", "textarea", { rows: 2, maxLength: 65536 });

  basicBody.append(text("h3", "authBasic"));
  const basicGrid = el("div", undefined, "vh-grid"); basicBody.append(basicGrid);
  basicEditor = basicAuthEditor(basicGrid, value.basic_auth || {});
  const syncAuth = () => {
    const methods = authMethodsByProvider[authProvider.value] || [];
    const previous = authMethod.value;
    authMethod.replaceChildren(...methods.map(method => {
      const label = method === "forward_auth" ? "authForwardAuth" : method === "basic" ? "authBasic" : "authOidc";
      const option = text("option", label); option.value = method; return option;
    }));
    if (methods.includes(previous)) authMethod.value = previous;
    authMethod.closest("label").hidden = authProvider.value === "none";
    const { provider, method } = selectedAuthentication();
    const forward = method === "forward_auth";
    const tinyauthSelected = provider === "tinyauth" && forward;
    taBody.hidden = !tinyauthSelected;
    basicBody.hidden = provider !== "basic";
    authUrl.required = loginUrl.required = tinyauthSelected;
    oidcBody.hidden = method !== "oidc";
    for (const input of [oidcIssuer, oidcRedirect, oidcClient, oidcSecret, oidcSession, oidcScopes]) input.required = method === "oidc";
    for (const [id, editor] of Object.entries(forwardEditors)) {
      const selected = provider === id && forward;
      editor.body.hidden = !selected;
      editor.url.required = selected;
      if (editor.login) editor.login.required = selected;
    }
  };
  authProvider.addEventListener("change", syncAuth);
  authMethod.addEventListener("change", syncAuth);
  syncAuth();
  g = group("vhResponsePolicy"); const server = value.server_header, diagnostics = value.diagnostic_headers;
  const serverMode = field(g, "server-mode", "serverHeader", server?.mode || "inherit", "select", { values: [["inherit", "vhInherit"], ["preserve", "serverPreserve"], ["hide", "serverHide"], ["custom", "serverCustom"]] });
  const serverValue = field(g, "server-value", "serverValue", server?.value || "RustProxy", "text", { maxLength: 256 });
  const syncServer = () => { serverValue.disabled = serverMode.value !== "custom"; serverValue.required = !serverValue.disabled; }; serverMode.addEventListener("change", syncServer); syncServer();
  const inheritDiagnostics = field(g, "diag-inherit", "diagInherit", !diagnostics, "checkbox", { switch: true }), diagInputs = [];
  for (const [name, key] of [["request_id", "diagRequestId"]]) diagInputs.push(field(g, `diag-${name}`, key, diagnostics?.[name] ?? envelope?.config.diagnostic_headers?.[name], "checkbox", { switch: true }));
  const syncDiag = () => { for (const input of diagInputs) input.disabled = inheritDiagnostics.checked; }; inheritDiagnostics.addEventListener("change", syncDiag); syncDiag(); note(g, "diagHelp");
  g = group("vhCompression"); const compression = value.compression || {};
  const compressionTri = (parent, name, key, current) => field(parent, name, key, current === true ? "on" : current === false ? "off" : "", "select", { values: [["", "inherit"], ["on", "enabled"], ["off", "notEnabled"]] });
  const compressionToggle = compressionTri(g, "vh-compression-enabled", "compressionEnabled", compression.enabled);
  const compressionOptions = el("div", undefined, "vh-wide vh-grid vh-compression-options"); g.append(compressionOptions);
  const compressionCodecInputs = [
    compressionTri(compressionOptions, "vh-compression-zstd", "compressionZstd", compression.zstd),
    compressionTri(compressionOptions, "vh-compression-br", "compressionBr", compression.br),
    compressionTri(compressionOptions, "vh-compression-gzip", "compressionGzip", compression.gzip),
    compressionTri(compressionOptions, "vh-compression-deflate", "compressionDeflate", compression.deflate)
  ];
  const syncCompressionVisibility = () => {
    const disabled = compressionToggle.value === "off";
    compressionOptions.hidden = disabled;
    for (const input of compressionCodecInputs) input.disabled = disabled;
  };
  compressionToggle.addEventListener("change", syncCompressionVisibility); syncCompressionVisibility();
  note(g, "vhCompressionHelp");
  g = group("vhCache"); const cache = value.cache || {};
  const tri = (parent, name, key, current) => field(parent, name, key, current === true ? "on" : current === false ? "off" : "", "select", { values: [["", "inherit"], ["on", "enabled"], ["off", "notEnabled"]] });
  const cacheToggle = tri(g, "vh-cache-enabled", "cacheEnabled", cache.enabled);
  if (envelope?.config.cache?.enabled !== true) note(g, "vhCacheGlobalDisabled");
  const cacheOptions = el("div", undefined, "vh-wide vh-grid vh-cache-options"); g.append(cacheOptions);
  field(cacheOptions, "vh-cache-ttl", "vhCacheTtl", cache.max_ttl_seconds ?? "", "number", { min: 1, max: 604800 });
  field(cacheOptions, "vh-cache-default", "vhCacheDefault", cache.default_ttl_seconds ?? "", "number", { min: 0, max: 604800 });
  field(cacheOptions, "vh-cache-object", "vhCacheObject", cache.max_object_bytes == null ? "" : cache.max_object_bytes / 1024, "number", { min: 1, step: "any", max: (envelope?.config.cache?.max_object_bytes ?? 1048576) / 1024 });
  field(cacheOptions, "vh-cache-store-compression", "cacheStoreCompression", cache.store_compression ?? "", "select", { values: [["", "inherit"], ["off", "cacheStoreEncodingOff"], ["gzip", "cacheStoreEncodingGzip"], ["br", "cacheStoreEncodingBr"], ["zstd", "cacheStoreEncodingZstd"], ["identity", "cacheStoreEncodingIdentity"]] });
  field(cacheOptions, "vh-cache-store-compression-level", "cacheStoreCompressionLevel", cache.store_compression_level ?? "", "number", { min: 0, max: 19 });
  tri(cacheOptions, "vh-cache-query", "cacheBypassQuery", cache.bypass_query);
  tri(cacheOptions, "vh-cache-static-cookie", "vhCacheStaticCookie", cache.static_ignore_cookies);
  tri(cacheOptions, "vh-cache-static-vary-cookie", "vhCacheStaticVaryCookie", cache.static_ignore_vary_cookie);
  const staticExtensionFields = el("div", undefined, "vh-wide vh-override-fields"); cacheOptions.append(staticExtensionFields);
  const customStatic = field(staticExtensionFields, "vh-cache-static-custom", "vhCacheStaticCustom", cache.static_extensions != null, "checkbox", { switch: true });
  const staticExtensions = field(staticExtensionFields, "vh-cache-static-extensions", "vhCacheStaticExtensions", (cache.static_extensions || envelope?.config.cache?.static_extensions || []).join("\n"), "textarea", { rows: 5, maxLength: 2048 });
  const syncStatic = () => { staticExtensions.disabled = !customStatic.checked; }; customStatic.addEventListener("change", syncStatic); syncStatic(); note(staticExtensionFields, "vhCacheStaticHelp");
  const statusFields = el("div", undefined, "vh-wide vh-override-fields"); cacheOptions.append(statusFields);
  const customStatuses = field(statusFields, "vh-cache-statuses-custom", "vhCacheStatusesCustom", cache.cacheable_statuses != null, "checkbox", { switch: true });
  const cacheableStatuses = field(statusFields, "vh-cache-statuses", "cacheCacheableStatuses", (cache.cacheable_statuses || envelope?.config.cache?.cacheable_statuses || [200]).join(", "), "text", { maxLength: 127 });
  window.rustProxyStatusPicker?.mount(cacheableStatuses);
  const syncStatuses = () => { cacheableStatuses.disabled = !customStatuses.checked; }; customStatuses.addEventListener("change", syncStatuses); syncStatuses(); note(statusFields, "cacheCacheableStatusesHelp");
  tri(cacheOptions, "vh-cache-status", "cacheStatusHeader", cache.expose_status); tri(cacheOptions, "vh-cache-hits", "cacheHitsHeader", cache.expose_hits); tri(cacheOptions, "vh-cache-rfc", "cacheRfcHeader", cache.expose_cache_status); tri(cacheOptions, "vh-cache-resident-age", "cacheResidentAge", cache.expose_resident_age); tri(cacheOptions, "vh-cache-only-hits", "cacheOnlyHits", cache.expose_only_hits); tri(cacheOptions, "vh-cache-detailed-status", "cacheDetailedStatus", cache.expose_detailed_status);
  const bypassFields = el("div", undefined, "vh-wide vh-override-fields"); cacheOptions.append(bypassFields);
  const customCachePrefixes = field(bypassFields, "vh-cache-prefix-custom", "vhCacheCustomPrefixes", cache.bypass_prefixes != null, "checkbox", { switch: true });
  const bypassPrefixes = field(bypassFields, "vh-cache-prefixes", "cacheBypassPrefixes", (cache.bypass_prefixes || []).join("\n"), "textarea", { rows: 2, maxLength: 32768 });
  const syncBypassPrefixes = () => { bypassPrefixes.disabled = !customCachePrefixes.checked; };
  customCachePrefixes.addEventListener("change", syncBypassPrefixes); syncBypassPrefixes(); note(bypassFields, "vhCacheHint");
  const invalidationFields = el("div", undefined, "vh-wide vh-override-fields"); cacheOptions.append(invalidationFields);
  const customInvalidation = field(invalidationFields, "vh-cache-invalidation-custom", "vhCacheInvalidationCustom", cache.http_invalidation_allowed_cidrs != null, "checkbox", { switch: true });
  const invalidationCidrs = field(invalidationFields, "vh-cache-invalidation-cidrs", "vhCacheInvalidationCidrs", (cache.http_invalidation_allowed_cidrs ?? envelope?.config.cache?.http_invalidation_allowed_cidrs ?? []).join("\n"), "textarea", { rows: 3, maxLength: 4096 });
  invalidationCidrs.placeholder = "10.0.0.5\n192.0.2.0/28";
  const syncInvalidation = () => { invalidationCidrs.disabled = !customInvalidation.checked; };
  customInvalidation.addEventListener("change", syncInvalidation); syncInvalidation(); note(invalidationFields, "vhCacheInvalidationHelp");
  const unsafeCacheFields = el("div", undefined, "vh-wide vh-override-fields"); cacheOptions.append(unsafeCacheFields);
  const forceCache = field(unsafeCacheFields, "vh-cache-force-enabled", "vhCacheForceEnabled", cache.unsafe_force?.enabled === true, "checkbox", { switch: true });
  const forceTargets = field(unsafeCacheFields, "vh-cache-force-targets", "vhCacheForceTargets", (cache.unsafe_force?.targets || []).join("\n"), "textarea", { rows: 3, maxLength: 65536 });
  const syncForceCache = () => { forceTargets.disabled = !forceCache.checked; }; forceCache.addEventListener("change", async () => { if (forceCache.checked && !(await appConfirm(t("vhCacheForceConfirm"), { danger: true }))) forceCache.checked = false; syncForceCache(); }); syncForceCache();
  note(unsafeCacheFields, "vhCacheForceHelp");
  const cacheRulesFields = el("div", undefined, "vh-wide vh-cache-rules"); cacheOptions.append(cacheRulesFields);
  cacheRulesFields.append(el("h4", t("vhCacheRulesTitle")), el("p", t("vhCacheRulesHelp"), "fine"));
  vhostCacheRulesEditor = window.rustProxyCacheRules.create({
    scope: "vhost", vhostId: editing || "", rules: cache.rules || [], ignoreGlobal: cache.ignore_global_rules === true,
    testHost: () => lines(read("hosts")?.value || "").find(host => host && !host.startsWith("*.")) || "",
  });
  cacheRulesFields.append(vhostCacheRulesEditor.node);
  if (editing) cacheOptions.append(button("vhPurgeCache", () => purge(editing)));
  const syncCacheVisibility = () => {
    const enabled = envelope?.config.cache?.enabled === true && cacheToggle.value !== "off";
    cacheOptions.hidden = !enabled;
  };
  cacheToggle.addEventListener("change", syncCacheVisibility); syncCacheVisibility();
  g = group("vhTransform"); const transform = value.transform || { enabled: false };
  const transformEnabled = field(g, "vh-transform-enabled", "vhTransformEnable", transform.enabled === true, "checkbox", { switch: true });
  const transformOptions = el("div", undefined, "vh-wide vh-grid vh-transform-options"); g.append(transformOptions);
  for (const [name, key] of [["javascript", "transformJavascript"], ["css", "transformCss"], ["html", "transformHtml"], ["svg", "transformSvg"], ["json", "transformJson"]]) tri(transformOptions, `vh-transform-${name}`, key, transform[name]);
  const transformExtensionFields = el("div", undefined, "vh-wide vh-override-fields"); transformOptions.append(transformExtensionFields);
  const customTransformExtensions = field(transformExtensionFields, "vh-transform-extensions-custom", "vhTransformExtensionsCustom", transform.extensions != null, "checkbox", { switch: true });
  const transformExtensions = field(transformExtensionFields, "vh-transform-extensions", "transformExtensions", (transform.extensions || envelope?.config.transform?.extensions || []).join("\n"), "textarea", { rows: 5, maxLength: 2048 });
  const syncTransform = () => {
    transformOptions.hidden = !transformEnabled.checked;
    transformExtensions.disabled = !customTransformExtensions.checked;
  };
  transformEnabled.addEventListener("change", syncTransform); customTransformExtensions.addEventListener("change", syncTransform); syncTransform();
  note(transformOptions, "vhTransformHelp");
  g = group("vhHeaders"); g.parentElement.classList.add("hdr-rules-anchor");
  const headersJson = jsonDrawer(g, { name: "headers", titleKey: "vhHeadersJson", helpKey: "vhHeadersJsonHelp", value: value.headers || {}, maxLength: 65536, validate: validateHeaders, apply: data => vhostHeadersControl.set(data) });
  vhostHeadersControl = headerEditors(g, value.headers || {}, headersJson.target, () => { changed(); headersJson.refresh(); });
  g.append(headersJson.node);
  g = group("policyTitle"); vhostPolicyEditor = window.rustProxyPolicy.create({ value: value.policy || {}, scope: "vhost", onChange: changed }); g.append(vhostPolicyEditor.node);
  g = group("vhPages"); g.classList.add("vh-pages-grid"); pagesEditor = window.rustProxyPages.vhostEditor(g, value.pages || {}, { vhostId: value.id || "" });
  initTabs(); dirty = false; if (latestStatus) renderStatus(latestStatus); if (show && !dialog.open) dialog.showModal();
  headersPreviewControl?.refresh(); presetsRefresh();

}
function collect() {
  locationsReader();
  let paths, acl, headers;
  try {
    paths = JSON.parse(str("paths")); acl = JSON.parse(str("acl")); headers = JSON.parse(str("headers"));
    if (!Array.isArray(paths) || (acl !== null && (typeof acl !== "object" || Array.isArray(acl))) || !headers || typeof headers !== "object" || Array.isArray(headers)) throw Error();
  } catch { throw new Error(t("vhJsonInvalid")); }
  const members = [...form.querySelectorAll(".vh-member")].map(row => ({
    id: str("member-id", row), url: str("member-url", row), weight: num("member-weight", row), enabled: yes("member-enabled", row),
    pool_eligible: yes("member-pool", row), backup: yes("member-backup", row), drain: yes("member-drain", row),
    health_check_enabled: yes("member-health-enabled", row),
    health_check: yes("member-health-custom", row.memberHealthPanel) ? {
      mode: str("member-health-mode", row.memberHealthPanel), path: str("member-health-path", row.memberHealthPanel), host: nullable("member-health-host", row.memberHealthPanel), port: optionalPort("member-health-port", row.memberHealthPanel), expect_body: nullable("member-health-expect-body", row.memberHealthPanel),
      interval_ms: num("member-health-interval", row.memberHealthPanel), timeout_ms: num("member-health-timeout", row.memberHealthPanel), slow_response_ms: num("member-health-slow", row.memberHealthPanel),
      fall: num("member-health-fall", row.memberHealthPanel), rise: num("member-health-rise", row.memberHealthPanel),
      expected_status_min: num("member-health-min", row.memberHealthPanel), expected_status_max: num("member-health-max", row.memberHealthPanel)
    } : null,
    allow_private: yes("member-private", row), accept_local_listener_risk: yes("member-local-risk", row),
    preserve_host: yes("member-host", row), protocol: str("member-protocol", row), address_allowlist: lines(str("member-allowlist", row)),
    tls_server_name: nullable("member-tls-name", row), tls_verify: yes("member-tls-verify", row), tls_ca_pem: nullable("member-ca", row), proxy_protocol: nullable("member-proxy-protocol", row),
    max_concurrent_requests: num("member-max-concurrent", row), queue_timeout_ms: num("member-queue-timeout", row)
  })).filter(member => member.url);
  const bindingSelection = readBindings();
  const mainSourceType = str("source-type");
  const mainFallbackTarget = str("main-error-target"), mainFallbackStatuses = lines(str("main-error-statuses")).map(value => Number(value));
  const needsProxy = vhostRequiresProxy({ source: { type: mainSourceType }, routes: paths });
  if (!bindingSelection.length) throw new Error(t("vhListenerRequired"));
  if (needsProxy && !members.length) throw new Error(t("vhBackendRequired"));
  if (yes("www-redirect") && !str("www-redirect-target")) throw new Error(t("vhWwwNoHosts"));
  if (mainSourceType === "web_server" && !str("source-web-service")) throw new Error(t("webServiceRequired"));
  if (paths.some(route => !route.response && !route.redirect && route.source?.type === "web_server" && !route.source.web_service_id)) throw new Error(t("webServiceRequired"));
  if (yes("force-ssl")) {
    const tlsPorts = new Set(); let tlsSelected = false, httpSelected = false;
    for (const id of bindingSelection) {
      const endpoint = envelope?.config.listeners?.endpoints?.find(item => item.id === id);
      if (!endpoint || endpoint.enabled === false) continue;
      if (!endpoint.binding?.tls) { httpSelected = true; continue; }
      tlsSelected = true;
      for (const address of [endpoint.binding?.address, ...(endpoint.additional_addresses || [])].filter(Boolean)) {
        const match = String(address).match(/:(\d+)$/); if (match) tlsPorts.add(Number(match[1]));
      }
    }
    if (!httpSelected) throw new Error(t("vhForceSslNeedsHttp"));
    if (!tlsSelected || !tlsPorts.size) throw new Error(t("vhForceSslNeedsTls"));
    if (!tlsPorts.has(443) && tlsPorts.size !== 1) throw new Error(t("vhForceSslPortConflict"));
  }
  if (yes("tls-policy-custom") && !yes("tls-policy-12") && !yes("tls-policy-13")) throw new Error(t("tlsPolicyVersionRequired"));
  if (yes("tls-policy-custom") && yes("tls-policy-pqc") && !yes("tls-policy-13")) throw new Error(t("tlsPqcTls13Required"));
  if (yes("tls-policy-custom") && lines(str("tls-policy-ciphers")).length && yes("tls-policy-13") && !lines(str("tls-policy-ciphers")).some(name => name.startsWith("TLS13_"))) throw new Error(t("tlsSuitesTls13Required"));
  if (yes("tls-policy-custom") && lines(str("tls-policy-ciphers")).length && yes("tls-policy-12") && !lines(str("tls-policy-ciphers")).some(name => !name.startsWith("TLS13_"))) throw new Error(t("tlsSuitesTls12Required"));
  if (yes("tls-policy-custom") && yes("tls-policy-pqc") && envelope?.config.tls?.policy?.post_quantum !== true) throw new Error(t("tlsPqcGlobalRequired"));
  const tlsGroups = [["tls-policy-p384", "secp384r1"], ["tls-policy-x25519", "X25519"], ["tls-policy-p256", "secp256r1"]]
    .filter(([id]) => yes(id)).map(([, name]) => name);
  const globalTls = envelope?.config.tls?.policy || { tls12: true, tls13: true, cipher_suites: [] };
  const globalGroups = globalTls.key_exchange_groups?.length ? globalTls.key_exchange_groups : ["secp384r1", "X25519", "secp256r1"].filter(name => name !== "secp384r1" || globalTls.secp384r1 !== false);
  if (yes("tls-policy-custom") && !tlsGroups.length) throw new Error(t("tlsKxOneRequired"));
  if (yes("tls-policy-custom") && tlsGroups.some(name => !globalGroups.includes(name))) throw new Error(t("tlsKxGlobalRequired"));
  if (yes("tls-policy-custom") && yes("tls-policy-early") && !yes("tls-policy-13")) throw new Error(t("tlsEarlyTls13Required"));
  if (yes("tls-policy-custom") && yes("tls-policy-early") && envelope?.config.tls?.policy?.early_data !== true) throw new Error(t("tlsEarlyGlobalRequired"));
  const selectedUsesHttp3 = bindingSelection.some(id => {
    const endpoint = envelope?.config.listeners?.endpoints?.find(item => item.id === id);
    return !!endpoint?.binding?.http3;
  });
  if (yes("http3-enabled") && selectedUsesHttp3 && yes("tls-policy-custom")) {
    const selected = { tls12: yes("tls-policy-12"), tls13: yes("tls-policy-13"), cipher_suites: lines(str("tls-policy-ciphers")).sort(), post_quantum: yes("tls-policy-pqc"), groups: [...tlsGroups].sort(), early_data: yes("tls-policy-early") };
    const inherited = globalTls;
    const globalPolicy = { tls12: inherited.tls12 !== false, tls13: inherited.tls13 !== false, cipher_suites: [...(inherited.cipher_suites || [])].sort(), post_quantum: inherited.post_quantum === true, groups: [...globalGroups].sort(), early_data: inherited.early_data === true };
    if (JSON.stringify(selected) !== JSON.stringify(globalPolicy)) throw new Error(t("vhTlsHttp3Conflict"));
  }
  if (yes("content-type-block-enabled") && !lines(str("content-type-block-list")).length) throw new Error(t("vhContentTypeRequired"));
  return {
    id: str("id"), enabled: yes("enabled"), source: mainSourceType === "web_server" ? { type: "web_server", web_service_id: str("source-web-service") } : { type: "reverse_proxy" }, error_fallback: mainFallbackTarget ? { target: mainFallbackTarget, statuses: mainFallbackStatuses.length ? mainFallbackStatuses : [404] } : null, force_ssl: yes("force-ssl"), www_redirect: yes("www-redirect"), www_redirect_target: str("www-redirect-target") || null, forward_client_ip: yes("forward-client-ip"), websockets: yes("websockets"), websocket_legacy_support: yes("websockets") && yes("websocket-legacy-support"), websocket_rfc8441: yes("websockets") && ["h2", "h2h3"].includes(str("websocket-mode")), websocket_rfc9220: yes("websockets") && ["h3", "h2h3"].includes(str("websocket-mode")), http2_enabled: yes("http2-enabled"), http3_enabled: yes("http3-enabled"), cloudflare_client_ip: yes("cloudflare-client-ip"), timing_headers: yes("timing-headers"), timing_header_names: str("timing-header-names") || "standard", timing_allow_origin: str("timing-allow-origin").split(/[\s,]+/).filter(Boolean), backend_header: yes("backend-header"), backend_timing_header: yes("backend-timing-header"), basic_auth: basicEditor.read(), certificate_id: nullable("certificate-id"), allow_certificate_mismatch: yes("allow-certificate-mismatch"), tls_policy: yes("tls-policy-custom") ? { tls12: yes("tls-policy-12"), tls13: yes("tls-policy-13"), cipher_suites: lines(str("tls-policy-ciphers")), post_quantum: yes("tls-policy-pqc"), secp384r1: yes("tls-policy-p384"), key_exchange_groups: tlsGroups.length === 3 ? [] : tlsGroups, early_data: yes("tls-policy-early") } : null, cache: collectCache(), compression: collectCompression(), transform: collectTransform(), pages: pagesEditor.read(), frontend: { hosts: readHosts(), listener_ids: bindingSelection }, acl_profile_id: null,
    acl_profile_ids: window.rustProxyAclPicker.read(form.querySelector(".vh-acl-profile-choices")),
    proxy_timeouts: { connect_timeout_seconds: num("proxy-connect-timeout"), response_header_timeout_seconds: num("proxy-header-timeout"), read_timeout_seconds: num("proxy-read-timeout"), send_timeout_seconds: num("proxy-send-timeout") },
    rate_limit: { enabled: yes("rate-enabled"), requests: num("rate-requests"), window_seconds: num("rate-window"), burst: num("rate-burst"), country_access: { mode: str("country-mode"), countries: lines(str("country-list")).map(value => value.toUpperCase()) }, country_limits: countryRatesReader(), user_agent_limits: uaRatesReader() },
    method_policy: { mode: str("method-mode"), methods: lines(str("method-list")).map(value => value.toUpperCase()) },
    content_type_policy: { enabled: yes("content-type-block-enabled"), blocked: lines(str("content-type-block-list")).map(value => value.toLowerCase()) },
    security_bypass_cidrs: lines(str("security-bypass-cidrs")),
    server_header: str("server-mode") === "inherit" ? null : { mode: str("server-mode"), value: str("server-value") },
    diagnostic_headers: yes("diag-inherit") ? null : { request_id: yes("diag-request_id") },
    authentication: selectedAuthentication().provider === "none" ? null : selectedAuthentication(),
    tinyauth: { enabled: selectedAuthentication().provider === "tinyauth" && selectedAuthentication().method === "forward_auth", url: str("auth-url"), login_url: str("auth-login"), allow_private: yes("auth-private"), redirect_forbidden: yes("auth-redirect-forbidden"), connect_timeout_seconds: num("auth-connect"), timeout_seconds: num("auth-timeout"), request_headers: lines(str("auth-request-headers")), response_headers: lines(str("auth-response-headers")), address_allowlist: lines(str("auth-allowlist")), tls_ca_pem: nullable("auth-ca") },
    authelia: readForwardProvider("authelia"), authentik: readForwardProvider("authentik"),
    oidc: {
      enabled: selectedAuthentication().method === "oidc", issuer_url: str("oidc-issuer"), backend_url: str("oidc-backend"),
      redirect_url: str("oidc-redirect"), client_id: str("oidc-client"),
      client_secret: str("oidc-secret"), session_secret: str("oidc-session"), scopes: str("oidc-scopes"),
      allow_private: yes("oidc-private"), address_allowlist: lines(str("oidc-allowlist")),
      tls_ca_pem: nullable("oidc-ca"), connect_timeout_seconds: num("oidc-connect"),
      timeout_seconds: num("oidc-timeout"), session_ttl_seconds: num("oidc-ttl")
    },
    backends: members, routes: paths, acl, headers, policy: vhostPolicyEditor ? vhostPolicyEditor.read() : {},
    load_balancing: {
      algorithm: str("algorithm"), ...(vhostBalancingControl?.hash() ? { hash: vhostBalancingControl.hash() } : {}), slow_start_seconds: num("slow-start"), keepalive: { enabled: yes("keepalive"), idle_timeout_seconds: num("idle-timeout"), max_idle_per_host: num("max-idle"), tcp_keepalive_seconds: num("tcp-keepalive"), pool_recycle_requests: num("pool-recycle-requests"), pool_recycle_seconds: num("pool-recycle-seconds"), http1_max_buffer_bytes: num("http1-max-buffer") },
      retry: { max_retries: num("retry-max"), retry_connect_errors: yes("retry-connect"), retry_timeouts: yes("retry-timeouts"), retry_statuses: str("retry-statuses").split(/[\s,]+/).filter(Boolean).map(value => Number(value)) },
      health_check: { mode: str("health-mode"), path: str("health-path"), host: nullable("health-host"), port: optionalPort("health-port"), expect_body: nullable("health-expect-body"), interval_ms: num("interval"), timeout_ms: num("timeout"), slow_response_ms: num("slow"), fall: num("fall"), rise: num("rise"), expected_status_min: num("status-min"), expected_status_max: num("status-max") },
      passive_health: {
        enabled: yes("passive-enabled"),
        count_connect_errors: yes("passive-connect"),
        count_timeouts: yes("passive-timeouts"),
        count_io_errors: yes("passive-io"),
        count_http_5xx: yes("passive-5xx"),
        count_slow_responses: yes("passive-slow"),
        fall: str("passive-fall") === "" ? null : num("passive-fall"),
        rise: str("passive-rise") === "" ? null : num("passive-rise")
      },
      sticky: { mode: str("sticky-mode"), cookie_name: nullable("cookie-name"), ttl_seconds: num("cookie-ttl") }
    },
    security_headers: { hsts_override: yes("hsts-override"), hsts: { enabled: yes("hsts-override") && yes("hsts"), max_age_seconds: num("hsts-age"), include_subdomains: yes("hsts-override") && yes("hsts") && yes("hsts-sub"), preload: yes("hsts-override") && yes("hsts") && yes("hsts-preload") }, nosniff: yes("nosniff"), frame_options: str("frame"), referrer_policy: nullable("referrer"), content_security_policy: nullable("csp"), permissions_policy: nullable("permissions") },
    user_agent_blocking: { enabled: yes("ua-block-enabled"), patterns: lines(str("ua-block-patterns")) }
  };
}
