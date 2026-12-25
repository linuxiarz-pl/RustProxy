"use strict";
let vhostCacheRulesEditor = null, vhostPolicyEditor = null;
let basicEditor = null, locationsReader = () => [], aclControl = null, editing = null, revision = null, dirty = false, initialized = false, readBindings = () => [], readHosts = () => [], countryRatesReader = () => [], uaRatesReader = () => [], pagesEditor = null, stagedCertificates = [], uploading = false, draftEpoch = 0, backendHealthEditorControl = null, vhostBalancingControl = null, vhostHeadersControl = null, headersPreviewControl = null, presetsRefresh = () => { };
const chartHistory = new Map();
const backendTrafficHistory = new Map();
const backendRequestHistory = new Map();
const vhostTrafficHistory = new Map();
const dialog = $("vhost-dialog");
const form = $("vhost-form"), container = $("vhost-fields");
const text = (tag, key, cls) => { const node = el(tag, t(key), cls); node.dataset.i18n = key; return node; };
const field = (parent, name, key, value, type = "text", options = {}) => {
  const label = el("label", undefined, type === "checkbox" ? "check vh-check" : "vh-field");
  const input = document.createElement(type === "textarea" ? "textarea" : type === "select" ? "select" : "input");
  input.name = name;
  if (type === "select") for (const [val, key] of options.values || []) { const option = text("option", key); option.value = val; input.append(option); }
  else if (type !== "textarea") input.type = type;
  if (type === "checkbox") input.checked = Boolean(value); else input.value = value ?? "";
  for (const attr of ["min", "max", "step", "maxLength", "rows", "required", "pattern", "readOnly"]) if (Object.hasOwn(options, attr)) input[attr] = options[attr];
  if (options.switch) input.classList.add("switch");
  if (type === "textarea") input.spellcheck = false;
  if (type === "checkbox") label.append(input, text("span", key)); else label.append(text("span", key), input);
  parent.append(label); return input;
};
const group = (key, advanced = false) => {
  const box = el(advanced ? "details" : "fieldset", undefined, "vh-group");
  box.dataset.tab = ({ vhEditor: "details", vhFrontends: "details", vhBackendPool: "backends", vhBackendDiagnostics: "headers", vhProxyTimeouts: "backends", vhBalancing: "backends", vhSticky: "backends", vhHealth: "health", vhPassiveHealth: "health", vhSecurity: "security", vhTrafficPolicy: "security", vhTinyauth: "auth", vhResponsePolicy: "headers", vhHeaders: "headers", policyTitle: "headers", vhHeadersPreview: "headers", vhLocations: "locations", vhSsl: "ssl", vhSslSettings: "ssl", vhCache: "cache", vhCompression: "compression", vhTransform: "transform", vhPages: "pages" })[key] || "details"; box.append(text(advanced ? "summary" : "legend", key));
  const body = el("div", undefined, "vh-grid"); box.append(body); container.append(box); return body;
};
const note = (parent, key) => { const node = text("p", key, "fine vh-wide"); parent.append(node); return node; };
const subsection = (parent, key) => {
  const box = el("section", undefined, "vh-wide vh-setting-section");
  box.append(text("h3", key));
  const body = el("div", undefined, "vh-grid");
  box.append(body); parent.append(box);
  return body;
};
const button = (key, callback, cls = "quiet") => { const b = text("button", key, cls); b.type = "button"; b.addEventListener("click", callback); return b; };
const read = (name, scope = form) => scope.querySelector(`[name="${name}"]`);
const str = (name, scope) => read(name, scope).value.trim();
const num = (name, scope) => { const value = Number(str(name, scope)); if (!Number.isSafeInteger(value)) throw new Error(t("vhJsonInvalid")); return value; };
const yes = (name, scope) => read(name, scope).checked;
const lines = value => value.split(/[\n,]+/).map(s => s.trim()).filter(Boolean);
const nullable = (name, scope) => str(name, scope) || null;
const optionalPort = (name, scope) => { const value = str(name, scope); return value ? Number(value) : null; };
const defaultProxyTimeouts = () => ({ connect_timeout_seconds: 10, response_header_timeout_seconds: 120, read_timeout_seconds: 60, send_timeout_seconds: 60 });
const changed = () => { dirty = true; };
const fillWebServices = (select, chosen = "") => {
  const first = el("option", t("webServiceSelect")); first.value = "";
  select.replaceChildren(first, ...(envelope?.config.web_services || []).map(service => { const option = el("option", service.name || service.id); option.value = service.id; return option; }));
  if (chosen && !Array.from(select.options).some(option => option.value === chosen)) { const missing = el("option", `${chosen} / ${t("locationMissing")}`); missing.value = chosen; select.append(missing); }
  select.value = chosen;
};
const allowDiscard = async () => { if (!dirty) return true; if (!(await appConfirm(t("vhUnsaved"), { danger: true, confirmLabel: t("discardAction") }))) return false; dirty = false; return true; };
const defaults = () => ({
  id: "", enabled: true, force_ssl: false, www_redirect: false, www_redirect_target: null, forward_client_ip: true, websockets: false, websocket_legacy_support: false, websocket_rfc8441: false, websocket_rfc9220: false, http2_enabled: true, http3_enabled: true, cloudflare_client_ip: false, timing_headers: false, timing_header_names: "standard", timing_allow_origin: [], backend_header: false, backend_timing_header: false,
  frontend: { hosts: [], listener_ids: [] },
  source: { type: "reverse_proxy" },
  backends: [{ id: "origin-1", url: "", weight: 1, enabled: true, pool_eligible: true, allow_private: true, accept_local_listener_risk: false, preserve_host: true, protocol: "http1", tls_verify: false }],
  error_fallback: null, cache: { enabled: false }, compression: { enabled: null, gzip: null, br: null, zstd: null, deflate: null }, transform: { enabled: false }, rate_limit: {}, method_policy: { mode: "off", methods: [] }, content_type_policy: { enabled: false, blocked: [] }, security_bypass_cidrs: [], routes: [], headers: {}, acl_profile_id: null, acl_profile_ids: [], acl: null, allow_certificate_mismatch: false, tls_policy: null, proxy_timeouts: defaultProxyTimeouts()
});

function activateTab(name) { if (document.querySelector("#vhost-tabs button.active")?.dataset.tab !== name) container.scrollTop = 0; document.querySelectorAll("#vhost-tabs button").forEach(b => { const active = b.dataset.tab === name; b.classList.toggle("active", active); b.setAttribute("aria-pressed", String(active)); b.setAttribute("aria-selected", String(active)); b.tabIndex = active ? 0 : -1; }); container.querySelectorAll(".vh-group").forEach(g => g.hidden = g.dataset.tab !== name); }
function initTabs() { const tabs = $("vhost-tabs"); tabs.replaceChildren(); tabs.setAttribute("role", "tablist"); for (const [name, key] of [["details", "vhDetailsTab"], ["backends", "vhBackendPool"], ["health", "vhHealth"], ["locations", "vhLocations"], ["auth", "vhTabAuth"], ["ssl", "vhSsl"], ["cache", "vhCache"], ["compression", "vhCompression"], ["transform", "vhTransform"], ["security", "vhSecurity"], ["headers", "vhTabHeaders"], ["pages", "vhPages"]]) { const b = button(key, () => activateTab(name)); b.dataset.tab = name; b.setAttribute("role", "tab"); b.addEventListener("keydown", event => { const buttons = [...tabs.querySelectorAll("button")], index = buttons.indexOf(b); let next; if (event.key === "ArrowRight" || event.key === "ArrowDown") next = (index + 1) % buttons.length; else if (event.key === "ArrowLeft" || event.key === "ArrowUp") next = (index + buttons.length - 1) % buttons.length; else if (event.key === "Home") next = 0; else if (event.key === "End") next = buttons.length - 1; else return; event.preventDefault(); activateTab(buttons[next].dataset.tab); buttons[next].focus(); }); tabs.append(b); } activateTab("details"); }
function jsonDrawer(parent, { name, titleKey, helpKey, value, maxLength, validate = value => value, apply }) {
  const node = el("details", undefined, "vh-wide vh-json-editor"), summary = el("summary"), status = el("span", undefined, "vh-json-status");
  node.dataset.jsonSection = name; summary.append(text("span", titleKey), status); node.append(summary);
  const body = el("div", undefined, "vh-grid vh-json-body"); node.append(body); parent.append(node); note(body, helpKey);
  const target = document.createElement("textarea"); target.name = name; target.hidden = true; target.value = JSON.stringify(value, null, 2); body.append(target);
  const source = field(body, `${name}-json-draft`, titleKey, target.value, "textarea", { rows: 10, maxLength }); source.classList.add("vh-json-source"); source.setAttribute("aria-label", t(titleKey));
  const toolbar = el("div", undefined, "vh-wide vh-json-toolbar"), message = el("p", undefined, "fine vh-wide vh-json-message"); message.hidden = true; message.setAttribute("role", "status");
  let baseline = target.value, pending = false;
  const parse = () => validate(JSON.parse(source.value));
  const fail = error => { message.textContent = error.message || t("vhJsonInvalid"); message.hidden = false; message.classList.add("is-error"); source.setCustomValidity(message.textContent); };
  const update = () => {
    pending = source.value !== baseline; status.textContent = t(pending ? "vhJsonDraft" : "vhJsonSynced"); node.classList.toggle("has-json-draft", pending);
    applyButton.disabled = !pending; source.setCustomValidity(pending ? t("vhJsonPending") : "");
  };
  const refresh = () => { if (pending) return; baseline = target.value; source.value = baseline; update(); };
  const applyButton = button("vhJsonApply", () => {
    try {
      if (target.value !== baseline) throw Error(t("vhJsonConflict"));
      const next = parse(); apply(next); target.value = JSON.stringify(next, null, 2);
      pending = false; refresh(); message.classList.remove("is-error"); message.textContent = t("vhJsonApplied"); message.hidden = false;
      target.dispatchEvent(new Event("change", { bubbles: true })); changed();
    } catch (error) { fail(error); }
  }, "primary");
  const formatButton = button("vhJsonFormat", () => { try { const next = parse(); source.value = JSON.stringify(next, null, 2); message.hidden = true; update(); if (pending) changed(); } catch (error) { fail(error); } });
  const reloadButton = button("vhJsonReload", async () => {
    if (pending && !(await appConfirm(t("vhJsonReloadConfirm"), { danger: true, confirmLabel: t("discardAction") }))) return;
    pending = false; refresh(); message.hidden = true;
  });
  toolbar.append(applyButton, formatButton, reloadButton); body.append(toolbar, message);
  source.addEventListener("input", () => { message.hidden = true; update(); if (pending) { try { parse(); } catch (error) { fail(error); } } });
  source.addEventListener("invalid", () => { node.open = true; activateTab(node.closest(".vh-group")?.dataset.tab || "details"); });
  node.addEventListener("toggle", () => { if (node.open) refresh(); }); update();
  return { node, target, refresh };
}
function validateInlineAcl(value) {
  if (value === null) return value;
  if (!value || typeof value !== "object" || Array.isArray(value) || Object.keys(value).some(key => !["default", "rules"].includes(key))
    || (value.default !== undefined && !["allow", "deny"].includes(value.default))
    || (value.rules !== undefined && (!Array.isArray(value.rules) || value.rules.length > 128 || value.rules.some(rule => !rule || typeof rule !== "object" || Array.isArray(rule)
      || Object.keys(rule).some(key => !["network", "action"].includes(key)) || typeof rule.network !== "string" || !rule.network.trim() || rule.network.length > 254 || !["allow", "deny"].includes(rule.action))))) throw Error(t("vhJsonInvalidAcl"));
  return value;
}
function validateLocations(value) {
  if (!Array.isArray(value) || value.length > 64 || value.some(route => !route || typeof route !== "object" || Array.isArray(route))) throw Error(t("vhJsonInvalidPaths"));
  return value;
}
function collectCache() { const tri = name => str(name) === "" ? null : str(name) === "on", number = (name, mul = 1) => { if (str(name) === "") return null; const value = Number(str(name)) * mul; if (!Number.isSafeInteger(value)) throw new Error(t("vhJsonInvalid")); return value; }; return { enabled: tri("vh-cache-enabled"), max_ttl_seconds: number("vh-cache-ttl"), default_ttl_seconds: number("vh-cache-default"), max_object_bytes: number("vh-cache-object", 1024), store_compression: str("vh-cache-store-compression") || null, store_compression_level: number("vh-cache-store-compression-level"), bypass_query: tri("vh-cache-query"), static_ignore_cookies: tri("vh-cache-static-cookie"), static_ignore_vary_cookie: tri("vh-cache-static-vary-cookie"), static_extensions: yes("vh-cache-static-custom") ? lines(str("vh-cache-static-extensions")).map(v => v.replace(/^\./, "").toLowerCase()) : null, cacheable_statuses: yes("vh-cache-statuses-custom") ? str("vh-cache-statuses").split(/[\s,]+/).filter(Boolean).map(Number) : null, expose_status: tri("vh-cache-status"), expose_hits: tri("vh-cache-hits"), expose_cache_status: tri("vh-cache-rfc"), expose_resident_age: tri("vh-cache-resident-age"), expose_only_hits: tri("vh-cache-only-hits"), expose_detailed_status: tri("vh-cache-detailed-status"), bypass_prefixes: yes("vh-cache-prefix-custom") ? lines(str("vh-cache-prefixes")) : null, http_invalidation_allowed_cidrs: yes("vh-cache-invalidation-custom") ? lines(str("vh-cache-invalidation-cidrs")) : null, unsafe_force: { enabled: yes("vh-cache-force-enabled"), targets: lines(str("vh-cache-force-targets")) }, rules: vhostCacheRulesEditor ? vhostCacheRulesEditor.read() : [], ignore_global_rules: vhostCacheRulesEditor ? vhostCacheRulesEditor.ignoreGlobal() : false }; }
function collectCompression() { const tri = name => str(name) === "" ? null : str(name) === "on"; return { enabled: tri("vh-compression-enabled"), zstd: tri("vh-compression-zstd"), br: tri("vh-compression-br"), gzip: tri("vh-compression-gzip"), deflate: tri("vh-compression-deflate") }; }
function collectTransform() {
  const tri = name => str(name) === "" ? null : str(name) === "on";
  return {
    enabled: yes("vh-transform-enabled"),
    javascript: tri("vh-transform-javascript"),
    css: tri("vh-transform-css"),
    html: tri("vh-transform-html"),
    svg: tri("vh-transform-svg"),
    json: tri("vh-transform-json"),
    extensions: yes("vh-transform-extensions-custom") ? lines(str("vh-transform-extensions")).map(v => v.replace(/^\./, "").toLowerCase()) : null
  };
}
async function purge(id) { if (!(await appConfirm(t("vhPurgeConfirm"), { danger: true }))) return; try { const result = await api(`/api/cache/purge?vhost=${encodeURIComponent(id)}`, { method: "POST", body: "{}" }); toast(`${t("cachePurged")}: ${result.purged_entries}`); await refresh(true); } catch (error) { toast(error.message, true); } }
function validateHeaders(value) {
  const fail = () => { throw new Error(t("headersInvalid")); };
  if (!value || Array.isArray(value) || typeof value !== "object" || Object.keys(value).some(k => !["request", "response"].includes(k))) fail();
  for (const direction of ["request", "response"]) {
    const rules = Object.hasOwn(value, direction) ? value[direction] : []; if (!Array.isArray(rules) || rules.length > 32) fail(); for (const rule of rules) {
      if (!rule || typeof rule !== "object" || Object.keys(rule).some(k => !["op", "name", "value"].includes(k)) || !["set", "append", "remove"].includes(rule.op) || typeof rule.name !== "string" || rule.name.length > 128 || !/^[-!#$%&'*+.^_`|~0-9A-Za-z]+$/.test(rule.name)) fail();
      const name = rule.name.toLowerCase(); if (["host", "connection", "content-length", "transfer-encoding", "te", "trailer", "content-encoding", "content-range", "upgrade", "keep-alive", "proxy-connection", "proxy-authorization", "proxy-authenticate", "forwarded", "x-real-ip", "x-request-id", "x-rust-proxy-backend", "x-rust-proxy-backend-time", "x-rustproxy-backend-time"].includes(name) || name.startsWith("x-forwarded-") || name.startsWith("sec-websocket-")) throw new Error(t("headersProtected"));
      if (rule.op === "remove") { if (Object.hasOwn(rule, "value") && rule.value !== null) fail(); } else if (typeof rule.value !== "string" || rule.value.length > 8192 || /[\r\n\0]/.test(rule.value)) fail();
    }
  } return value;
}

const HEADER_VARIABLES = [["srv_id", false], ["srv_url", false], ["location", false], ["vhost", false], ["lb_algorithm", false], ["hash_key", false], ["client_ip", false], ["country", false], ["req_id", false], ["method", false], ["host", false], ["path", false], ["cache_status", true], ["backend_time", true]];
const DIAGNOSTIC_PRESETS = [
  { key: "hdrPresetServedBy", direction: "response", rule: { op: "set", name: "X-Served-By", value: "%[srv_id]" } },
  { key: "hdrPresetLocation", direction: "response", rule: { op: "set", name: "X-Location", value: "%[location]" } },
  { key: "hdrPresetBalance", direction: "response", rule: { op: "set", name: "X-LB", value: "%[lb_algorithm] %[hash_key]" } },
  { key: "hdrPresetDebug", direction: "response", rule: { op: "set", name: "X-Debug", value: "%[vhost]/%[location] -> %[srv_id] (%[cache_status], %[backend_time])" } },
  { key: "hdrPresetUpstream", direction: "request", rule: { op: "set", name: "X-Shard", value: "%[srv_id]" } }
];
function headerEditors(parent, initial, target = read("headers"), onChange = changed, exampleContext = () => ({})) {
  const holders = {}, adders = {}, emptyStates = {};
  const renumber = direction => {
    const rows = holders[direction];
    if (emptyStates[direction]) emptyStates[direction].hidden = rows.children.length > 0;
  };
  const sync = () => {
    const result = {};
    for (const direction of ["request", "response"]) result[direction] = [...holders[direction].children].map(row => {
      const op = str("rule-op", row), name = str("rule-name", row), value = read("rule-value", row).value;
      return op === "remove" ? { op, name } : { op, name, value };
    });
    target.value = JSON.stringify(result, null, 2); target.setCustomValidity(""); onChange();
  };
  for (const direction of ["request", "response"]) {
    const block = el("section", undefined, "vh-wide location-header-direction location-header-editor"); block.dataset.headerDirection = direction;
    const heading = el("div", undefined, "location-header-direction-head");
    heading.append(text("h3", direction === "response" ? "locationResponseHeaders" : "locationProxyHeaders"), text("p", "headerRuleHelp", "fine"));
    block.append(heading);
    const empty = text("p", "headerRulesEmpty", "fine vh-header-empty"); emptyStates[direction] = empty; block.append(empty);
    const rows = el("div", undefined, "vh-header-rows"); holders[direction] = rows; block.append(rows); parent.append(block);
    const add = (value = { op: "set", name: "", value: "" }) => {
      if (rows.children.length >= 32) { toast(t("headerLimit"), true); return; }
      const row = el("article", undefined, "vh-header-row hdr-row");
      const fields = el("div", undefined, "vh-header-rule-fields hdr-row-fields");
      field(fields, "rule-op", "headerOperation", value.op, "select", { values: [["set", "header_set"], ["append", "header_append"], ["remove", "header_remove"]] });
      const name = field(fields, "rule-name", "headerName", value.name, "text", { maxLength: 128 }); name.placeholder = "X-App-Header";
      const ruleValue = field(fields, "rule-value", "headerValue", value.value ?? "", "text", { maxLength: 8192 }); ruleValue.placeholder = direction === "response" ? "%[srv_id]" : "value";
      const removeButton = button("remove", () => { row.remove(); renumber(direction); sync(); }, "quiet hdr-row-remove");
      fields.append(removeButton); row.append(fields);
      const hint = el("p", "", "fine hdr-row-hint"); row.append(hint);
      const check = () => {
        const remove = str("rule-op", row) === "remove"; ruleValue.disabled = remove; row.classList.toggle("is-remove", remove);
        const result = remove ? { dynamic: false } : headerValueCheck(ruleValue.value, direction, headerExampleVars({ ...headerExampleContext, ...exampleContext() }));
        ruleValue.setCustomValidity(result.error || ""); row.classList.toggle("is-invalid", Boolean(result.error)); row.classList.toggle("is-dynamic", Boolean(result.dynamic));
        hint.hidden = !result.error && !result.dynamic;
        hint.textContent = result.error ? result.error : result.dynamic ? `${t("hdrExample")}: ${name.value || "X-…"}: ${result.rendered}` : "";
      };
      row.addEventListener("change", () => { check(); sync(); }); row.addEventListener("input", () => { check(); sync(); }); rows.append(row); check(); renumber(direction);
    };
    adders[direction] = add; for (const rule of initial[direction] || []) add(rule); renumber(direction);
    block.append(button("addHeader", () => { add(); sync(); }, "quiet location-add-header"));
    const chips = el("div", undefined, "hdr-vars"); chips.append(text("span", "hdrVariables", "hdr-vars-label"));
    let lastValue = null; rows.addEventListener("focusin", event => { if (event.target.name === "rule-value") lastValue = event.target; });
    for (const [name, responseOnly] of HEADER_VARIABLES) {
      if (responseOnly && direction === "request") continue;
      const chip = button("hdrVariables", () => {
        let target = lastValue?.isConnected && !lastValue.disabled ? lastValue : [...rows.querySelectorAll('[name="rule-value"]:not(:disabled)')].pop();
        if (!target) { add({ op: "set", name: "", value: "" }); target = [...rows.querySelectorAll('[name="rule-value"]')].pop(); }
        const token = `%[${name}]`, at = target.selectionStart ?? target.value.length;
        target.value = target.value.slice(0, at) + token + target.value.slice(target.selectionEnd ?? at); target.focus(); target.setSelectionRange(at + token.length, at + token.length); lastValue = target; target.dispatchEvent(new Event("input", { bubbles: true }));
      }, "quiet hdr-var");
      delete chip.dataset.i18n; chip.textContent = `%[${name}]`; chip.title = t(`hdrVar_${name}`); chips.append(chip);
    }
    block.append(chips);
  }
  const set = data => {
    const value = validateHeaders(data);
    for (const direction of ["request", "response"]) for (const rule of value[direction] || []) {
      const result = rule.op === "remove" ? {} : headerValueCheck(rule.value, direction);
      if (result.error) throw Error(result.error);
    }
    for (const direction of ["request", "response"]) {
      holders[direction].replaceChildren();
      for (const rule of value[direction] || []) adders[direction](rule);
      renumber(direction);
    }
    target.value = JSON.stringify(value, null, 2); target.setCustomValidity(""); onChange();
  };
  target.addEventListener("input", () => {
    try { set(JSON.parse(target.value)); }
    catch (error) { target.setCustomValidity(error.message || t("headersInvalid")); }
  });
  note(parent, "locationHeadersHelp"); note(parent, "hdrVariablesHelp");
  return { read: () => validateHeaders(JSON.parse(target.value)), set, add: (direction, rule) => { adders[direction](rule); renumber(direction); sync(); } };
}
function suspendDraft() {
  const state = {
    editing, revision, label: $("vhost-editing").textContent,
    fields: window.rustProxyDrafts.takeChildren(container), tabs: window.rustProxyDrafts.takeChildren($("vhost-tabs")),
    basicEditor, locationsReader, aclControl, readBindings, readHosts, countryRatesReader, uaRatesReader, pagesEditor, backendHealthEditorControl,
    stagedCertificates, uploading, vhostPolicyEditor, vhostCacheRulesEditor, vhostHeadersControl, headersPreviewControl, presetsRefresh
  };
  const title = read("id")?.value.trim() || editing || t("draftUntitled");
  draftEpoch++; editing = null; revision = null; dirty = false; stagedCertificates = []; uploading = false; dialog.close();
  return { title, state };
}
function restoreDraft(state) {
  draftEpoch++; window.rustProxyDrafts.restoreChildren(container, state.fields); window.rustProxyDrafts.restoreChildren($("vhost-tabs"), state.tabs);
  editing = state.editing; revision = state.revision; basicEditor = state.basicEditor; locationsReader = state.locationsReader; aclControl = state.aclControl;
  readBindings = state.readBindings; readHosts = state.readHosts; countryRatesReader = state.countryRatesReader; uaRatesReader = state.uaRatesReader || (() => []); pagesEditor = state.pagesEditor; backendHealthEditorControl = state.backendHealthEditorControl || null;
  vhostPolicyEditor = state.vhostPolicyEditor || null; vhostCacheRulesEditor = state.vhostCacheRulesEditor || null;
  vhostHeadersControl = state.vhostHeadersControl || null; headersPreviewControl = state.headersPreviewControl || null; presetsRefresh = state.presetsRefresh || (() => { });
  stagedCertificates = state.stagedCertificates || []; uploading = state.uploading === true; initialized = true; dirty = true; $("vhost-editing").textContent = state.label;
  if (!dialog.open) dialog.showModal(); if (latestStatus) renderStatus(latestStatus);
}
function closeEditor() {
  if (dirty) return window.rustProxyDrafts.dock("vhost");
  draftEpoch++; form.querySelectorAll('[type="password"]').forEach(input => input.value = ""); if (dialog.open) dialog.close(); return true;
}
$("vhost-close").addEventListener("click", closeEditor); dialog.addEventListener("cancel", event => { event.preventDefault(); closeEditor(); });
function administrationListenCandidates() {
  return [
    envelope?.config.administration?.listen,
    latestStatus?.administration?.locked_listen,
    latestStatus?.administration?.desired?.listen,
    latestStatus?.administration?.active?.listen,
    latestStatus?.admin_listen,
  ].map(value => String(value || "").trim()).filter((value, index, values) => value && values.indexOf(value) === index);
}
function adminListenerBackendCandidate(raw) {
  const splitSocket = value => {
    const textValue = String(value || "").trim();
    if (!textValue) return null;
    if (textValue.startsWith("[")) {
      const match = textValue.match(/^\[([^\]]+)\]:(\d+)$/); return match ? { host: match[1].toLowerCase(), port: Number(match[2]) } : null;
    }
    const at = textValue.lastIndexOf(":"); if (at <= 0) return null;
    const port = Number(textValue.slice(at + 1)); return Number.isInteger(port) ? { host: textValue.slice(0, at).toLowerCase(), port } : null;
  };
  const adminListeners = administrationListenCandidates().map(splitSocket).filter(Boolean);
  if (!adminListeners.length) return null;
  let parsed; try { parsed = new URL(String(raw || "").trim()); } catch { return false; }
  if (!['http:', 'https:'].includes(parsed.protocol)) return false;
  const port = parsed.port ? Number(parsed.port) : parsed.protocol === 'https:' ? 443 : 80;
  const host = parsed.hostname.replace(/^\[|\]$/g, '').toLowerCase();
  const loopback = value => value === 'localhost' || value === '::1' || /^127(?:\.\d{1,3}){3}$/.test(value);
  return adminListeners.some(admin => {
    if (port !== admin.port) return false;
    const wildcard = admin.host === '0.0.0.0' || admin.host === '::' || admin.host === '[::]';
    return host === admin.host || (wildcard && loopback(host)) || (loopback(admin.host) && loopback(host));
  });
}

function memberRow(parent, value = { id: `origin-${parent.children.length + 1}`, url: "", weight: 1, enabled: true, pool_eligible: true, allow_private: true, accept_local_listener_risk: false, preserve_host: true, protocol: "http1", tls_verify: false }) {
  if (parent.children.length >= 32) { toast(t("vhRowLimit"), true); return; }
  const row = el("article", undefined, "vh-member vh-row vh-backend-card");
  const head = el("div", undefined, "vh-backend-head"), identity = el("div", undefined, "vh-backend-identity");
  const title = el("strong", value.id || t("backend"), "vh-backend-title"), endpoint = el("span", value.url || "-", "fine vh-backend-endpoint");
  identity.append(title, endpoint); head.append(identity); const remove = button("remove", () => { row.remove(); backendHealthEditorControl?.refresh(); changed(); }); head.append(remove); row.append(head);

  const main = el("div", undefined, "vh-grid vh-backend-main"); row.append(main);
  const id = field(main, "member-id", "vhMemberId", value.id, "text", { pattern: "[A-Za-z0-9_\\-]{1,64}", maxLength: 64 });
  const url = field(main, "member-url", "vhUrl", value.url, "url", { maxLength: 512 });
  field(main, "member-weight", "vhWeight", value.weight ?? 1, "number", { required: true, min: 1, max: 256 });
  const protocol = field(main, "member-protocol", "vhProtocol", value.protocol || "http1", "select", { values: [["http1", "vhProtocolHttp1"], ["auto", "vhProtocolAuto"], ["http2", "vhProtocolHttp2"], ["h2", "vhProtocolH2Strict"]] });
  attachOriginProtocolDetails(main, protocol, url);

  const routing = el("div", undefined, "vh-wide vh-backend-switches"); main.append(routing);
  const controls = {};
  for (const [name, key, checked] of [["member-enabled", "enableSetting", value.enabled !== false], ["member-pool", "locationPoolEligible", value.pool_eligible !== false], ["member-backup", "vhBackup", value.backup], ["member-drain", "vhDrain", value.drain], ["member-health-enabled", "backendHealthEnabled", value.health_check_enabled !== false]]) controls[name] = field(routing, name, key, checked, "checkbox");
  const connection = el("div", undefined, "vh-wide vh-backend-switches vh-backend-connection"); main.append(connection);
  for (const name of ["member-enabled", "member-pool", "member-backup", "member-drain", "member-health-enabled"]) controls[name].classList.add("switch");
  controls["member-private"] = field(connection, "member-private", "vhPrivate", value.allow_private, "checkbox", { switch: true });
  const preserve = field(connection, "member-host", "vhPreserveHost", value.preserve_host === true, "checkbox", { switch: true });

  const advanced = el("details", undefined, "vh-wide vh-backend-advanced"), extra = el("div", undefined, "vh-grid"); advanced.append(text("summary", "advanced"), extra);
  field(extra, "member-allowlist", "vhAddressAllowlist", (value.address_allowlist || []).join("\n"), "textarea", { rows: 2, maxLength: 8192 });
  const riskGate = el("div", undefined, "vh-wide vh-local-risk-gate"); extra.append(riskGate);
  const localRisk = field(riskGate, "member-local-risk", "vhLocalListenerRisk", value.accept_local_listener_risk === true, "checkbox", { switch: true });
  localRisk.addEventListener("change", async () => { if (localRisk.checked && !(await appConfirm(t("vhLocalListenerRiskConfirm"), { danger: true }))) localRisk.checked = false; });
  note(riskGate, "vhLocalListenerRiskHelp");
  field(extra, "member-tls-name", "vhTlsServerName", value.tls_server_name || "", "text", { maxLength: 253, placeholder: "backend.example.internal" });
  const tlsVerify = field(extra, "member-tls-verify", "vhTlsVerify", value.tls_verify === true, "checkbox", { switch: true }); note(extra, "vhTlsVerifyHelp");
  field(extra, "member-ca", "vhCa", value.tls_ca_pem || "", "textarea", { rows: 2, maxLength: 65536 });
  field(extra, "member-proxy-protocol", "sendProxyProtocol", value.proxy_protocol || "", "select", { values: [["", "vhOff"], ["v1", "proxyProtocolV1"], ["v2", "proxyProtocolV2"]] }); note(extra, "vhSendProxyProtocolHelp");
  field(extra, "member-max-concurrent", "vhMaxConcurrentRequests", value.max_concurrent_requests ?? 0, "number", { required: true, min: 0, max: 1000000 });
  field(extra, "member-queue-timeout", "vhBackendQueueTimeout", value.queue_timeout_ms ?? 0, "number", { required: true, min: 0, max: 60000 });
  note(extra, "vhBackendCapacityHelp");
  const healthPanel = el("section", undefined, "vh-grid vh-backend-health-panel");
  const customHealth = field(healthPanel, "member-health-custom", "backendHealthOverride", value.health_check != null, "checkbox", { switch: true });
  const health = value.health_check || {};
  const healthFields = el("div", undefined, "vh-wide vh-grid vh-backend-health-fields"); healthPanel.append(healthFields);
  field(healthFields, "member-health-mode", "vhHealthMode", health.mode || "tcp", "select", { values: [["off", "vhOff"], ["tcp", "vhTcp"], ["http", "vhHttp"]] });
  field(healthFields, "member-health-path", "vhHealthPath", health.path ?? "/", "text", { maxLength: 1024 });
  field(healthFields, "member-health-host", "vhHealthHost", health.host ?? "", "text", { maxLength: 253 });
  field(healthFields, "member-health-port", "vhHealthPort", health.port ?? "", "number", { min: 1, max: 65535, step: 1 }).placeholder = t("vhHealthPortPlaceholder");
  field(healthFields, "member-health-expect-body", "vhHealthExpectBody", health.expect_body ?? "", "text", { maxLength: 256 });
  field(healthFields, "member-health-interval", "vhInterval", health.interval_ms ?? 5000, "number", { min: 250, max: 300000, required: true });
  field(healthFields, "member-health-timeout", "vhTimeout", health.timeout_ms ?? 2000, "number", { min: 50, max: 60000, required: true });
  field(healthFields, "member-health-slow", "vhSlow", health.slow_response_ms ?? 1500, "number", { min: 0, max: 60000, required: true });
  field(healthFields, "member-health-fall", "vhFall", health.fall ?? 3, "number", { min: 1, max: 20, required: true });
  field(healthFields, "member-health-rise", "vhRise", health.rise ?? 2, "number", { min: 1, max: 20, required: true });
  field(healthFields, "member-health-min", "vhStatusMin", health.expected_status_min ?? 200, "number", { min: 100, max: 599, required: true });
  field(healthFields, "member-health-max", "vhStatusMax", health.expected_status_max ?? 399, "number", { min: 100, max: 599, required: true });
  const syncHealth = () => {
    const editable = controls["member-health-enabled"].checked && customHealth.checked;
    healthFields.hidden = !customHealth.checked;
    healthFields.querySelectorAll("input,select").forEach(input => { input.disabled = !editable; });
  };
  let customInitialized = value.health_check != null;
  customHealth.addEventListener("change", () => {
    if (customHealth.checked && !customInitialized) { inheritBackendHealthInputs(healthPanel); customInitialized = true; }
    syncHealth();
  });
  controls["member-health-enabled"].addEventListener("change", () => { syncHealth(); backendHealthEditorControl?.refresh(); });
  row.memberHealthPanel = healthPanel;
  row.memberHealthEnabled = controls["member-health-enabled"];
  syncHealth();
  row.append(advanced);

  const actions = el("div", undefined, "vh-backend-actions");
  actions.append(button("vhDebugOriginPreset", async () => {
    if (!(await appConfirm(t("vhDebugOriginTlsWarning"), { danger: true }))) return;
    if (!url.value.trim()) url.value = "https://127.0.0.1:9000";
    controls["member-pool"].checked = true; controls["member-private"].checked = true;
    protocol.value = "http1"; preserve.checked = true; tlsVerify.checked = false; protocol.dispatchEvent(new Event("change")); syncRisk(); changed();
  }));
  actions.append(text("span", "vhOriginPresetHelp", "fine")); row.append(actions);

  const syncIdentity = () => { title.textContent = id.value.trim() || t("backend"); endpoint.textContent = url.value.trim() || "-"; };
  const syncRisk = (clearWhenHidden = false) => {
    const show = adminListenerBackendCandidate(url.value);
    riskGate.hidden = show !== true;
    if (clearWhenHidden && show === false) localRisk.checked = false;
  };
  id.addEventListener("input", () => { syncIdentity(); backendHealthEditorControl?.refresh(); }); url.addEventListener("input", () => { syncIdentity(); syncRisk(true); backendHealthEditorControl?.refresh(); }); url.addEventListener("change", () => syncRisk(true));
  row.syncLocalRisk = () => syncRisk(false);
  syncIdentity(); syncRisk(false); parent.append(row); backendHealthEditorControl?.refresh();
}

function countryRateEditor(parent, values = [], onChange = changed) {
  const rows = el("div", undefined, "vh-wide vh-country-rates"); parent.append(rows);
  const add = (value = {}) => {
    if (rows.children.length >= 64) { toast(t("vhCountryRateLimit"), true); return; }
    const row = el("div", undefined, "vh-row vh-grid");
    field(row, "country-rate-country", "vhCountry", value.country || "", "text", { required: true, maxLength: 2, pattern: "[A-Za-z]{2}" });
    field(row, "country-rate-requests", "vhRateRequests", value.requests ?? 120, "number", { required: true, min: 1, max: 1000000 });
    field(row, "country-rate-window", "vhRateWindow", value.window_seconds ?? 60, "number", { required: true, min: 1, max: 3600 });
    field(row, "country-rate-burst", "vhRateBurst", value.burst ?? 30, "number", { required: true, min: 0, max: 1000000 });
    row.append(button("remove", () => { row.remove(); onChange(); })); rows.append(row);
  };
  for (const value of values) add(value);
  parent.append(button("vhAddCountryRate", () => { add(); onChange(); }));
  return () => [...rows.children].map(row => ({
    country: str("country-rate-country", row).toUpperCase(), requests: num("country-rate-requests", row),
    window_seconds: num("country-rate-window", row), burst: num("country-rate-burst", row)
  }));
}
function debugOriginIssues(members) {
  return members.filter(member => {
    let parsed; try { parsed = new URL(member.url); } catch { return false; }
    const host = parsed.hostname.replace(/^\[|\]$/g, ""), ipHost = /^\d{1,3}(?:\.\d{1,3}){3}$/.test(host) || host.includes(":");
    if (parsed.protocol !== "https:" || !ipHost) return false;
    return member.tls_verify === true && !String(member.tls_server_name || "").trim();
  });
}
function aclEditor(parent, initial, onChange = () => { }) {
  const enabled = field(parent, "acl-use", "aclUse", !!initial, "checkbox", { switch: true }), body = el("div", undefined, "vh-wide vh-grid"); parent.append(body);
  const policy = field(body, "acl-default", "aclDefault", initial?.default || "deny", "select", { values: [["deny", "aclDeny"], ["allow", "aclAllow"]] }), rows = el("div", undefined, "vh-wide"); body.append(rows);
  function add(value = { network: "", action: "allow" }) { const row = el("div", undefined, "acl-rule"); field(row, "network", "aclNetwork", value.network, "text", { maxLength: 254 }); field(row, "action", "aclAction", value.action, "select", { values: [["allow", "aclAllow"], ["deny", "aclDeny"]] }); row.append(button("remove", () => { row.remove(); onChange(); })); rows.append(row); }
  body.append(button("aclAdd", () => { add(); onChange(); })); for (const rule of initial?.rules || []) add(rule);
  const sync = () => { body.hidden = !enabled.checked; onChange(); }; enabled.addEventListener("change", sync); body.addEventListener("input", onChange); body.addEventListener("change", onChange); body.hidden = !enabled.checked;
  note(parent, "aclHelp"); return {
    read: () => enabled.checked ? { default: policy.value, rules: [...rows.children].map(r => ({ network: str("network", r), action: str("action", r) })) } : null,
    set: value => { validateInlineAcl(value); enabled.checked = value !== null; policy.value = value?.default || "deny"; rows.replaceChildren(); for (const rule of value?.rules || []) add(rule); body.hidden = !enabled.checked; onChange(); }
  };
}
function openLocationHelp(topic = "locations") {
  const dialog = $("location-help-dialog"), title = $("location-help-title"), body = $("location-help-body");
  if (!dialog || !title || !body) return;
  title.textContent = t(topic === "headers" ? "headersDocsTitle" : "locationDocsTitle");
  const section = (headingKey, keys, cls = "") => {
    const box = el("section", undefined, `location-doc-section ${cls}`.trim());
    if (headingKey) box.append(text("h3", headingKey));
    for (const key of keys) box.append(el("p", t(key)));
    return box;
  };
  if (topic === "headers") {
    body.replaceChildren(
      el("p", t("headersDocsIntro"), "location-doc-intro"),
      section("locationHeaders", ["headersDocsSet", "headersDocsAppend", "headersDocsRemove"]),
      section("advanced", ["headersDocsProtected", "headersDocsOrder"])
    );
  } else {
    body.replaceChildren(
      el("p", t("locationDocsIntro"), "location-doc-intro"),
      section("locationDocsMatchHeading", ["locationDocsPrefix", "locationDocsExact", "locationDocsRegex"]),
      section("locationDocsActionHeading", ["locationDocsReturn", "locationDocsRewrite"]),
      section("locationDocsPolicyHeading", ["locationDocsAccess", "locationDocsLimits"]),
      section("locationDocsExamplesHeading", ["locationDocsExampleExact", "locationDocsExampleStatic", "locationDocsExampleRegex"], "location-doc-examples")
    );
  }
  dialog.showModal();
}
const ERROR_FALLBACK_STATUSES = [403, 404, 500, 502, 503, 504];
let errorFallbackListId = 0;
const internalLocationIds = () => [...form.querySelectorAll('.vh-location [name="location-internal"]')].filter(box => box.checked)
  .map(box => read("location-id", box.closest(".vh-location"))?.value.trim()).filter(Boolean);
function errorFallbackFields(parent, prefix, value, keys) {
  const target = field(parent, `${prefix}-target`, keys.target, value?.target || "", "text", { maxLength: 64, pattern: "[A-Za-z0-9_\\-]{0,64}" });
  target.placeholder = t("errorFallbackTargetPlaceholder"); target.autocomplete = "off";
  const list = el("datalist"); list.id = `vh-error-fallback-targets-${++errorFallbackListId}`; target.setAttribute("list", list.id); target.closest("label").append(list);
  const fillTargets = () => list.replaceChildren(...internalLocationIds().map(id => { const option = el("option"); option.value = id; return option; }));
  target.addEventListener("focus", fillTargets);
  const box = el("div", undefined, "vh-field vh-error-fallback-statuses"), caption = text("span", keys.statuses);
  const hidden = document.createElement("input"); hidden.type = "hidden"; hidden.name = `${prefix}-statuses`;
  const chips = el("div", undefined, "vh-status-chips"); chips.setAttribute("role", "group"); chips.setAttribute("aria-label", t(keys.statuses));
  const initial = [...new Set((value?.statuses?.length ? value.statuses : [404]).map(Number))];
  const choices = [...ERROR_FALLBACK_STATUSES, ...initial.filter(code => !ERROR_FALLBACK_STATUSES.includes(code))];
  const boxes = choices.map(code => {
    const label = el("label", undefined, "vh-status-chip"), input = document.createElement("input");
    input.type = "checkbox"; input.value = String(code); input.checked = initial.includes(code);
    label.append(input, el("span", String(code))); chips.append(label); return input;
  });
  const write = () => { hidden.value = boxes.filter(input => input.checked).map(input => input.value).join(", "); };
  const sync = () => { const off = !target.value.trim(); box.classList.toggle("is-inactive", off); for (const input of boxes) input.disabled = off; };
  chips.addEventListener("change", event => {
    if (!boxes.some(input => input.checked)) event.target.checked = true;
    write(); hidden.dispatchEvent(new Event("input", { bubbles: true }));
  });
  target.addEventListener("input", sync);
  box.append(caption, chips, hidden); parent.append(box); write(); sync();
  return { target, statuses: hidden };
}
const LOCATION_GROUP = "__group__";
function locationsEditor(parent, values, onChange = changed) {
  const toolbar = el("div", undefined, "vh-wide location-toolbar"), rows = el("div", undefined, "vh-wide vh-locations");
  const addMenu = el("div", undefined, "location-add-menu"), templates = el("div", undefined, "location-templates"); templates.hidden = true;
  const showTemplates = open => { templates.hidden = !open; addTop.setAttribute("aria-expanded", String(open)); };
  const addTop = button("locationAdd", () => showTemplates(templates.hidden), "primary"); addTop.setAttribute("aria-haspopup", "true"); addTop.setAttribute("aria-expanded", "false");
  const template = (key, helpKey, make, openConditions = false) => {
    const choice = el("button", undefined, "location-template"); choice.type = "button"; choice.append(text("b", key), text("span", helpKey, "fine"));
    choice.addEventListener("click", () => { showTemplates(false); add(make(), openConditions); sync(); rows.lastElementChild?.scrollIntoView({ block: "nearest" }); rows.lastElementChild?.querySelector('[name="location-id"]')?.focus(); });
    templates.append(choice);
  };
  template("locationTplProxy", "locationTplProxyHelp", () => ({ id: nextId("api"), path_prefix: "/api/", rewrite: { mode: "strip_prefix" } }));
  template("locationTplWeb", "locationTplWebHelp", () => ({ id: nextId("files"), path_prefix: "/static/", source: { type: "web_server", web_service_id: "" } }));
  template("locationTplRedirect", "locationTplRedirectHelp", () => ({ id: nextId("redirect"), path_prefix: "/old/", redirect: { status: 301, target: "", preserve_query: true } }));
  template("locationTplReturn", "locationTplReturnHelp", () => ({ id: nextId("health"), match_type: "exact", path_prefix: "/healthz", response: { status: 200, content_type: "text/plain; charset=utf-8", body: "ok" } }));
  template("locationTplInternal", "locationTplInternalHelp", () => ({ id: nextId("error"), internal: true }));
  template("rtAddHostRule", "locationTplHostHelp", () => ({ id: nextId("host-rule"), match_type: "any", conditions: [{ source: "header", name: "", operator: "equals", values: [] }] }), true);
  template("locationTplBlank", "locationTplBlankHelp", () => ({}));
  addMenu.addEventListener("keydown", event => { if (event.key === "Escape" && !templates.hidden) { event.preventDefault(); event.stopPropagation(); showTemplates(false); addTop.focus(); } });
  addMenu.addEventListener("focusout", event => { if (!addMenu.contains(event.relatedTarget)) showTemplates(false); });
  addMenu.append(addTop, templates);
  toolbar.append(addMenu, button("documentation", () => openLocationHelp("locations")));
  parent.append(toolbar); note(parent, "locationHelp"); note(parent, "rtOrderHelp");
  const tester = routingTester(parent, () => readRows());
  parent.append(rows); let reloading = false;
  const nextId = base => { const used = new Set([...rows.children].map(r => str("location-id", r))); let n = 1; while (used.has(`${base}-${n}`)) n++; return `${base}-${n}`; };
  function readRows() {
    return [...rows.children].map(r => {
      const action = str("location-action", r), rewriteMode = str("location-rewrite-mode", r);
      const handled = action === "proxy" || action === "web_server";
      const internal = yes("location-internal", r), fallbackTarget = str("location-error-target", r);
      const fallbackStatuses = lines(str("location-error-statuses", r)).map(value => Number(value));
      const matchType = internal ? "prefix" : str("location-match", r), conditions = internal ? [] : r.readConditions();
      return {
        id: str("location-id", r), internal, path_prefix: internal || matchType === "any" ? "/" : str("location-path", r), match_type: matchType,
        ...(conditions.length ? { conditions } : {}),
        source: action === "web_server" ? { type: "web_server", web_service_id: str("location-web-service", r) } : { type: "reverse_proxy" },
        backend_id: action === "proxy" && !["", LOCATION_GROUP].includes(str("location-backend", r)) ? str("location-backend", r) : null,
        backend_ids: action === "proxy" && str("location-backend", r) === LOCATION_GROUP ? r.groupIds() : [],
        load_balancing: action === "proxy" && ["", LOCATION_GROUP].includes(str("location-backend", r)) ? r.readBalancing() : null,
        enabled: yes("location-enabled", r), cache: action === "proxy" && !conditions.length ? (str("location-cache", r) === "" ? null : str("location-cache", r) === "on") : conditions.length ? null : false,
        acl_profile_id: str("location-acl-profile", r) || null,
        acl: r.readAcl(),
        country_access: { mode: str("location-country-mode", r), countries: lines(str("location-country-list", r)).map(value => value.toUpperCase()) },
        method_policy: { mode: str("location-method-mode", r), methods: lines(str("location-method-list", r)).map(value => value.toUpperCase()) },
        rate_limit: internal ? { enabled: false } : r.readRate(),
        headers: r.readHeaders(),
        policy: r.readPolicy(),
        rewrite: { mode: handled ? rewriteMode : "preserve", value: handled && rewriteMode !== "preserve" ? read("location-rewrite-value", r).value.trim() : "" },
        response: action === "return" ? { status: Number(str("location-response-status", r)), content_type: str("location-response-type", r), body: read("location-response-body", r).value } : null,
        redirect: action === "redirect" ? { status: Number(str("location-redirect-status", r)), target: str("location-redirect-target", r), rewrite_pattern: nullable("location-redirect-pattern", r), preserve_query: yes("location-redirect-query", r) } : null,
        error_fallback: fallbackTarget ? { target: fallbackTarget, statuses: fallbackStatuses.length ? fallbackStatuses : [404] } : null
      };
    });
  }
  function renumber() { [...rows.children].forEach((row, index) => { if (row._order) row._order.textContent = String(index + 1); }); }
  function sync() { renumber(); if (reloading) return; try { read("paths").value = JSON.stringify(readRows(), null, 2); onChange(); } catch { } tester?.run(); }
  function memberOptions(select, chosen = select.value) { const base = text("option", "locationPool"); base.value = ""; const groupOption = text("option", "locationBackendGroup"); groupOption.value = LOCATION_GROUP; select.replaceChildren(base, groupOption, ...[...form.querySelectorAll(".vh-member")].map(m => { const id = str("member-id", m), o = el("option", `${id} / ${str("member-url", m)}`); o.value = id; return o; })); if (chosen && !Array.from(select.options).some(o => o.value === chosen)) { const o = el("option", `${chosen} / ${t("locationMissing")}`); o.value = chosen; select.append(o); } select.value = chosen; }
  function add(value = {}, openConditions = false, open = true) {
    if (rows.children.length >= 64) { toast(t("locationLimit"), true); return; }
    const row = el("details", undefined, "vh-location"); row.open = open;
    const summary = el("summary", undefined, "location-summary"), body = el("div", undefined, "vh-grid location-body"); row.append(summary, body);
    const sumOrder = el("span", String(rows.children.length + 1), "loc-order"), sumState = el("span", undefined, "loc-state"), sumId = el("span", "", "loc-id");
    const sumMatch = el("span", "", "loc-match"), sumPath = el("span", "", "loc-path"), sumAction = el("span", "", "loc-action"), sumChips = el("span", undefined, "loc-chips");
    sumState.setAttribute("role", "img"); summary.append(sumOrder, sumState, sumId, sumMatch, sumPath, sumAction, sumChips); row._order = sumOrder;
    const headline = el("p", "", "vh-wide location-headline"); body.append(headline);
    const card = (cls, number, key) => {
      const box = el("section", undefined, `location-card ${cls}`), head = el("h4", undefined, "location-card-title"), grid = el("div", undefined, "vh-grid location-card-grid");
      head.append(el("span", number, "location-step"), text("span", key)); box.append(head, grid); return [box, grid];
    };
    const [whenCard, whenGrid] = card("location-when", "1", "locationStepWhen"), [whatCard, whatGrid] = card("location-what", "2", "locationStepWhat");
    const cards = el("div", undefined, "vh-wide location-cards"); cards.append(whenCard, whatCard); body.append(cards);
    const options = el("section", undefined, "vh-wide location-options"), optionsHead = el("div", undefined, "location-options-head"), tabList = el("div", undefined, "location-tabs"), panels = el("div", undefined, "location-tab-panels");
    const optionsTitle = el("h4", undefined, "location-card-title"); optionsTitle.append(el("span", "3", "location-step"), text("span", "locationStepOptions"));
    tabList.setAttribute("role", "tablist"); optionsHead.append(optionsTitle, tabList); options.append(optionsHead, panels); body.append(options);
    const tabs = new Map(); let activeTab = "access";
    const optionTab = (name, key) => {
      const tab = el("button", undefined, "location-tab"), state = el("small", "", "location-tab-state"), panel = el("div", undefined, "vh-grid location-tab-panel");
      tab.type = "button"; tab.setAttribute("role", "tab"); tab.append(text("span", key), state); panel.setAttribute("role", "tabpanel"); panel.hidden = true;
      tab.addEventListener("click", () => selectTab(name)); tabList.append(tab); panels.append(panel); tabs.set(name, { tab, state, panel }); return panel;
    };
    const selectTab = name => {
      const available = item => !item.tab.hidden;
      let target = tabs.get(name); if (!target || !available(target)) target = [...tabs.values()].find(available);
      for (const [key, item] of tabs) { const on = item === target; if (on) activeTab = key; item.tab.setAttribute("aria-selected", String(on)); item.tab.classList.toggle("active", on); item.panel.hidden = !on; }
    };
    const setTabAvailable = (name, available) => { const item = tabs.get(name); item.tab.hidden = !available; if (!available && activeTab === name) selectTab("access"); else if (activeTab === name) selectTab(name); };
    const accessPanel = optionTab("access", "locationTabAccess"), ratePanel = optionTab("rate", "locationTabRate"), headersPanel = optionTab("headers", "locationTabHeaders"), cachePanel = optionTab("cache", "locationTabCache");
    const errorsPanel = optionTab("errors", "locationTabErrors"), backendPanel = optionTab("backend", "locationBalancing"), policyPanel = optionTab("policy", "policyTitle");
    row.addEventListener("invalid", event => {
      const panel = event.target.closest?.(".location-tab-panel"), entry = panel && [...tabs].find(([, item]) => item.panel === panel);
      if (entry) selectTab(entry[0]); row.open = true;
    }, true);
    const used = new Set([...rows.children].map(r => str("location-id", r))); let suffix = 1; while (used.has(`location-${suffix}`)) suffix++;
    field(whenGrid, "location-id", "locationId", value.id || `location-${suffix}`, "text", { required: true, pattern: "[A-Za-z0-9_\\-]{1,64}", maxLength: 64 });
    const match = field(whenGrid, "location-match", "locationMatchType", value.match_type || "prefix", "select", { values: [["prefix", "locationMatchPrefix"], ["prefix_priority", "locationMatchPriority"], ["exact", "locationMatchExact"], ["regex", "locationMatchRegex"], ["regex_insensitive", "locationMatchRegexI"], ["any", "locationMatchAny"]] });
    const path = field(whenGrid, "location-path", "locationPathPattern", value.path_prefix || "/", "text", { required: true, maxLength: 1024 }); path.placeholder = "/api or ^/api/v[0-9]+/";
    const internal = field(whenGrid, "location-internal", "locationInternal", value.internal === true, "checkbox", { switch: true });
    const initialAction = value.response ? "return" : value.redirect ? "redirect" : value.source?.type === "web_server" ? "web_server" : "proxy";
    const action = field(whatGrid, "location-action", "locationAction", initialAction, "select", { values: [["proxy", "locationProxyAction"], ["web_server", "locationWebServerAction"], ["redirect", "locationRedirectAction"], ["return", "locationReturnAction"]] });
    const initialTarget = value.backend_ids?.length ? LOCATION_GROUP : value.backend_id || "";
    const backend = field(whatGrid, "location-backend", "locationTarget", initialTarget, "select"); memberOptions(backend, initialTarget);
    const webService = field(whatGrid, "location-web-service", "webService", value.source?.web_service_id || "", "select"); fillWebServices(webService, value.source?.web_service_id || "");
    field(whatGrid, "location-enabled", "enableSetting", value.enabled !== false, "checkbox", { switch: true });
    const cache = field(cachePanel, "location-cache", "cacheEnabled", value.cache === true ? "on" : value.cache === false ? "off" : "", "select", { values: [["", "inherit"], ["on", "enabled"], ["off", "notEnabled"]] });

    const conditionBox = el("details", undefined, "vh-wide location-section location-conditions"), conditionBody = el("div", undefined, "vh-grid"); conditionBox.append(text("summary", "rtConditions"), conditionBody); whenGrid.append(conditionBox);
    conditionBox.open = openConditions || Boolean(value.conditions?.length);
    note(conditionBody, "rtConditionsHelp");
    const conditions = conditionsEditor(conditionBody, value.conditions || [], () => { syncUi(); sync(); }); row.readConditions = conditions.read;
    const conditionCacheNote = text("p", "rtNotCachedHelp", "fine vh-wide"); conditionBody.append(conditionCacheNote);
    const balancingBody = backendPanel; balancingBody.classList.add("location-balancing");
    const groupBox = el("div", undefined, "vh-wide location-group"); groupBox.append(text("span", "locationGroupMembers", "location-group-title"));
    const groupList = el("div", undefined, "location-group-list"); groupBox.append(groupList, text("p", "locationGroupHelp", "fine")); balancingBody.append(groupBox);
    const groupSelected = new Set(value.backend_ids || []);
    const renderGroup = () => {
      const all = balancingMembers(); for (const id of [...groupSelected]) if (!all.some(m => m.id === id)) groupSelected.delete(id);
      groupList.replaceChildren(...all.filter(m => m.id).map(member => {
        const label = el("label", undefined, "check location-group-member"), box = document.createElement("input"); box.type = "checkbox"; box.checked = groupSelected.has(member.id);
        box.addEventListener("change", () => { if (box.checked) groupSelected.add(member.id); else groupSelected.delete(member.id); balancingControl.refresh(); });
        const tags = [member.pool_eligible ? "" : t("locationOnlyTag"), member.backup ? t("vhBackup") : "", member.enabled ? "" : t("vhOff")].filter(Boolean).join(" / ");
        label.append(box, el("span", member.id), el("small", tags ? ` ${tags}` : "", "fine")); return label;
      }));
    };
    row.groupIds = () => { const ids = balancingMembers().map(m => m.id).filter(id => groupSelected.has(id)); if (!ids.length) throw new Error(t("locationGroupEmpty").replace("{location}", str("location-id", row))); return ids; };
    backend.addEventListener("change", () => { if (backend.value === LOCATION_GROUP) selectTab("backend"); });
    const ownBalancing = field(balancingBody, "location-lb-custom", "lbLocationOwn", Boolean(value.load_balancing), "checkbox", { switch: true });
    const balancingSlot = el("div", undefined, "vh-wide vh-grid"); balancingBody.append(balancingSlot);
    const balancingControl = balancingEditor(balancingSlot, {
      names: "location-lb-", value: value.load_balancing || { algorithm: "hash", hash: { source: "path" } }, stickyField: true,
      members: () => backend.value === LOCATION_GROUP ? balancingMembers().filter(m => groupSelected.has(m.id)) : balancingMembers(),
      explicit: () => backend.value === LOCATION_GROUP, poolId: () => str("id"), onChange: sync
    });
    const inheritNote = text("p", "lbLocationInherit", "fine vh-wide"); balancingBody.append(inheritNote);
    row.readBalancing = () => { if (!ownBalancing.checked) return null; balancingControl.validate(); const hash = balancingControl.hash(); return { algorithm: balancingControl.algorithm(), ...(hash ? { hash } : {}), sticky: balancingControl.sticky() }; };
    row.refreshBalancing = () => { renderGroup(); balancingControl.refresh(); };
    renderGroup();
    const handlingBody = whatGrid;
    errorFallbackFields(errorsPanel, "location-error", value.error_fallback, { target: "locationErrorFallbackTarget", statuses: "locationErrorFallbackStatuses" });
    note(errorsPanel, "locationErrorFallbackHelp");
    const rewriteMode = field(handlingBody, "location-rewrite-mode", "locationRewriteMode", value.rewrite?.mode || "preserve", "select", { values: [["preserve", "locationRewritePreserve"], ["strip_prefix", "locationRewriteStrip"], ["replace_prefix", "locationRewriteReplace"], ["regex", "locationRewriteRegex"]] });
    const rewriteValue = field(handlingBody, "location-rewrite-value", "locationRewriteValue", value.rewrite?.value || "", "text", { maxLength: 2048 });
    const returnBox = el("div", undefined, "vh-wide vh-grid location-return-box"); handlingBody.append(returnBox);
    field(returnBox, "location-response-status", "locationResponseStatus", value.response?.status ?? 200, "number", { min: 200, max: 599, required: true });
    field(returnBox, "location-response-type", "locationResponseType", value.response?.content_type || "text/plain; charset=utf-8", "text", { maxLength: 256, required: true });
    field(returnBox, "location-response-body", "locationResponseBody", value.response?.body || "", "textarea", { rows: 5, maxLength: 65536 });
    const redirectBox = el("div", undefined, "vh-wide vh-grid location-redirect-box"); handlingBody.append(redirectBox);
    field(redirectBox, "location-redirect-status", "locationRedirectStatus", value.redirect?.status ?? 302, "select", { values: [["301", "locationRedirect301"], ["302", "locationRedirect302"], ["303", "locationRedirect303"], ["307", "locationRedirect307"], ["308", "locationRedirect308"]] });
    field(redirectBox, "location-redirect-target", "locationRedirectTarget", value.redirect?.target || "", "url", { maxLength: 2048 });
    field(redirectBox, "location-redirect-pattern", "locationRedirectPattern", value.redirect?.rewrite_pattern || "", "text", { maxLength: 1024 });
    field(redirectBox, "location-redirect-query", "locationRedirectQuery", value.redirect?.preserve_query !== false, "checkbox", { switch: true });
    note(redirectBox, "locationRedirectHelp");
    const rewriteHelp = note(handlingBody, "locationRewriteHelp");

    const accessBody = accessPanel;
    const locationProfiles = subsection(accessBody, "vhAclProfile");
    const locationProfile = field(locationProfiles, "location-acl-profile", "locationAclProfile", value.acl_profile_id || "", "select");
    const locationNoProfile = text("option", "vhAclProfileNone"); locationNoProfile.value = "";
    locationProfile.append(locationNoProfile, ...(envelope?.config.acl_profiles || []).map(profile => { const option = el("option", profile.name || profile.id); option.value = profile.id; return option; }));
    locationProfile.value = value.acl_profile_id || "";
    const locationMethods = subsection(accessBody, "vhTrafficMethodsSection");
    field(locationMethods, "location-method-mode", "locationMethodMode", value.method_policy?.mode || "off", "select", { values: [["off", "vhOff"], ["allow", "locationMethodAllow"], ["block", "locationMethodBlock"]] });
    window.rustProxyMethodPicker?.attach(field(locationMethods, "location-method-list", "locationMethodList", (value.method_policy?.methods || []).join("\n"), "textarea", { rows: 3, maxLength: 1024 }));
    note(locationMethods, "locationMethodHelp");
    const locationCountries = subsection(accessBody, "vhTrafficCountrySection");
    field(locationCountries, "location-country-mode", "locationCountryMode", value.country_access?.mode || "off", "select", { values: [["off", "vhOff"], ["block", "vhCountryBlock"], ["allow", "vhCountryAllow"]] });
    field(locationCountries, "location-country-list", "locationCountryList", (value.country_access?.countries || []).join("\n"), "textarea", { rows: 3, maxLength: 1024 });
    note(locationCountries, "locationCountryHelp");
    const locationAcl = subsection(accessBody, "vhLocationIpAclSection");
    const acl = aclEditor(locationAcl, value.acl, sync); row.readAcl = () => acl.read();
    const rateValue = value.rate_limit || {}, onRateChange = () => { syncUi(); sync(); };
    const rateMain = subsection(ratePanel, "locationRateSection");
    const rateOn = field(rateMain, "location-rate-enabled", "locationRateEnabled", rateValue.enabled === true, "checkbox", { switch: true });
    const rateInputs = [["location-rate-requests", "vhRateRequests", rateValue.requests ?? 120, 1, 1000000], ["location-rate-window", "vhRateWindow", rateValue.window_seconds ?? 60, 1, 3600], ["location-rate-burst", "vhRateBurst", rateValue.burst ?? 30, 0, 1000000]]
      .map(([name, key, initial, min, max]) => field(rateMain, name, key, initial, "number", { required: true, min, max }));
    note(rateMain, "locationRateHelp");
    note(ratePanel, "locationRateOverridesHelp");
    const readRateCountries = countryRateEditor(subsection(ratePanel, "vhTrafficCountryRatesSection"), rateValue.country_limits || [], onRateChange);
    const readRateAgents = userAgentRateEditor(subsection(ratePanel, "vhUaRateTitle"), rateValue.user_agent_limits || [], false, onRateChange);
    row.readRate = () => ({ enabled: rateOn.checked, requests: Number(rateInputs[0].value), window_seconds: Number(rateInputs[1].value), burst: Number(rateInputs[2].value), country_limits: readRateCountries(), user_agent_limits: readRateAgents() });
    const syncRate = () => { for (const input of rateInputs) input.disabled = !rateOn.checked; };
    rateOn.addEventListener("change", syncRate); syncRate();
    const headerBody = headersPanel; headerBody.classList.add("location-header-editor");
    const headerToolbar = el("div", undefined, "vh-wide location-header-toolbar"), visualPane = el("div", undefined, "vh-wide vh-grid"), jsonPane = el("div", undefined, "vh-wide vh-grid"); jsonPane.hidden = true;
    const visualButton = button("headersVisualBuilder", () => { visualPane.hidden = false; jsonPane.hidden = true; }), jsonButton = button("headersAdvancedJson", () => { visualPane.hidden = true; jsonPane.hidden = false; }), docsButton = button("documentation", () => openLocationHelp("headers"));
    headerToolbar.append(visualButton, jsonButton, docsButton); headerBody.append(headerToolbar, visualPane, jsonPane);
    const raw = field(jsonPane, "location-headers", "headersAdvancedJson", JSON.stringify(value.headers || {}, null, 2), "textarea", { rows: 8, maxLength: 65536 });
    const editor = headerEditors(visualPane, value.headers || {}, raw, sync, () => ({ location: str("location-id", row) || "main" })); row.readHeaders = () => editor.read();

    const policyBody = policyPanel; policyBody.classList.add("policy-detail-body");
    const policyEditor = window.rustProxyPolicy.create({ value: value.policy || {}, scope: "location", onChange: sync });
    policyBody.append(policyEditor.node); row.readPolicy = () => policyEditor.read();

    const preview = el("section", undefined, "vh-wide location-preview");
    preview.append(text("h4", "locationPreviewTitle"));
    const previewStatus = text("p", "locationPreviewDisabled", "fine location-preview-disabled"); preview.append(previewStatus);
    const previewGrid = el("dl", undefined, "location-preview-grid"), previewValues = {};
    for (const [name, key] of [["match", "locationPreviewMatch"], ["handling", "locationPreviewHandling"], ["rewrite", "locationPreviewRewrite"], ["cache", "locationPreviewCache"], ["access", "locationPreviewAccess"], ["rate", "locationPreviewRate"], ["headers", "locationPreviewHeaders"]]) {
      const item = el("div"); item.append(text("dt", key)); const output = el("dd", "-"); previewValues[name] = output; item.append(output); previewGrid.append(item);
    }
    preview.append(previewGrid); body.append(preview);

    const actions = el("div", undefined, "vh-wide location-actions");
    const dedicated = button("locationAddBackend", () => { const members = form.querySelector(".vh-members"); let i = 1; const ids = new Set([...members.children].map(r => str("member-id", r))); while (ids.has(`location-origin-${i}`)) i++; const id = `location-origin-${i}`; memberRow(members, { id, url: "http://127.0.0.1:9001", weight: 1, enabled: true, pool_eligible: false, allow_private: false }); if (backend.value === LOCATION_GROUP) { groupSelected.add(id); memberOptions(backend, LOCATION_GROUP); row.refreshBalancing(); } else memberOptions(backend, id); sync(); activateTab("backends"); });
    const moveUp = button("rtMoveUp", () => { if (row.previousElementSibling) { rows.insertBefore(row, row.previousElementSibling); sync(); } });
    const moveDown = button("rtMoveDown", () => { if (row.nextElementSibling) { rows.insertBefore(row.nextElementSibling, row); sync(); } });
    actions.append(moveUp, moveDown, dedicated, button("remove", () => { row.remove(); sync(); })); body.append(actions);

    let policyCount = (value.policy?.rules || []).length;
    const syncUi = () => {
      const isReturn = action.value === "return", isRedirect = action.value === "redirect", isWeb = action.value === "web_server", isProxy = action.value === "proxy", isRegex = match.value === "regex" || match.value === "regex_insensitive";
      match.disabled = internal.checked; path.disabled = internal.checked || match.value === "any";
      match.closest("label").hidden = internal.checked; path.closest("label").hidden = internal.checked || match.value === "any";
      const conditional = !internal.checked && conditions.count() > 0;
      conditionBox.hidden = internal.checked; conditionCacheNote.hidden = !conditional;
      if (conditional) cache.value = "";
      backend.disabled = !isProxy; cache.disabled = !isProxy || conditional; dedicated.disabled = !isProxy;
      const isGroup = isProxy && backend.value === LOCATION_GROUP, pinned = isProxy && !["", LOCATION_GROUP].includes(backend.value);
      const balancingAvailable = isProxy && !pinned; setTabAvailable("backend", balancingAvailable); groupBox.hidden = !isGroup;
      ownBalancing.disabled = !isProxy || pinned; balancingSlot.hidden = !ownBalancing.checked; inheritNote.hidden = ownBalancing.checked;
      webService.disabled = !isWeb; webService.required = isWeb;
      backend.closest("label").hidden = !isProxy; webService.closest("label").hidden = !isWeb;
      rewriteMode.closest("label").hidden = isReturn || isRedirect; rewriteValue.closest("label").hidden = isReturn || isRedirect; rewriteHelp.hidden = isReturn || isRedirect;
      returnBox.hidden = !isReturn; redirectBox.hidden = !isRedirect; rewriteMode.disabled = isReturn || isRedirect; rewriteValue.disabled = isReturn || isRedirect || rewriteMode.value === "preserve" || rewriteMode.value === "strip_prefix";
      for (const option of rewriteMode.options) if (option.value === "regex") option.disabled = !isRegex;
      if (!isRegex && rewriteMode.value === "regex") rewriteMode.value = "preserve";
      path.placeholder = isRegex ? "^/api/v[0-9]+/" : "/api/";
      const id = str("location-id", row) || t("locationId"), pattern = internal.checked ? `@${id}` : match.value === "any" ? "*" : (str("location-path", row) || "/");
      const conditionNote = conditional ? ` / ${t("rtConditionCount").replace("{count}", String(conditions.count()))}` : "";
      const enabledNow = yes("location-enabled", row); let actionText;
      row.classList.toggle("is-disabled", !enabledNow); sumState.title = t(enabledNow ? "enabled" : "notEnabled"); sumState.setAttribute("aria-label", sumState.title);
      sumId.textContent = id; sumMatch.textContent = internal.checked ? t("locationInternalShort") : t(`locationMatch_${match.value}`); sumMatch.classList.toggle("is-internal", internal.checked);
      sumPath.textContent = `${pattern}${conditionNote}`;

      previewStatus.hidden = yes("location-enabled", row);
      previewValues.match.textContent = `${t(`locationMatch_${match.value}`)} / ${pattern}${conditionNote}`;
      if (isReturn) {
        const status = str("location-response-status", row) || "200", type = str("location-response-type", row) || "text/plain";
        previewValues.handling.textContent = `${t("locationReturnAction")}: HTTP ${status} / ${type} / ${t("locationPreviewBackendSkipped")}`; actionText = `${t("locationReturnAction")} ${status}`;
        previewValues.rewrite.textContent = "-";
        previewValues.cache.textContent = t("notEnabled");
      } else if (isRedirect) {
        const status = str("location-redirect-status", row) || "302", target = str("location-redirect-target", row) || "-", capture = str("location-redirect-pattern", row);
        previewValues.handling.textContent = `${t("locationRedirectAction")}: HTTP ${status} / ${target} / ${t("locationPreviewBackendSkipped")}`; actionText = `${t("locationRedirectAction")} ${status} / ${target}`;
        previewValues.rewrite.textContent = capture || "-";
        previewValues.cache.textContent = t("notEnabled");
      } else {
        if (isWeb) {
          const selected = webService.selectedOptions?.[0]?.textContent || t("webServiceSelect");
          previewValues.handling.textContent = `${t("locationWebServerAction")}: ${selected}`; actionText = `${t("locationWebServerShort")} / ${selected}`;
          previewValues.cache.textContent = t("notEnabled");
        } else {
          const selected = backend.value === LOCATION_GROUP ? `${t("locationBackendGroup")} (${[...groupSelected].join(", ") || "-"})` : backend.selectedOptions?.[0]?.textContent || t("locationPool");
          const shortTarget = backend.value === LOCATION_GROUP ? [...groupSelected].join(", ") || "-" : selected;
          const algorithmLabel = ownBalancing.checked && balancingAvailable ? ` / ${t(LB_ALGORITHMS.find(([v]) => v === balancingControl.algorithm())?.[1] || "vhAlgorithm")}${balancingControl.algorithm() === "hash" ? ` (${t(LB_SOURCES.find(([v]) => v === balancingControl.hash().source)?.[1] || "lbHash")})` : ""}` : "";
          previewValues.handling.textContent = `${t("locationProxyAction")}: ${selected}${algorithmLabel}`; actionText = `${t("locationProxyShort")} / ${shortTarget}`;
          previewValues.cache.textContent = t(cache.value === "on" ? "enabled" : cache.value === "off" ? "notEnabled" : "inherit");
        }
        const rewriteLabels = { preserve: "locationRewritePreserve", strip_prefix: "locationRewriteStrip", replace_prefix: "locationRewriteReplace", regex: "locationRewriteRegex" };
        const replacement = read("location-rewrite-value", row).value.trim();
        previewValues.rewrite.textContent = `${t(rewriteLabels[rewriteMode.value] || "locationRewritePreserve")}${replacement && !["preserve", "strip_prefix"].includes(rewriteMode.value) ? `: ${replacement}` : ""} / ${t("locationPreviewQueryPreserved")}`;
      }
      const accessParts = [];
      const profile = str("location-acl-profile", row); if (profile) accessParts.push(`${t("locationAclProfile")}: ${profile}`);
      const methodMode = str("location-method-mode", row); if (methodMode !== "off") accessParts.push(`${t("locationMethodMode")}: ${t(methodMode === "allow" ? "locationMethodAllow" : "locationMethodBlock")} ${lines(str("location-method-list", row)).join(", ")}`);
      const countryMode = str("location-country-mode", row); if (countryMode !== "off") accessParts.push(`${t("locationCountryMode")}: ${t(countryMode === "allow" ? "vhCountryAllow" : "vhCountryBlock")} ${lines(str("location-country-list", row)).join(", ")}`);
      if (yes("acl-use", row)) accessParts.push(t("locationPreviewCustomAcl"));
      previewValues.access.textContent = accessParts.length ? accessParts.join(" / ") : t("locationPreviewVhostAcl");
      const rateNow = row.readRate(), rateOverrides = rateNow.country_limits.length + rateNow.user_agent_limits.length, rateParts = [];
      if (rateNow.enabled) rateParts.push(t("locationRateSummary").replace("{requests}", String(rateNow.requests)).replace("{window}", String(rateNow.window_seconds)).replace("{burst}", String(rateNow.burst)));
      if (rateOverrides) rateParts.push(t("locationRateOverrides").replace("{count}", String(rateOverrides)));
      const rateState = internal.checked ? "" : rateNow.enabled ? `${rateNow.requests}/${rateNow.window_seconds}s` : rateOverrides ? String(rateOverrides) : "";
      previewValues.rate.textContent = rateParts.length && !internal.checked ? rateParts.join(" / ") : t("locationPreviewNoRate");
      setTabAvailable("rate", !internal.checked);
      let headerCount = 0;
      try {
        const headerValue = editor.read(), requestRules = headerValue.request?.length || 0, responseRules = headerValue.response?.length || 0;
        previewValues.headers.textContent = `${requestRules} ${t("locationPreviewRequestRules")} / ${responseRules} ${t("locationPreviewResponseRules")}`; headerCount = requestRules + responseRules;
      } catch { previewValues.headers.textContent = t("headersInvalid"); }
      sumAction.textContent = actionText || "";
      const fallbackTarget = str("location-error-target", row), fallbackStatuses = str("location-error-statuses", row).replace(/\s+/g, "");
      const visualRules = policyBody.querySelector(".policy-visual:not([hidden]) .policy-rules"); if (visualRules) policyCount = visualRules.querySelectorAll(":scope > .policy-rule").length;
      const cacheLabel = isProxy && !conditional ? t(cache.value === "on" ? "enabled" : cache.value === "off" ? "notEnabled" : "inherit") : "-";
      const ownLb = isProxy && balancingAvailable && (ownBalancing.checked || isGroup);
      const states = { access: accessParts.length ? String(accessParts.length) : "", headers: headerCount ? String(headerCount) : "", cache: isProxy && cache.value ? cacheLabel : "", errors: fallbackTarget ? `@${fallbackTarget}` : "", backend: isGroup ? t("locationChipGroup").replace("{count}", String(groupSelected.size)) : ownLb ? t("locationChipBalancing") : "", policy: policyCount ? String(policyCount) : "", rate: rateState };
      for (const [name, item] of tabs) { item.state.textContent = states[name] ? ` / ${states[name]}` : ""; item.tab.classList.toggle("is-set", Boolean(states[name])); }
      const chips = [];
      if (accessParts.length) chips.push(t("locationTabAccess"));
      if (rateState) chips.push(`${t("locationTabRate")} ${rateState}`);
      if (headerCount) chips.push(`${t("locationTabHeaders")} ${headerCount}`);
      if (isProxy && !conditional && cache.value) chips.push(`Cache: ${cacheLabel}`);
      if (states.backend) chips.push(states.backend);
      if (policyCount) chips.push(`${t("policyTitle")} ${policyCount}`);
      sumChips.replaceChildren(...chips.map(label => el("span", label, "loc-chip")));
      if (fallbackTarget) { const chip = el("span", `${t("locationChipFallback")} ${fallbackStatuses} / @${fallbackTarget}`, "loc-chip is-fallback"); sumChips.append(chip); }
      headline.textContent = `${internal.checked ? `@${id} (${t("locationInternalShort")})` : pattern}${conditionNote} / ${actionText || "-"}${fallbackTarget ? ` / ${t("locationChipFallback")} ${fallbackStatuses} / @${fallbackTarget}` : ""}${enabledNow ? "" : ` / ${t("notEnabled")}`}`;
    };
    row.addEventListener("input", () => { syncUi(); sync(); }); row.addEventListener("change", () => { syncUi(); sync(); });
    selectTab(value.backend_ids?.length || value.load_balancing ? "backend" : "access");
    rows.append(row); syncUi();
  }
  for (const value of values) add(value, false, false);
  const bottom = el("div", undefined, "vh-wide location-toolbar location-toolbar-bottom"); bottom.append(button("locationAdd", () => { add(); sync(); }, "primary")); parent.append(bottom);
  const refreshMembers = () => { for (const select of rows.querySelectorAll('[name="location-backend"]')) memberOptions(select); for (const row of rows.children) row.refreshBalancing?.(); };
  form.querySelector(".vh-members").addEventListener("input", refreshMembers); form.querySelector(".vh-members").addEventListener("change", refreshMembers);
  readRows.set = data => {
    validateLocations(data); const previous = [...rows.childNodes]; reloading = true;
    try { rows.replaceChildren(); for (const value of data) add(value, false, false); renumber(); readRows(); tester?.run(); }
    catch (error) { rows.replaceChildren(...previous); throw error; }
    finally { reloading = false; }
  };
  sync(); return readRows;
}
