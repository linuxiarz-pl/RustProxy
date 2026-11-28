"use strict";
(() => {
  const form = $("redirect-form"), dialog = $("redirect-dialog"), list = $("redirect-list"), rules = $("redirect-rules");
  if (!form || !dialog || !list || !rules) return;
  const sortColumns = ["id", "name", "hostname", "status", "target", "rules", "listeners", "certificate"];
  let redirectAutoCertificate = null, editing = null, revision = null, dirty = false, readRedirectBindings = () => [], readRedirectHosts = () => [], listPrefs = { sort: "id", descending: false }, ruleSerial = 0;
  function normalizeListPrefs(preferences) { return { sort: sortColumns.includes(preferences?.redirect_list_sort) ? preferences.redirect_list_sort : "id", descending: preferences?.redirect_list_descending === true }; }
  function syncSortDirection() { const control = $("redirect-sort-direction"); if (!control) return; control.textContent = listPrefs.descending ? "↓" : "↑"; control.setAttribute("aria-label", t(listPrefs.descending ? "backendSortDescending" : "backendSortAscending")); }
  function applyPreferences(preferences) { listPrefs = normalizeListPrefs(preferences); if ($("redirect-sort")) $("redirect-sort").value = listPrefs.sort; syncSortDirection(); render(); }
  async function saveListPrefs() { if (!authenticated) return; try { listPrefs = normalizeListPrefs(await window.rustProxyPreferences.update({ redirect_list_sort: listPrefs.sort, redirect_list_descending: listPrefs.descending })); if ($("redirect-sort")) $("redirect-sort").value = listPrefs.sort; syncSortDirection(); } catch (error) { if (error.status !== 401) toast(error.message, true); } }
  const syncEnabledControl = window.rustProxyEnableControl($("redirect-enabled"));
  const yes = id => $(id).checked;
  const value = id => $(id).value.trim();
  const i18n = (node, key) => { node.dataset.i18n = key; return node; };
  const text = (tag, key, cls) => i18n(el(tag, t(key), cls), key);
  const option = (value, key) => { const node = text("option", key); node.value = value; return node; };
  const pluralKey = (base, count) => { let kind = "other"; try { kind = new Intl.PluralRules(locale()).select(count); } catch { } return `${base}${kind === "one" ? "One" : kind === "few" ? "Few" : "Many"}`; };
  const defaults = () => ({
    id: "", name: "", enabled: true, http2_enabled: true, http3_enabled: true,
    frontend: { hosts: [], listener_ids: [] }, certificate_id: null,
    rules: [{ id: "root", enabled: true, source_scheme: "any", match_type: "prefix", path_prefix: "/", target_type: "url", target: "https://example.com/", target_scheme: "preserve", path_mode: "append", query_mode: "preserve", status_code: 308, cache_seconds: 0 }]
  });

  // ---- Editor tabs -------------------------------------------------------
  function activateTab(name) {
    for (const node of $("redirect-tabs").querySelectorAll("button[data-tab]")) { const on = node.dataset.tab === name; node.classList.toggle("active", on); node.setAttribute("aria-pressed", String(on)); }
    for (const group of $("redirect-fields").querySelectorAll(".vh-group[data-tab]")) group.hidden = group.dataset.tab !== name;
    $("redirect-fields").scrollTop = 0;
  }
  const activeTab = () => $("redirect-tabs").querySelector("button.active")?.dataset.tab || "details";

  // ---- Rule rows: one line of the rule table, expanded = When / Where ----
  const ruleBoxes = () => [...rules.querySelectorAll('[data-redirect-rule="1"]')];
  const nextRuleId = base => { const used = new Set(ruleBoxes().map(box => box.querySelector('[data-field="id"]').value.trim())); if (!used.has(base)) return base; let index = 2; while (used.has(`${base}-${index}`)) index++; return `${base}-${index}`; };
  function addRule(rule = {}, open = false) {
    const data = { ...defaults().rules[0], ...rule }, serial = ++ruleSerial;
    const box = el("details", undefined, "vh-location redirect-rule"); box.dataset.redirectRule = "1"; box.open = open;
    const summary = el("summary", undefined, "location-summary redirect-rule-summary");
    const sumOrder = el("span", "", "loc-order"), sumState = el("span", undefined, "loc-state"), sumId = el("span", "", "loc-id"), sumMatch = el("span", "", "loc-match"), sumPath = el("span", "", "loc-path"), sumAction = el("span", "", "loc-action"), sumChips = el("span", undefined, "loc-chips");
    sumState.setAttribute("role", "img"); summary.append(sumOrder, sumState, sumId, sumMatch, sumPath, sumAction, sumChips);
    const body = el("div", undefined, "vh-grid location-body"); box.append(summary, body);
    const headline = el("p", "", "vh-wide location-headline"); body.append(headline);
    const card = (cls, number, key) => { const section = el("section", undefined, `location-card ${cls}`), head = el("h4", undefined, "location-card-title"), grid = el("div", undefined, "vh-grid location-card-grid"); head.append(el("span", number, "location-step"), text("span", key)); section.append(head, grid); return [section, grid]; };
    const [whenCard, whenGrid] = card("location-when", "1", "redirectStepWhen"), [whereCard, whereGrid] = card("location-what", "2", "redirectStepWhere");
    const cards = el("div", undefined, "vh-wide location-cards redirect-rule-cards"); cards.append(whenCard, whereCard); body.append(cards);
    const input = (grid, labelKey, name, type = "text", cls = "") => { const label = el("label", undefined, cls); label.append(text("span", labelKey)); const node = el("input"); node.type = type; node.dataset.field = name; label.append(node); grid.append(label); return node; };
    const select = (grid, labelKey, name, values, cls = "") => { const label = el("label", undefined, cls); label.append(text("span", labelKey)); const node = el("select"); node.dataset.field = name; for (const [v, k] of values) node.append(option(v, k)); label.append(node); grid.append(label); return node; };
    const id = input(whenGrid, "redirectRuleId", "id"); id.required = true; id.maxLength = 64; id.pattern = "[A-Za-z0-9_\\-]{1,64}"; id.value = data.id;
    const enabledLabel = el("label", undefined, "check"), enabled = el("input", undefined, "switch"); enabled.type = "checkbox"; enabled.dataset.field = "enabled"; enabled.checked = data.enabled !== false; enabledLabel.append(enabled, text("span", "enabled")); whenGrid.append(enabledLabel);
    const sourceScheme = select(whenGrid, "redirectSourceScheme", "source_scheme", [["any", "redirectSchemeAny"], ["http", "redirectSchemeHttp"], ["https", "redirectSchemeHttps"]]); sourceScheme.value = data.source_scheme;
    const matchType = select(whenGrid, "redirectMatchType", "match_type", [["prefix", "redirectMatchPrefix"], ["exact", "redirectMatchExact"]]); matchType.value = data.match_type;
    const prefix = input(whenGrid, "redirectSourcePath", "path_prefix", "text", "vh-wide"); prefix.required = true; prefix.maxLength = 512; prefix.value = data.path_prefix; prefix.spellcheck = false;
    // Target type as three choice cards; the radio group carries data-field="target_type".
    const choices = el("div", undefined, "vh-wide vh-www-choices redirect-target-choices"); choices.setAttribute("role", "radiogroup"); choices.setAttribute("aria-label", t("redirectTargetType"));
    const kindInputs = [];
    for (const [kind, key, helpKey] of [["url", "redirectTargetUrl", "redirectTargetUrlHelp"], ["host", "redirectTargetHost", "redirectTargetHostHelp"], ["path", "redirectTargetPath", "redirectTargetPathHelp"]]) {
      const choice = el("label", undefined, "vh-www-choice"), radio = el("input"); radio.type = "radio"; radio.name = `redirect-target-type-${serial}`; radio.value = kind; radio.dataset.field = "target_type"; radio.checked = data.target_type === kind;
      const copy = el("span", undefined, "vh-www-choice-copy"); copy.append(text("b", key), text("small", helpKey));
      choice.append(radio, copy); choices.append(choice); kindInputs.push(radio);
    }
    if (!kindInputs.some(radio => radio.checked)) kindInputs[0].checked = true;
    whereGrid.append(choices);
    const targetScheme = select(whereGrid, "redirectTargetScheme", "target_scheme", [["preserve", "redirectSchemePreserve"], ["http", "redirectSchemeHttp"], ["https", "redirectSchemeHttps"]]); targetScheme.value = data.target_scheme;
    const target = input(whereGrid, "redirectTarget", "target", "text", "vh-wide redirect-target-field"); target.required = true; target.maxLength = 2048; target.value = data.target; target.spellcheck = false;
    const pathMode = select(whereGrid, "redirectPathMode", "path_mode", [["append", "redirectPathAppend"], ["strip_prefix", "redirectPathStrip"], ["replace", "redirectPathReplace"]]); pathMode.value = data.path_mode;
    const queryMode = select(whereGrid, "redirectQueryMode", "query_mode", [["preserve", "redirectQueryPreserve"], ["drop", "redirectQueryDrop"]]); queryMode.value = data.query_mode;
    const status = select(whereGrid, "redirectStatus", "status_code", [["301", "redirect301"], ["302", "redirect302"], ["303", "redirect303"], ["307", "redirect307"], ["308", "redirect308"]]); status.value = String(data.status_code);
    const cache = input(whereGrid, "redirectCacheSeconds", "cache_seconds", "number"); cache.min = "0"; cache.max = "31536000"; cache.step = "1"; cache.value = String(data.cache_seconds || 0);
    const actions = el("div", undefined, "vh-wide redirect-rule-actions");
    const duplicate = el("button", undefined, "quiet"); duplicate.type = "button"; i18n(duplicate, "copyEntry").textContent = t("copyEntry");
    duplicate.addEventListener("click", () => { const copy = readRule(box); copy.id = nextRuleId(`${copy.id}-copy`); const added = addRule(copy, true); box.after(added); renumber(); changed(); added.querySelector('[data-field="id"]').focus(); });
    const remove = el("button", undefined, "quiet"); remove.type = "button"; i18n(remove, "remove").textContent = t("remove");
    remove.addEventListener("click", () => { box.remove(); renumber(); changed(); });
    actions.append(duplicate, remove); body.append(actions);
    box._summary = { sumOrder, sumState, sumId, sumMatch, sumPath, sumAction, sumChips, headline };
    box.addEventListener("invalid", () => { box.open = true; activateTab("rules"); }, true);
    box.addEventListener("input", () => syncRule(box)); box.addEventListener("change", () => syncRule(box));
    rules.append(box); syncRule(box); return box;
  }
  const kindOf = box => box.querySelector('[data-field="target_type"]:checked')?.value || "url";
  function syncRule(box) {
    const kind = kindOf(box);
    box.querySelector('[data-field="target_scheme"]').closest("label").hidden = kind !== "host";
    const target = box.querySelector('[data-field="target"]'); target.placeholder = kind === "url" ? "https://app.example.com/" : kind === "host" ? "app.example.com:8443" : "/new-path";
    const targetLabel = target.closest("label").querySelector("span"), labelKey = { url: "redirectTargetLabelUrl", host: "redirectTargetLabelHost", path: "redirectTargetLabelPath" }[kind];
    if (targetLabel.dataset.i18n !== labelKey) { targetLabel.dataset.i18n = labelKey; targetLabel.textContent = t(labelKey); }
    for (const choice of box.querySelectorAll(".vh-www-choice")) choice.classList.toggle("is-selected", choice.querySelector("input").checked);
    const rule = readRule(box), s = box._summary;
    s.sumId.textContent = rule.id || "—"; s.sumMatch.textContent = t(rule.match_type === "exact" ? "redirectMatchExact" : "redirectMatchPrefix").toLowerCase(); s.sumPath.textContent = rule.path_prefix || "/";
    s.sumAction.textContent = `${rule.status_code} → ${describeTarget(rule)}`;
    s.sumState.classList.toggle("is-off", !rule.enabled); box.classList.toggle("is-disabled", !rule.enabled); s.sumState.setAttribute("aria-label", t(rule.enabled ? "enabled" : "vhDisabled"));
    s.sumChips.replaceChildren(...ruleChips(rule).map(label => el("span", label, "loc-chip")));
    const host = sampleHost(), sample = `${rule.source_scheme === "https" ? "https" : "http"}://${host}${samplePath(rule)}`;
    const location = ruleLocation(normalizeRule(rule), sample);
    s.headline.textContent = location ? `${sample} → ${rule.status_code} ${location}` : `${sample} → ${rule.status_code} ${describeTarget(rule)}`;
    updateRuleCount(); runTester();
  }
  function describeTarget(rule) {
    const target = rule.target || "—";
    if (rule.target_type === "host") return `${rule.target_scheme === "preserve" ? "" : `${rule.target_scheme}://`}${target}`;
    return target;
  }
  function ruleChips(rule) {
    const chips = [];
    if (rule.source_scheme !== "any") chips.push(t(rule.source_scheme === "http" ? "redirectChipHttpOnly" : "redirectChipHttpsOnly"));
    if (rule.path_mode !== "append") chips.push(t(rule.path_mode === "strip_prefix" ? "redirectChipStrip" : "redirectChipReplace"));
    if (rule.query_mode === "drop") chips.push(t("redirectChipNoQuery"));
    if (rule.cache_seconds > 0) chips.push(`${t("redirectChipCache")} ${rule.cache_seconds} s`);
    return chips;
  }
  function renumber() { ruleBoxes().forEach((box, index) => { box._summary.sumOrder.textContent = String(index + 1); }); updateRuleCount(); runTester(); }
  function updateRuleCount() { const count = $("redirect-rule-count"); if (count) count.textContent = `· ${ruleBoxes().length}`; }
  function readRule(box) {
    const get = name => box.querySelector(`[data-field="${name}"]`);
    return { id: get("id").value.trim(), enabled: get("enabled").checked, source_scheme: get("source_scheme").value, match_type: get("match_type").value, path_prefix: get("path_prefix").value.trim(), target_type: kindOf(box), target: get("target").value.trim(), target_scheme: get("target_scheme").value, path_mode: get("path_mode").value, query_mode: get("query_mode").value, status_code: Number(get("status_code").value), cache_seconds: Number(get("cache_seconds").value) || 0 };
  }

  // ---- Rule templates (only pre-fill ordinary fields) ---------------------
  const firstExactHost = () => { try { return readRedirectHosts().find(host => !host.startsWith("*")) || ""; } catch { return ""; } };
  function showTemplates(open) { $("redirect-rule-templates").hidden = !open; $("redirect-rule-add").setAttribute("aria-expanded", String(open)); }
  function buildTemplates() {
    const box = $("redirect-rule-templates"); box.replaceChildren();
    const template = (key, helpKey, make) => {
      const choice = el("button", undefined, "location-template"); choice.type = "button"; choice.append(text("b", key), text("span", helpKey, "fine"));
      choice.addEventListener("click", () => { showTemplates(false); const added = addRule(make(), true); renumber(); changed(); added.scrollIntoView({ block: "nearest" }); added.querySelector('[data-field="target"]').focus(); });
      box.append(choice);
    };
    template("redirectTplDomain", "redirectTplDomainHelp", () => ({ id: nextRuleId("domain"), match_type: "prefix", path_prefix: "/", target_type: "host", target: "", target_scheme: "https", path_mode: "append", query_mode: "preserve", status_code: 301 }));
    template("redirectTplHttps", "redirectTplHttpsHelp", () => ({ id: nextRuleId("https"), source_scheme: "http", match_type: "prefix", path_prefix: "/", target_type: "host", target: firstExactHost(), target_scheme: "https", path_mode: "append", query_mode: "preserve", status_code: 308 }));
    template("redirectTplPage", "redirectTplPageHelp", () => ({ id: nextRuleId("page"), match_type: "exact", path_prefix: "/old-page", target_type: "url", target: "", path_mode: "replace", query_mode: "preserve", status_code: 301 }));
    template("redirectTplDirectory", "redirectTplDirectoryHelp", () => ({ id: nextRuleId("directory"), match_type: "prefix", path_prefix: "/docs/", target_type: "host", target: "", target_scheme: "preserve", path_mode: "strip_prefix", query_mode: "preserve", status_code: 301 }));
    template("redirectTplBlank", "redirectTplBlankHelp", () => ({ id: nextRuleId(`rule-${ruleBoxes().length + 1}`) }));
  }

  // ---- Draft tester: mirrors src/redirect/mod.rs matching and Location ---
  function routingPath(raw) {
    if (!raw.startsWith("/")) return null;
    const bytes = [], source = new TextEncoder().encode(raw);
    for (let index = 0; index < source.length; index++) {
      const byte = source[index];
      if (byte === 0x25) {
        const hex = String.fromCharCode(source[index + 1] || 0, source[index + 2] || 0);
        if (!/^[0-9a-fA-F]{2}$/.test(hex)) return null;
        const decoded = parseInt(hex, 16); index += 2;
        if (decoded === 0x2f) { if (bytes.at(-1) !== 0x2f) bytes.push(0x2f); continue; }
        if (decoded < 32 || decoded === 127 || [0x5c, 0x25, 0x3f, 0x23, 0x3b].includes(decoded)) return null;
        bytes.push(decoded); continue;
      }
      if (byte <= 32 || byte === 127 || [0x5c, 0x3f, 0x23, 0x3b].includes(byte)) return null;
      if (byte !== 0x2f || bytes.at(-1) !== 0x2f) bytes.push(byte);
    }
    let path; try { path = new TextDecoder("utf-8", { fatal: true }).decode(new Uint8Array(bytes)); } catch { return null; }
    return path.split("/").some(segment => segment === "." || segment === "..") ? null : path;
  }
  function normalizeRule(rule) {
    let prefix = rule.path_prefix || "/";
    if (prefix.length > 1) prefix = prefix.replace(/\/+$/, "") || "/";
    return { ...rule, path_prefix: routingPath(prefix) ?? prefix };
  }
  const prefixMatches = (prefix, path) => prefix === "/" || path === prefix || (path.startsWith(prefix) && (path.slice(prefix.length).startsWith("/") || prefix.endsWith("/")));
  const schemeMatches = (scheme, tls) => scheme === "any" || (scheme === "http" && !tls) || (scheme === "https" && tls);
  function joinPaths(base, suffix) {
    if (!suffix || suffix === "/") return base || "/";
    const root = base || "/";
    return root === "/" ? `/${suffix.replace(/^\/+/, "")}` : `${root.replace(/\/+$/, "")}/${suffix.replace(/^\/+/, "")}`;
  }
  function ruleLocation(rule, sampleUrl) {
    let url; try { url = new URL(sampleUrl); } catch { return ""; }
    const tls = url.protocol === "https:", requestPath = url.pathname, requestQuery = url.search.slice(1);
    const suffix = rule.path_mode === "replace" ? "" : rule.path_mode === "append" ? requestPath : (requestPath.startsWith(rule.path_prefix) ? requestPath.slice(rule.path_prefix.length) : "");
    let prefix = "", basePath = "/", staticQuery = "", fragment = "";
    if (rule.target_type === "url") {
      let target; try { target = new URL(rule.target); } catch { return ""; }
      if (!["http:", "https:"].includes(target.protocol)) return "";
      prefix = `${target.protocol}//${target.host}`; basePath = target.pathname; staticQuery = target.search.slice(1); fragment = target.hash.slice(1);
    } else if (rule.target_type === "host") {
      if (!rule.target) return "";
      const scheme = rule.target_scheme === "preserve" ? (tls ? "https" : "http") : rule.target_scheme;
      prefix = `${scheme}://${rule.target}`; basePath = "/";
    } else {
      if (!rule.target.startsWith("/")) return "";
      prefix = `${tls ? "https" : "http"}://${url.host}`; basePath = rule.target;
    }
    let location = prefix + (rule.path_mode === "replace" ? basePath : joinPaths(basePath, suffix));
    const sourceQuery = rule.query_mode === "preserve" ? requestQuery : "";
    if (staticQuery && sourceQuery) location += `?${staticQuery}&${sourceQuery}`; else if (staticQuery) location += `?${staticQuery}`; else if (sourceQuery) location += `?${sourceQuery}`;
    if (fragment) location += `#${fragment}`;
    return location;
  }
  function hostMatches(pattern, host) { pattern = pattern.toLowerCase(); host = host.toLowerCase(); return pattern === host || (pattern.startsWith("*.") && host.endsWith(pattern.slice(1)) && host.length > pattern.length - 1); }
  const sampleHost = () => { try { const hosts = readRedirectHosts(); const exact = hosts.find(host => !host.startsWith("*")); return exact || (hosts[0] ? `www${hosts[0].slice(1)}` : "example.com"); } catch { return "example.com"; } };
  const samplePath = rule => rule.match_type === "exact" ? (rule.path_prefix || "/") : `${(rule.path_prefix || "/").replace(/\/+$/, "")}/example`.replace(/^$/, "/");
  function runTester() {
    const field = $("redirect-test-url"), out = $("redirect-test-result"); if (!field || !out) return;
    const raw = field.value.trim(); out.replaceChildren(); out.className = "redirect-test-result";
    if (!raw) { out.append(text("span", "redirectTestHint", "fine")); return; }
    let url; try { url = new URL(raw.startsWith("/") ? `http://${sampleHost()}${raw}` : (/^[a-z][a-z0-9+.-]*:\/\//i.test(raw) ? raw : `http://${raw}`)); } catch { out.append(text("span", "redirectTestInvalid", "rt-no")); return; }
    if (!["http:", "https:"].includes(url.protocol)) { out.append(text("span", "redirectTestInvalid", "rt-no")); return; }
    const hosts = (() => { try { return readRedirectHosts(); } catch { return []; } })();
    if (hosts.length && !hosts.some(pattern => hostMatches(pattern, url.hostname))) { out.append(el("span", `${url.hostname}: ${t("redirectTestOtherHost")}`, "rt-no")); return; }
    const path = routingPath(url.pathname); if (path === null) { out.append(text("span", "redirectTestInvalid", "rt-no")); return; }
    const tls = url.protocol === "https:";
    const candidates = ruleBoxes().map((box, index) => ({ index, rule: normalizeRule(readRule(box)) })).filter(item => item.rule.enabled);
    candidates.sort((a, b) => b.rule.path_prefix.length - a.rule.path_prefix.length || (a.rule.match_type === b.rule.match_type ? 0 : a.rule.match_type === "exact" ? -1 : 1));
    const winner = candidates.find(item => schemeMatches(item.rule.source_scheme, tls) && (item.rule.match_type === "exact" ? path === item.rule.path_prefix : prefixMatches(item.rule.path_prefix, path)));
    if (!winner) { out.append(text("span", "redirectTestNoRule", "rt-no")); return; }
    const location = ruleLocation(winner.rule, url.href);
    out.classList.add("is-match");
    out.append(el("strong", `${t("redirectRule")} ${winner.index + 1} · ${winner.rule.id}`), el("span", ` → ${winner.rule.status_code} `), el("code", location || "—"), el("span", ` · ${winner.rule.cache_seconds > 0 ? `max-age=${winner.rule.cache_seconds}` : "no-store"}`, "fine"));
  }

  function changed() { dirty = true; }
  async function allowDiscard() { return !dirty || await appConfirm(t("redirectUnsaved"), { danger: true, confirmLabel: t("discardAction") }); }
  function listenerChoices(selected = []) {
    const holder = $("redirect-listeners"); holder.replaceChildren();
    const control = window.rustProxyIntegrations.bindings(holder, selected, !editing); readRedirectBindings = control.read;
    const h2 = $("redirect-http2"), h3 = $("redirect-http3");
    control.onChange(() => {
      const capabilities = control.capabilities();
      h2.disabled = !capabilities.http2; h3.disabled = !capabilities.http3;
      if (!capabilities.http2) h2.checked = false;
      if (!capabilities.http3) h3.checked = false;
    });
  }
  function certificateChoices(selected) {
    const select = $("redirect-certificate"); select.replaceChildren(option("", "vhCertificateDefault"));
    for (const cert of envelope?.config.tls?.certificates || []) { const node = el("option", cert.id); node.value = cert.id; select.append(node); }
    select.value = selected || "";
  }
  function syncSummary() {
    const hosts = (() => { try { return readRedirectHosts(); } catch { return []; } })();
    $("redirect-summary").textContent = [value("redirect-id") || t("redirectNewLabel"), hosts.join(", ")].filter(Boolean).join(" · ");
  }
  function load(item = defaults()) {
    editing = item.id || null; revision = envelope?.revision ?? null; dirty = false;
    $("redirect-editing").textContent = editing ? editing : t("redirectNewLabel");
    $("redirect-id").value = item.id || ""; $("redirect-id").disabled = Boolean(editing);
    $("redirect-name").value = item.name || "";
    window.rustProxyAutoId.attach($("redirect-id"), { elements: [$("redirect-name")], taken: () => (envelope?.config.redirects || []).map(value => value.id) });
    const hostHolder = $("redirect-hosts-editor"); hostHolder.replaceChildren(); readRedirectHosts = window.rustProxyIntegrations.hostnames(hostHolder, item.frontend?.hosts || [], { labelKey: "redirectHosts", helpKey: "vhHostsHelp", requiredKey: "redirectHostsRequired", onChange: () => { changed(); redirectAutoCertificate?.refresh(); syncSummary(); ruleBoxes().forEach(syncRule); } });
    $("redirect-enabled").checked = item.enabled !== false; syncEnabledControl(); $("redirect-http2").checked = item.http2_enabled !== false; $("redirect-http3").checked = item.http3_enabled !== false;
    listenerChoices(item.frontend?.listener_ids || []); certificateChoices(item.certificate_id);
    redirectAutoCertificate = window.rustProxyAutoCertificate.attach($("redirect-certificate"), { auto: !editing, hosts: () => { try { return readRedirectHosts(); } catch { return []; } }, certificates: () => envelope?.config.tls?.certificates || [] }); redirectAutoCertificate.refresh();
    rules.replaceChildren(); showTemplates(false); buildTemplates();
    const values = item.rules?.length ? item.rules : defaults().rules;
    for (const rule of values) addRule(rule, false);
    if (!editing && ruleBoxes().length === 1) ruleBoxes()[0].open = true;
    renumber(); $("redirect-test-url").value = ""; runTester(); syncSummary();
    activateTab("details"); dialog.showModal();
  }
  function suspendDraft() {
    const state = {
      editing, revision, label: $("redirect-editing").textContent, tab: activeTab(), controls: window.rustProxyDrafts.captureControls(form),
      hosts: window.rustProxyDrafts.takeChildren($("redirect-hosts-editor")), listeners: window.rustProxyDrafts.takeChildren($("redirect-listeners")), rules: window.rustProxyDrafts.takeChildren(rules),
      readRedirectBindings, readRedirectHosts
    };
    const title = value("redirect-id") || editing || t("draftUntitled"); editing = null; revision = null; dirty = false; dialog.close(); return { title, state };
  }
  function restoreDraft(state) {
    window.rustProxyDrafts.restoreChildren($("redirect-hosts-editor"), state.hosts); window.rustProxyDrafts.restoreChildren($("redirect-listeners"), state.listeners); window.rustProxyDrafts.restoreChildren(rules, state.rules);
    readRedirectBindings = state.readRedirectBindings; readRedirectHosts = state.readRedirectHosts; editing = state.editing; revision = state.revision; dirty = true; $("redirect-editing").textContent = state.label;
    window.rustProxyDrafts.restoreControls(form, state.controls); syncEnabledControl(); buildTemplates(); renumber(); syncSummary(); activateTab(state.tab || "details"); if (!dialog.open) dialog.showModal();
  }
  function closeEditor() { if (dirty) return window.rustProxyDrafts.dock("redirect"); if (dialog.open) dialog.close(); return true; }

  function collect() {
    const id = value("redirect-id"), name = value("redirect-name") || id, hosts = readRedirectHosts();
    const listener_ids = readRedirectBindings();
    if (!hosts.length) throw new Error(t("redirectHostsRequired")); if (!listener_ids.length) throw new Error(t("redirectListenersRequired"));
    const values = ruleBoxes().map(readRule); if (!values.length) throw new Error(t("redirectRulesRequired"));
    return { id, name, enabled: yes("redirect-enabled"), http2_enabled: yes("redirect-http2"), http3_enabled: yes("redirect-http3"), frontend: { hosts, listener_ids }, certificate_id: value("redirect-certificate") || null, rules: values };
  }

  // ---- List --------------------------------------------------------------
  function listenerLabel(id) {
    const endpoint = (envelope?.config.listeners?.endpoints || []).find(item => item.id === id);
    if (!endpoint) return id;
    const address = endpoint.binding?.address || "";
    return `${endpoint.binding?.tls ? "HTTPS" : "HTTP"} ${address.replace(/^0\.0\.0\.0|^\[::\]/, "")}`.trim();
  }
  function ruleTable(item) {
    const table = el("div", undefined, "redirect-rule-table");
    const ordered = item.rules || [];
    for (const [index, rule] of ordered.slice(0, 8).entries()) {
      const row = el("div", undefined, `redirect-rule-line${rule.enabled === false ? " is-disabled" : ""}`);
      const state = el("span", undefined, `loc-state${rule.enabled === false ? " is-off" : ""}`); state.setAttribute("role", "img"); state.setAttribute("aria-label", t(rule.enabled === false ? "vhDisabled" : "enabled"));
      row.append(el("span", String(index + 1), "loc-order"), state, el("span", t(rule.match_type === "exact" ? "redirectMatchExact" : "redirectMatchPrefix").toLowerCase(), "loc-match"), el("span", rule.path_prefix || "/", "loc-path"), el("span", String(rule.status_code), "redirect-rule-status"), el("span", describeTarget(rule), "redirect-rule-target"), el("span", ruleChips(rule).join(" · ") || "", "fine"));
      table.append(row);
    }
    if (ordered.length > 8) table.append(el("div", `+${ordered.length - 8}`, "redirect-rule-line redirect-rule-more"));
    return table;
  }
  async function toggleEnabled(item) {
    if (busy) return;
    if (item.enabled !== false && !(await appConfirm(t("redirectDisableConfirm"), { danger: true, confirmLabel: t("redirectDisable") }))) return;
    const next = structuredClone(envelope.config.redirects || []), index = next.findIndex(value => value.id === item.id); if (index < 0) return;
    next[index].enabled = item.enabled === false;
    if (await saveSection("redirects", next)) render();
  }
  function render() {
    if (!envelope) return; const query = ($("redirect-search").value || "").trim().toLowerCase();
    const entries = (envelope.config.redirects || []).filter(item => !query || [item.id, item.name, ...(item.frontend?.hosts || []), ...(item.rules || []).map(rule => rule.target)].join(" ").toLowerCase().includes(query));
    const sortValue = item => ({
      id: String(item.id || "").toLowerCase(),
      name: String(item.name || item.id || "").toLowerCase(),
      hostname: String(item.frontend?.hosts?.[0] || "").toLowerCase(),
      status: item.enabled === false ? 1 : 0,
      target: (item.rules || []).filter(rule => rule.enabled !== false).map(rule => rule.target || "").join(" ").toLowerCase(),
      rules: Number(item.rules?.length || 0),
      listeners: (item.frontend?.listener_ids || []).join(" ").toLowerCase(),
      certificate: String(item.certificate_id || "").toLowerCase(),
    }[listPrefs.sort]);
    entries.sort((left, right) => { const a = sortValue(left), b = sortValue(right); const result = typeof a === "number" && typeof b === "number" ? a - b : compareText(a, b); return listPrefs.descending ? -result : result; });
    list.replaceChildren(...entries.map(item => {
      const card = el("article", undefined, "vhost-card redirect-card"); card.dataset.redirectCard = item.id;
      const head = el("div", undefined, "vhost-card-head"), identity = el("div", undefined, "vhost-card-identity"), title = el("div", undefined, "vhost-title-line");
      const ruleCount = (item.rules || []).length, enabledRules = (item.rules || []).filter(rule => rule.enabled !== false).length;
      title.append(el("strong", item.name || item.id, "entity-title"), el("span", t(item.enabled === false ? "redirectStateOff" : "redirectStateOn"), item.enabled === false ? "pill" : "pill live"), el("span", `${ruleCount} ${t(pluralKey("redirectRule", ruleCount))}`, "pill warn"));
      identity.append(title, el("div", `${item.id} · ${(item.frontend?.hosts || []).join(", ") || "-"}`, "vhost-hosts")); head.append(identity);
      const actions = el("div", undefined, "entity-actions");
      const toggle = action(t(item.enabled === false ? "redirectEnable" : "redirectDisable"), () => toggleEnabled(item)); if (item.enabled !== false) toggle.classList.add("danger-quiet");
      actions.append(toggle, action(t("edit"), () => { window.rustProxyDrafts.prepare(); load(structuredClone(item)); }), action(t("copyEntry"), () => { window.rustProxyDrafts.prepare(); const copy = structuredClone(item); copy.id = ""; copy.name = ""; copy.frontend = { ...(copy.frontend || {}), hosts: [] }; copy.certificate_id = null; load(copy); }), action(t("remove"), async () => { if (busy || !(await appConfirm(t("confirmDelete"), { danger: true }))) return; const next = (envelope.config.redirects || []).filter(value => value.id !== item.id); if (await saveSection("redirects", next)) { if (editing === item.id) dialog.close(); render(); } })); head.append(actions); card.append(head);
      const details = el("div", undefined, "vhost-detail-strip");
      const protocols = ["HTTP/1.1", item.http2_enabled !== false ? "HTTP/2" : "", item.http3_enabled !== false ? "HTTP/3" : ""].filter(Boolean).join(" · ");
      for (const [key, shown] of [["redirectListeners", (item.frontend?.listener_ids || []).map(listenerLabel).join(" · ") || "-"], ["vhCertificate", item.certificate_id || t("vhCertificateDefault")], ["vhProtocols", protocols], ["redirectRules", `${enabledRules} ${t("redirectRulesEnabled")} · ${ruleCount - enabledRules} ${t("redirectRulesDisabled")}`]]) { const cell = el("div", undefined, "vhost-detail"); cell.append(el("span", t(key), "small-label"), el("b", shown)); details.append(cell); }
      card.append(details, ruleTable(item)); return card;
    }));
    if (!entries.length) list.append(el("p", t(query ? "redirectSearchEmpty" : "redirectEmpty"), "fine"));
  }
  form.addEventListener("input", changed); form.addEventListener("change", changed);
  form.addEventListener("submit", async event => {
    event.preventDefault(); if (!envelope || busy) return; const invalid = [...form.elements].find(input => input.willValidate && !input.checkValidity());
    if (invalid) { const group = invalid.closest(".vh-group[data-tab]"); if (group) activateTab(group.dataset.tab); const row = invalid.closest("details"); if (row) row.open = true; invalid.reportValidity(); return; }
    if (revision !== envelope.revision) { toast(t("stale"), true); return; }
    try { const item = collect(), next = structuredClone(envelope.config.redirects || []); if (!editing && next.some(value => value.id === item.id)) throw new Error(t("redirectDuplicate")); const index = next.findIndex(value => value.id === editing); if (index < 0) next.push(item); else next[index] = item; if (await saveSection("redirects", next)) { dirty = false; editing = item.id; dialog.close(); render(); } } catch (error) { toast(error.message, true); }
  });
  for (const tab of $("redirect-tabs").querySelectorAll("button[data-tab]")) tab.addEventListener("click", () => activateTab(tab.dataset.tab));
  $("redirect-id").addEventListener("input", syncSummary);
  $("redirect-new").addEventListener("click", () => { window.rustProxyDrafts.prepare(); load(); }); $("redirect-search").addEventListener("input", render); $("redirect-sort")?.addEventListener("change", event => { listPrefs.sort = event.target.value; void saveListPrefs(); render(); }); $("redirect-sort-direction")?.addEventListener("click", () => { listPrefs.descending = !listPrefs.descending; syncSortDirection(); void saveListPrefs(); render(); });
  $("redirect-rule-add").addEventListener("click", () => showTemplates($("redirect-rule-templates").hidden));
  const menu = $("redirect-rule-menu");
  menu.addEventListener("keydown", event => { if (event.key === "Escape" && !$("redirect-rule-templates").hidden) { event.preventDefault(); event.stopPropagation(); showTemplates(false); $("redirect-rule-add").focus(); } });
  menu.addEventListener("focusout", event => { if (!menu.contains(event.relatedTarget)) showTemplates(false); });
  $("redirect-test-url").addEventListener("input", runTester);
  $("redirect-close").addEventListener("click", closeEditor); $("redirect-reset").addEventListener("click", async () => { if (await allowDiscard()) load(editing ? structuredClone((envelope?.config.redirects || []).find(item => item.id === editing) || defaults()) : defaults()); });
  dialog.addEventListener("cancel", event => { event.preventDefault(); closeEditor(); });
  window.rustProxyDrafts.register("redirect", { labelKey: "redirects", isOpen: () => dialog.open, isDirty: () => dirty, suspend: suspendDraft, restore: restoreDraft, close: () => { dirty = false; if (dialog.open) dialog.close(); } });
  window.rustProxyRedirects = { render, applyPreferences, test: { routingPath, normalizeRule, ruleLocation, prefixMatches }, reset() { dialog.close(); editing = null; revision = null; dirty = false; listPrefs = { sort: "id", descending: false }; list.replaceChildren(); rules.replaceChildren(); $("redirect-search").value = ""; if ($("redirect-sort")) $("redirect-sort").value = listPrefs.sort; syncSortDirection(); } };
  if (envelope) render();
})();
