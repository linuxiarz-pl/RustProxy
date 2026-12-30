"use strict";
(() => {
  const buttons = [...document.querySelectorAll("[data-settings-tab]")];
  const search = $("settings-search"), searchStatus = $("settings-search-status");
  const legacyTab = (typeof location !== "undefined" && location.pathname === "/configuration") ? "manual-config" : "appearance";
  let rememberedTab = null;
  try { rememberedTab = localStorage.getItem("rp-settings-last-tab"); } catch { }
  const defaultTab = legacyTab === "manual-config" ? legacyTab : (rememberedTab || "appearance");
  const requestedTab = typeof location !== "undefined" && location.pathname === "/logging"
    ? "logging"
    : (typeof location !== "undefined" && location.pathname === "/settings" ? new URLSearchParams(location.search).get("tab") : null);
  const tabAliases = { http2: "connections", headers: "policies", response: "policies", policy: "policies" };
  function pinnedAdminHostname(value) {
    try {
      const url = new URL(value);
      return url.protocol === "https:" ? url.hostname.toLowerCase().replace(/\.$/, "") : "";
    } catch { return ""; }
  }
  function additionalAdminHosts(hosts, origin) {
    const pinned = pinnedAdminHostname(origin);
    return hosts.map(host => host.trim()).filter(host =>
      host && (!pinned || host.replace(/\.$/, "").toLowerCase() !== pinned));
  }
  const normalizedRequestedTab = tabAliases[requestedTab] || requestedTab;
  const validTab = tab => buttons.some(button => button.dataset.settingsTab === tab);
  let active = validTab(normalizedRequestedTab) ? normalizedRequestedTab : (validTab(defaultTab) ? defaultTab : "appearance");
  function applySettingsSearch() {
    const query = String(search?.value || "").trim().toLocaleLowerCase();
    const matches = [];
    for (const button of buttons) {
      const page = document.querySelector(`[data-settings-page="${CSS.escape(button.dataset.settingsTab)}"]`);
      const haystack = `${button.textContent || ""} ${page?.textContent || ""}`.toLocaleLowerCase();
      const match = !query || haystack.includes(query); button.hidden = !match; if (match) matches.push(button);
    }
    for (const caption of document.querySelectorAll("#settings-tabs .settings-nav-group")) {
      let node = caption.nextElementSibling, visible = false;
      while (node && !node.classList.contains("settings-nav-group")) { if (!node.hidden) visible = true; node = node.nextElementSibling; }
      caption.hidden = !visible;
    }
    if (searchStatus) searchStatus.textContent = query ? `${t("settingsSearchResults")}: ${matches.length}` : "";
    if (query && !matches.some(button => button.dataset.settingsTab === active) && matches[0]) select(matches[0].dataset.settingsTab, false, false);
  }
  function syncLocation() {
    if (typeof location === "undefined" || !["/settings", "/configuration", "/logging"].includes(location.pathname) || !["http:", "https:"].includes(location.protocol)) return;
    const url = new URL(location.href); const alreadyCanonical = url.pathname === "/settings" && url.searchParams.get("tab") === active; if (alreadyCanonical) return;
    url.pathname = "/settings"; url.search = ""; url.searchParams.set("tab", active);
    history.replaceState({ ...(history.state || {}), panel: "settings", settingsTab: active }, "", `${url.pathname}${url.search}${url.hash}`);
  }
  function select(name, focus = false, persist = true) {
    const target = buttons.find(button => button.dataset.settingsTab === name); if (!target) return;
    if (target.hidden && search?.value) { search.value = ""; applySettingsSearch(); }
    active = name;
    if (persist) { rememberedTab = name; try { localStorage.setItem("rp-settings-last-tab", name); } catch { } }
    if (typeof window !== "undefined") {
      window.rustProxyRefresh?.setSettingsTab(name);
      if (authenticated && name === "security") void window.rustProxyApiTokens?.refresh?.();
      if (authenticated && name === "prometheus") void window.rustProxyPrometheusToken?.refresh?.();
      if (authenticated && name === "certificate-api") void window.rustProxyCertificateApi?.load?.();
      if (name !== "prometheus") window.rustProxyPrometheusToken?.hideSecret?.();
      if (name !== "security") window.rustProxyApiTokens?.hideSecret?.();
    }
    for (const b of buttons) { const chosen = b.dataset.settingsTab === name; b.setAttribute("aria-selected", String(chosen)); b.tabIndex = chosen ? 0 : -1; if (chosen && focus) b.focus(); }
    document.querySelectorAll("[data-settings-page]").forEach(p => p.hidden = p.dataset.settingsPage !== name);
    if (persist) syncLocation();
  }
  for (const b of buttons) {
    b.addEventListener("click", () => select(b.dataset.settingsTab)); b.addEventListener("keydown", event => {
      const visible = buttons.filter(button => !button.hidden), index = visible.indexOf(b); let next;
      if (event.key === "ArrowRight" || event.key === "ArrowDown") next = (index + 1) % visible.length; else if (event.key === "ArrowLeft" || event.key === "ArrowUp") next = (index + visible.length - 1) % visible.length; else if (event.key === "Home") next = 0; else if (event.key === "End") next = visible.length - 1; else return;
      if (!visible.length) return; event.preventDefault(); select(visible[next].dataset.settingsTab, true);
    });
  }
  search?.addEventListener("input", applySettingsSearch);
  function scrollToApiTokens() {
    if (active !== "security" || typeof location === "undefined" || location.hash !== "#api-tokens-card") return;
    const target = $("api-tokens-card");
    if (target) { target.scrollIntoView({ block: "start" }); target.focus({ preventScroll: true }); }
  }
  const policyTabs = [...document.querySelectorAll("[data-policy-settings-tab]")].filter(button => typeof button.addEventListener === "function" && typeof button.setAttribute === "function");
  function selectPolicyTab(name, focus = false) {
    if (!policyTabs.some(button => button.dataset.policySettingsTab === name)) return;
    for (const button of policyTabs) {
      const chosen = button.dataset.policySettingsTab === name;
      button.setAttribute("aria-selected", String(chosen)); button.tabIndex = chosen ? 0 : -1;
      if (chosen && focus) button.focus();
    }
    document.querySelectorAll("[data-policy-settings-page]").forEach(page => page.hidden = page.dataset.policySettingsPage !== name);
  }
  for (const button of policyTabs) {
    button.addEventListener("click", () => selectPolicyTab(button.dataset.policySettingsTab));
    button.addEventListener("keydown", event => {
      const index = policyTabs.indexOf(button); let next;
      if (event.key === "ArrowRight" || event.key === "ArrowDown") next = (index + 1) % policyTabs.length;
      else if (event.key === "ArrowLeft" || event.key === "ArrowUp") next = (index + policyTabs.length - 1) % policyTabs.length;
      else if (event.key === "Home") next = 0; else if (event.key === "End") next = policyTabs.length - 1; else return;
      event.preventDefault(); selectPolicyTab(policyTabs[next].dataset.policySettingsTab, true);
    });
  }
  selectPolicyTab(["headers", "policy", "response", "security-headers", "block-allow"].includes(requestedTab) ? requestedTab : "block-allow");
  const cacheTabs = [...document.querySelectorAll("[data-cache-settings-tab]")];
  function selectCacheTab(name, focus = false) {
    if (!cacheTabs.some(button => button.dataset.cacheSettingsTab === name)) return;
    for (const button of cacheTabs) { const chosen = button.dataset.cacheSettingsTab === name; button.setAttribute("aria-selected", String(chosen)); button.tabIndex = chosen ? 0 : -1; if (chosen && focus) button.focus(); }
    document.querySelectorAll("[data-cache-settings-page]").forEach(page => page.hidden = page.dataset.cacheSettingsPage !== name);
  }
  for (const button of cacheTabs) {
    button.addEventListener("click", () => selectCacheTab(button.dataset.cacheSettingsTab));
    button.addEventListener("keydown", event => { const index = cacheTabs.indexOf(button); let next; if (event.key === "ArrowRight" || event.key === "ArrowDown") next = (index + 1) % cacheTabs.length; else if (event.key === "ArrowLeft" || event.key === "ArrowUp") next = (index + cacheTabs.length - 1) % cacheTabs.length; else if (event.key === "Home") next = 0; else if (event.key === "End") next = cacheTabs.length - 1; else return; event.preventDefault(); selectCacheTab(cacheTabs[next].dataset.cacheSettingsTab, true); });
  }
  selectCacheTab("general");
  const FLOW_ICONS = {
    client: '<rect x="3" y="4" width="18" height="13" rx="1"/><path d="M3 8h18M8 21h8"/>',
    rules: '<path d="M4 6h16M7 12h10M10 18h4"/>',
    hot: '<rect x="6" y="6" width="12" height="12"/><path d="M9 2v4M15 2v4M9 18v4M15 18v4M2 9h4M2 15h4M18 9h4M18 15h4"/>',
    cold: '<ellipse cx="12" cy="6" rx="8" ry="3"/><path d="M4 6v12c0 1.7 3.6 3 8 3s8-1.3 8-3V6"/>',
    backend: '<rect x="4" y="3" width="16" height="7"/><rect x="4" y="14" width="16" height="7"/><path d="M8 6.5h1M8 17.5h1"/>',
    unpack: '<path d="M12 3v13M6 10l6 6 6-6M5 21h14"/>',
    transform: '<path d="M4 7h16M4 12h10M4 17h6M16 14l4 3-4 3"/>',
    cache: '<rect x="5" y="5" width="14" height="14"/><path d="M9 9h6v6H9z"/>',
    pack: '<path d="M12 21V8M6 14l6-6 6 6M5 3h14"/>'
  };
  const flowIcon = name => { const node = document.createElementNS("http://www.w3.org/2000/svg", "svg"); node.setAttribute("viewBox", "0 0 24 24"); node.setAttribute("aria-hidden", "true"); node.classList.add("settings-flow-icon"); node.innerHTML = FLOW_ICONS[name] || ""; return node; };
  const flowText = (tag, key, cls) => { const node = el(tag, t(key), cls); node.dataset.i18n = key; return node; };
  function renderFlow(container, nodes, onSelect) {
    if (!container) return;
    const row = el("div", undefined, "settings-flow-row"); row.style.setProperty("--flow-steps", String(nodes.length));
    nodes.forEach(node => {
      const step = el(node.tab ? "button" : "div", undefined, `settings-flow-step${node.state ? ` is-${node.state}` : ""}`);
      if (node.tab) { step.type = "button"; step.addEventListener("click", () => onSelect(node.tab)); step.title = t("settingsFlowOpenTab"); }
      step.append(flowIcon(node.icon), el("b", t(node.titleKey)));
      for (const line of node.lines || []) step.append(el("small", line));
      if (node.badge) step.append(el("span", node.badge, `pill${node.badgeClass ? ` ${node.badgeClass}` : ""}`));
      row.append(step);
    });
    replaceChildrenIfChanged(container, row, ...(container._extra || []));
  }
  const num = id => Number($(id)?.value) || 0, on = id => $(id)?.checked === true;
  const mib = value => value >= 1024 ? `${(value / 1024).toFixed(value % 1024 ? 1 : 0)} GiB` : `${Math.round(value)} MiB`;
  function cacheRuleCount() { try { return (cacheRulesEditor ? cacheRulesEditor.read() : envelope?.config.cache?.rules || []).length; } catch { return (envelope?.config.cache?.rules || []).length; } }
  function renderCacheFlow() {
    const container = $("cache-flow"); if (!container) return;
    if (!container._extra) {
      const legend = el("div", undefined, "settings-flow-legend");
      for (const [badge, cls, key] of [["HIT", "live", "cacheFlowHit"], ["MISS", "warn", "cacheFlowMiss"], ["BYPASS", "", "cacheFlowBypass"]]) { const item = el("p", undefined, "settings-flow-legend-item"); item.append(el("span", badge, `pill ${cls}`.trim()), flowText("span", key)); legend.append(item); }
      const disabled = flowText("p", "cacheFlowDisabled", "fine settings-flow-disabled"); container._disabled = disabled;
      container._extra = [legend, disabled];
    }
    const enabled = on("cache-enabled"), prefixes = ($("cache-prefixes")?.value || "").split(/\r?\n/).map(v => v.trim()).filter(Boolean).length;
    const sie = [["cache-sie-timeout", "cacheFlowSieTimeout"], ["cache-sie-connection", "cacheFlowSieConnection"], ["cache-sie-dns", "DNS"], ["cache-sie-tls", "TLS"]].filter(([id]) => on(id)).map(([, key]) => key.startsWith("cache") ? t(key) : key);
    const statuses = ($("cache-sie-statuses")?.value || "").split(/[\s,]+/).filter(Boolean);
    renderFlow(container, [
      { icon: "client", titleKey: "cacheFlowClient", lines: [t("cacheFlowClientLine")] },
      { icon: "rules", titleKey: "cacheFlowRules", tab: "rules", state: enabled ? "on" : "", lines: [`${cacheRuleCount()} ${t("cacheFlowRulesCount")}`, on("cache-query") ? t("cacheFlowSkipQuery") : t("cacheFlowKeepQuery"), `${prefixes} ${t("cacheFlowPrefixes")}`] },
      { icon: "hot", titleKey: "cacheFlowHot", tab: "general", state: enabled ? "on" : "", lines: [`${mib(num("cache-memory"))} / ${num("cache-entries")} ${t("cacheFlowEntries")}`, `${t("cacheFlowMaxObject")} ${mib(num("cache-object") / 1024)}`, `${t("cacheFlowMaxTtl")} ${num("cache-ttl")} s`], badge: "HIT", badgeClass: "live" },
      { icon: "cold", titleKey: "cacheFlowCold", tab: "cold", state: enabled && on("cache-cold-enabled") ? "on" : "", lines: on("cache-cold-enabled") ? [`${mib(num("cache-cold-bytes"))} / ${num("cache-cold-entries")} ${t("cacheFlowEntries")}`, t("cacheFlowColdLine")] : [t("cacheFlowColdOff")] },
      { icon: "backend", titleKey: "cacheFlowBackend", tab: "resilience", lines: [t("cacheFlowMissLine"), num("cache-varnish-grace") > 0 ? `grace ${num("cache-varnish-grace")} s` : t("cacheFlowNoGrace"), sie.length || statuses.length ? `stale-if-error: ${[...sie, ...statuses].join(", ")}` : t("cacheFlowNoStale")], badge: "MISS", badgeClass: "warn" }
    ], selectCacheTab);
    container.classList.toggle("is-disabled", !enabled); container._disabled.hidden = enabled;
    renderCacheTimeline();
  }
  function renderCacheTimeline() {
    const box = $("cache-resilience-timeline"); if (!box) return;
    const steps = [["cacheTimelineStored", "cacheTimelineStoredLine", "ok"]];
    if (on("cache-proactive-enabled")) steps.push([`TTL − ${num("cache-proactive-before")} s`, `${num("cache-proactive-percent")}% ${t("cacheTimelineProactiveLine")}`, "ok"]);
    steps.push([num("cache-varnish-grace") > 0 ? `${t("cacheTimelineAfterTtl")} / grace ${num("cache-varnish-grace")} s` : t("cacheTimelineAfterTtl"), num("cache-varnish-grace") > 0 ? t("cacheTimelineGraceLine") : t("cacheTimelineNoGraceLine"), "warn"]);
    const sie = [["cache-sie-timeout", "cacheFlowSieTimeout"], ["cache-sie-connection", "cacheFlowSieConnection"], ["cache-sie-dns", "DNS"], ["cache-sie-tls", "TLS"]].filter(([id]) => on(id)).map(([, key]) => key.startsWith("cache") ? t(key) : key);
    const statuses = ($("cache-sie-statuses")?.value || "").split(/[\s,]+/).filter(Boolean);
    steps.push(["cacheTimelineBackendDown", sie.length || statuses.length ? `stale-if-error: ${[...sie, ...statuses].join(", ")}` : t("cacheFlowNoStale"), "bad"]);
    const nodes = steps.map(([title, line, tone]) => { const step = el("div", undefined, `settings-timeline-step is-${tone}`); step.append(el("b", title.startsWith("cache") ? t(title) : title), el("small", line.startsWith("cache") ? t(line) : line)); return step; });
    replaceChildrenIfChanged(box, ...nodes);
  }
  $("cache-form")?.addEventListener("input", renderCacheFlow); $("cache-form")?.addEventListener("change", renderCacheFlow);
  const TRANSFORM_EXAMPLES = {
    javascript: ["app.js", "function greet ( name ) {\n    // greeting\n    return \"Hello, \" + name ;\n}", "function greet ( name ) {\n // greeting\n return \"Hello, \" + name ;\n}"],
    css: ["site.css", ".button {\n    color : #ffffff ;\n    /* spacing */\n    margin : 0 auto ;\n}", ".button{color :#ffffff;margin :0 auto;}"],
    html: ["index.html", "<!-- header -->\n<h1>Hello</h1>", "\n<h1>Hello</h1>"],
    svg: ["logo.svg", "<svg xmlns=\"http://www.w3.org/2000/svg\">\n<!-- exported by editor -->\n<path d=\"M10 10 20 20\"/>\n</svg>", "<svg xmlns=\"http://www.w3.org/2000/svg\">\n\n<path d=\"M10 10 20 20\"/>\n</svg>"],
    json: ["data.json", "{\n    \"name\": \"RustProxy\",\n    \"tags\": [ \"proxy\" ]\n}", "{\"name\":\"RustProxy\",\"tags\":[\"proxy\"]}"]
  };
  function renderTransformFlow() {
    const container = $("transform-flow"); if (!container) return;
    const enabled = on("transform-enabled"), ops = [["javascript", "JS"], ["css", "CSS"], ["html", "HTML"], ["svg", "SVG"], ["json", "JSON"]].filter(([id]) => on(`transform-${id}`));
    if (!container._example) {
      const tabs = el("div", undefined, "settings-flow-example-tabs"); tabs.setAttribute("role", "tablist"); tabs.setAttribute("aria-label", t("transformExampleBefore"));
      for (const [id, text] of [["css", "CSS"], ["json", "JSON"], ["html", "HTML"], ["svg", "SVG"], ["javascript", "JS"]]) {
        const tab = el("button", text); tab.type = "button"; tab.dataset.example = id; tab.setAttribute("role", "tab");
        tab.addEventListener("click", () => { container._chosen = id; renderTransformFlow(); }); tabs.append(tab);
      }
      const box = el("div", undefined, "settings-flow-example"), left = el("div"), right = el("div");
      left.append(flowText("span", "transformExampleBefore", "small-label"), el("pre", "")); right.append(flowText("span", "transformExampleAfter", "small-label"), el("pre", ""));
      box.append(left, right); container._example = box; container._tabs = tabs;
      const disabled = flowText("p", "transformFlowDisabled", "fine settings-flow-disabled"); container._disabled = disabled;
      container._extra = [tabs, box, disabled];
    }
    const example = container._chosen || ["css", "json", "html", "svg", "javascript"].find(id => on(`transform-${id}`)) || "css", [file, before, after] = TRANSFORM_EXAMPLES[example];
    for (const tab of container._tabs.children) { const active = tab.dataset.example === example; tab.classList.toggle("active", active); tab.setAttribute("aria-selected", String(active)); }
    const [beforePre, afterPre] = container._example.querySelectorAll("pre"); beforePre.textContent = before; afterPre.textContent = after;
    renderFlow(container, [
      { icon: "backend", titleKey: "transformFlowBackend", lines: [file, t("transformFlowBackendLine")] },
      { icon: "unpack", titleKey: "transformFlowDecode", lines: [t("transformFlowDecodeLine")] },
      { icon: "transform", titleKey: "transformFlowTransform", state: enabled && ops.length ? "on" : "", lines: [ops.length ? ops.map(([, label]) => label).join(" / ") : t("transformFlowNoOps"), `${t("transformFlowMaxBody")} ${num("transform-max-body")} KiB`, t("transformFlowNoTransform")] },
      { icon: "cache", titleKey: "transformFlowCache", lines: [t("transformFlowCacheLine")] },
      { icon: "pack", titleKey: "transformFlowEncode", lines: [t("transformFlowEncodeLine")] },
      { icon: "client", titleKey: "cacheFlowClient", lines: [t("transformFlowClientLine")] }
    ], () => { });
    container.classList.toggle("is-disabled", !enabled); container._disabled.hidden = enabled;
  }
  $("transform-form")?.addEventListener("input", renderTransformFlow); $("transform-form")?.addEventListener("change", renderTransformFlow);
  window.rustProxySettingsFlow = { renderFlow, flowText, renderCache: renderCacheFlow, renderTransform: renderTransformFlow, num, on, mib };
  renderTransformFlow();
  function renderSecuritySummary() {
    const box = $("security-summary"); if (!box) return;
    const tokens = $("api-token-list")?.querySelectorAll(".certificate-api-credential-item") || [];
    const rw = [...tokens].filter(item => item.querySelector(".pill.warn")).length, policies = envelope?.config.host_policies?.length || 0;
    const tile = (target, value, titleKey, line, tone) => {
      const node = el("button", undefined, `security-summary-tile${tone ? ` is-${tone}` : ""}`); node.type = "button";
      node.append(el("b", value), flowText("span", titleKey), el("small", line));
      node.addEventListener("click", () => { const card = $(target); card?.scrollIntoView({ block: "start", behavior: "smooth" }); card?.focus?.({ preventScroll: true }); });
      return node;
    };
    box.replaceChildren(
      tile("security-account-card", sessionInfo?.username || "-", "securitySummaryAccount", sessionInfo ? t("expires") + formatDateTime(sessionInfo.expires_at * 1000) : "", ""),
      tile("api-tokens-card", String(tokens.length), "securitySummaryTokens", tokens.length ? `${tokens.length - rw} RO / ${rw} RW / ${t("securitySummaryTokensLine")}` : t("apiTokenEmpty"), rw ? "warn" : ""),
      tile("security-policy-card", String(policies), "securitySummaryPolicies", policies ? t("securitySummaryPoliciesLine") : t("securitySummaryNoPolicies"), "")
    );
  }
  window.rustProxySecuritySummary = renderSecuritySummary;
  for (const id of ["api-token-list", "host-policy-list"]) { const node = $(id); if (node && typeof MutationObserver !== "undefined") new MutationObserver(renderSecuritySummary).observe(node, { childList: true, characterData: true, subtree: true }); }
  renderSecuritySummary();
  function parseIp(text, collapseMapped = true) {
    let value = String(text || "").trim().replace(/^\[|\]$/g, "");
    const v4 = part => { const items = part.split("."); if (items.length !== 4 || items.some(item => !/^\d{1,3}$/.test(item) || Number(item) > 255)) return null; return items.reduce((acc, item) => (acc << 8n) | BigInt(item), 0n); };
    if (!value.includes(":")) { const n = v4(value); return n === null ? null : { v: 4, n }; }
    const zone = value.indexOf("%"); if (zone >= 0) value = value.slice(0, zone);
    let tail = [];
    const lastColon = value.lastIndexOf(":");
    if (value.slice(lastColon + 1).includes(".")) { const n = v4(value.slice(lastColon + 1)); if (n === null) return null; tail = [Number(n >> 16n), Number(n & 0xffffn)].map(x => x.toString(16)); value = value.slice(0, lastColon + 1) + tail.join(":"); }
    const halves = value.split("::"); if (halves.length > 2) return null;
    const parts = halves.map(half => half ? half.split(":") : []);
    if (parts.flat().some(item => !/^[0-9a-f]{1,4}$/i.test(item))) return null;
    const missing = 8 - parts.flat().length; if (halves.length === 1 ? missing !== 0 : missing < 1) return null;
    const groups = halves.length === 1 ? parts[0] : [...parts[0], ...Array(missing).fill("0"), ...parts[1]];
    const n = groups.reduce((acc, item) => (acc << 16n) | BigInt(parseInt(item, 16)), 0n);
    if (collapseMapped && n >> 32n === 0xffffn) return { v: 4, n: n & 0xffffffffn };
    return { v: 6, n };
  }
  function parseNetwork(text) {
    const [address, prefixText, extra] = String(text).split("/"); const ip = extra === undefined ? parseIp(address, false) : null; if (!ip) return null;
    const bits = ip.v === 4 ? 32 : 128, prefix = prefixText === undefined ? bits : Number(prefixText);
    if (!Number.isInteger(prefix) || prefix < 0 || prefix > bits || (prefixText !== undefined && !/^\d+$/.test(prefixText))) return null;
    return { ...ip, prefix, bits };
  }
  function networkContains(net, ip) {
    if (net.v !== ip.v) return false;
    const shift = BigInt(net.bits - net.prefix);
    return (net.n >> shift) === (ip.n >> shift);
  }
  function renderPolicySimulator() {
    const results = $("policy-simulator-results"), input = $("policy-simulator-ips"); if (!results || !input) return;
    const ips = (input.value || input.placeholder).split(/[\s,;]+/).map(v => v.trim()).filter(Boolean).slice(0, 8);
    let rules = [];
    try { rules = parseRules($("policy-rules").value); }
    catch (error) { results.replaceChildren(el("p", error.message, "fine acl-simulator-error")); return; }
    const fallback = $("policy-default").value === "allow" ? "allow" : "deny";
    let anyDns = false;
    const rows = ips.map(text => {
      const row = el("div", undefined, "acl-simulator-row"), ip = parseIp(text);
      row.append(el("code", text));
      if (!ip) { row.append(flowText("span", "policySimulatorInvalidIp", "fine"), el("span", "?", "pill")); return row; }
      let deny = null, allow = null, dns = false;
      for (const rule of rules) {
        const net = parseNetwork(rule.network);
        if (!net) { dns = true; continue; }
        if (networkContains(net, ip)) { if (rule.action === "deny") { deny = rule; break; } allow ||= rule; }
      }
      const matched = deny || allow, decision = matched ? matched.action : fallback;
      const reason = matched ? `${t("policySimulatorMatches")} ${matched.action} ${matched.network}` : `${t("policySimulatorNoMatch")} (${t(fallback)})`;
      anyDns ||= dns && !deny;
      row.append(el("span", reason, "fine"), el("span", decision === "allow" ? t("policySimulatorAllowed") : "403", `pill ${decision === "allow" ? "live" : "danger"}`));
      return row;
    });
    results.replaceChildren(...rows);
    if (anyDns) results.append(flowText("p", "policySimulatorDns", "fine acl-simulator-note"));
  }
  function syncPolicyDefaultCards() {
    const value = $("policy-default")?.value || "deny";
    for (const radio of document.querySelectorAll('#policy-default-cards input')) { radio.checked = radio.value === value; radio.closest(".vh-www-choice").classList.toggle("is-selected", radio.checked); }
    renderPolicySimulator();
  }
  for (const radio of document.querySelectorAll('#policy-default-cards input')) radio.addEventListener("change", () => { if (!radio.checked) return; $("policy-default").value = radio.value; $("policy-default").dispatchEvent(new Event("change", { bubbles: true })); });
  for (const id of ["policy-default", "policy-rules", "policy-simulator-ips"]) for (const type of ["input", "change"]) $(id)?.addEventListener(type, syncPolicyDefaultCards);
  $("host-policy-form")?.addEventListener("reset", () => setTimeout(syncPolicyDefaultCards));
  $("security-policy-editor")?.addEventListener("toggle", syncPolicyDefaultCards);
  window.rustProxySecurityPage = { renderSummary: renderSecuritySummary, syncPolicy: syncPolicyDefaultCards, parseIp, parseNetwork, networkContains };
  syncPolicyDefaultCards();
  renderCacheFlow();
  const cacheGuideDialog = $("cache-vcl-guide-dialog");
  let guideEditor = null;
  let guideIsLocal = false;
  function openCacheGuide(trigger) {
    if (!cacheGuideDialog) return;
    guideEditor = trigger?.closest(".cache-rules") || $("cache-rules-root")?.querySelector(".cache-rules") || null;
    guideIsLocal = guideEditor?.classList.contains("cache-rules-vhost") === true;
    const isDocker = guideIsLocal && !!guideEditor.closest(".docker-cache-editor");
    const compatible = $("cache-varnish-compatible").checked;
    const enabled = $("cache-enabled").checked;
    const ttl = Math.max(0, Number($("cache-default-ttl").value) || 0);
    const grace = Math.max(0, Number($("cache-varnish-grace").value) || 0);
    const mode = $("cache-guide-mode");
    mode.textContent = t(compatible ? "cacheGuideModeOn" : "cacheGuideModeOff");
    mode.classList.toggle("live", compatible);
    $("cache-guide-ttl").textContent = t("cacheGuideTtlStatus").replace("{seconds}", ttl);
    $("cache-guide-grace").textContent = t("cacheGuideGraceStatus").replace("{seconds}", grace);
    $("cache-guide-current-note").textContent = t(!enabled ? "cacheGuideCacheOffNote" : !compatible ? "cacheGuideRfcNote" : ttl > 0 ? "cacheGuideCompatNote" : "cacheGuideCompatZeroNote");
    $("cache-guide-context").textContent = t(isDocker ? "cacheGuideContextDocker" : guideIsLocal ? "cacheGuideContextVhost" : "cacheGuideContextGlobal");
    $("cache-guide-scope-note").textContent = t(isDocker ? "cacheGuideScopeDocker" : guideIsLocal ? "cacheGuideScopeVhost" : "cacheGuideScopeGlobal");
    if (!cacheGuideDialog.open) cacheGuideDialog.showModal();
  }
  document.addEventListener("click", event => {
    const button = event.target.closest?.(".cache-guide-trigger");
    if (!button) return;
    event.preventDefault();
    openCacheGuide(button);
  });
  $("cache-vcl-guide-close")?.addEventListener("click", () => cacheGuideDialog.close());
  cacheGuideDialog?.querySelectorAll(".cache-guide-import-example").forEach(button => button.addEventListener("click", () => {
    const source = button.closest(".cache-guide-card")?.querySelector("pre code")?.textContent?.trim();
    const importer = guideEditor?.isConnected ? guideEditor.querySelector(".cache-rules-import") : null;
    const editor = importer?.querySelector("textarea");
    if (!source || !editor) { toast(t("cacheGuideImporterUnavailable"), true); return; }
    guideEditor.dispatchEvent(new Event("cache-rules-import"));
    editor.value = [editor.value.trim(), source].filter(Boolean).join("\n\n");
    editor.dispatchEvent(new Event("input", { bubbles: true }));
    importer.hidden = false;
    cacheGuideDialog.close();
    if (!guideIsLocal) selectCacheTab("rules");
    importer.scrollIntoView({ block: "nearest", behavior: "smooth" });
    editor.focus({ preventScroll: true });
  }));
  const loggingTabs = [...document.querySelectorAll("[data-logging-settings-tab]")];
  function selectLoggingTab(name, focus = false) {
    if (!loggingTabs.some(button => button.dataset.loggingSettingsTab === name)) return;
    for (const button of loggingTabs) { const chosen = button.dataset.loggingSettingsTab === name; button.setAttribute("aria-selected", String(chosen)); button.tabIndex = chosen ? 0 : -1; if (chosen && focus) button.focus(); }
    document.querySelectorAll("[data-logging-settings-page]").forEach(page => page.hidden = page.dataset.loggingSettingsPage !== name);
    const loggingForm = $("logging-form"), errorLogForm = $("error-log-form"), backendLogForm = $("backend-log-form");
    if (loggingForm) loggingForm.hidden = name === "errors" || name === "backends";
    if (errorLogForm) errorLogForm.hidden = name !== "errors";
    if (backendLogForm) backendLogForm.hidden = name !== "backends";
  }
  for (const button of loggingTabs) {
    button.addEventListener("click", () => selectLoggingTab(button.dataset.loggingSettingsTab));
    button.addEventListener("keydown", event => { const index = loggingTabs.indexOf(button); let next; if (event.key === "ArrowRight" || event.key === "ArrowDown") next = (index + 1) % loggingTabs.length; else if (event.key === "ArrowLeft" || event.key === "ArrowUp") next = (index + loggingTabs.length - 1) % loggingTabs.length; else if (event.key === "Home") next = 0; else if (event.key === "End") next = loggingTabs.length - 1; else return; event.preventDefault(); selectLoggingTab(loggingTabs[next].dataset.loggingSettingsTab, true); });
  }
  selectLoggingTab("outputs");
  const httpTabs = [...document.querySelectorAll("[data-http-settings-tab]")];
  function selectHttpTab(name, focus = false) {
    if (!httpTabs.some(button => button.dataset.httpSettingsTab === name)) return;
    for (const button of httpTabs) { const chosen = button.dataset.httpSettingsTab === name; button.setAttribute("aria-selected", String(chosen)); button.tabIndex = chosen ? 0 : -1; if (chosen && focus) button.focus(); }
    document.querySelectorAll("[data-http-settings-page]").forEach(page => page.hidden = page.dataset.httpSettingsPage !== name);
  }
  for (const button of httpTabs) {
    button.addEventListener("click", () => selectHttpTab(button.dataset.httpSettingsTab));
    button.addEventListener("keydown", event => { const index = httpTabs.indexOf(button); let next; if (event.key === "ArrowRight" || event.key === "ArrowDown") next = (index + 1) % httpTabs.length; else if (event.key === "ArrowLeft" || event.key === "ArrowUp") next = (index + httpTabs.length - 1) % httpTabs.length; else if (event.key === "Home") next = 0; else if (event.key === "End") next = httpTabs.length - 1; else return; event.preventDefault(); selectHttpTab(httpTabs[next].dataset.httpSettingsTab, true); });
  }
  selectHttpTab("http2");
  const defaults = { enabled: false, listen: "127.0.0.1:9191", path: "/metrics", allowed_cidrs: ["127.0.0.0/8", "::1/128"], bearer_token_env: null, allow_trusted_network_without_token: false, include_system: true, include_vhosts: true, include_traffic: true, include_backends: true, include_docker_vhosts: true, include_cache_domains: true, include_streams: true, include_logging: true };
  const geoipDefaults = {
    enabled: true, format: "csv_pair",
    ipv4_url: "https://github.com/sapics/ip-location-db/releases/download/latest/user-country-ipv4.csv",
    ipv6_url: "https://github.com/sapics/ip-location-db/releases/download/latest/user-country-ipv6.csv",
    mmdb_url: "https://github.com/sapics/ip-location-db/releases/download/latest/user-country.mmdb", ipv4_checksum_url: null, ipv6_checksum_url: null, mmdb_checksum_url: null,
    max_bytes: 268435456, interval_seconds: 86400
  };
  const legacyGeoipRelease = "https://github.com/sapics/ip-location-db/releases/download/latest/";
  const legacyGeoipChecksum = "https://github.com/sapics/ip-location-db/releases/download/checksum/";
  function normalizedGeoip(raw = {}) {
    const geoip = { ...geoipDefaults, ...raw };
    if (!raw.ipv4_url && raw.release_url && raw.release_url !== legacyGeoipRelease) geoip.ipv4_url = `${raw.release_url.replace(/\/?$/, "/")}user-country-ipv4.csv`;
    if (!raw.ipv6_url && raw.release_url && raw.release_url !== legacyGeoipRelease) geoip.ipv6_url = `${raw.release_url.replace(/\/?$/, "/")}user-country-ipv6.csv`;
    if (!raw.ipv4_checksum_url && raw.checksum_url && raw.checksum_url !== legacyGeoipChecksum) geoip.ipv4_checksum_url = `${raw.checksum_url.replace(/\/?$/, "/")}user-country-ipv4.csv.sha256`;
    if (!raw.ipv6_checksum_url && raw.checksum_url && raw.checksum_url !== legacyGeoipChecksum) geoip.ipv6_checksum_url = `${raw.checksum_url.replace(/\/?$/, "/")}user-country-ipv6.csv.sha256`;
    return geoip;
  }
  function syncGeoipFormat() {
    const mmdb = $("geoip-format").value === "mmdb";
    $("geoip-csv-fields").hidden = mmdb; $("geoip-mmdb-fields").hidden = !mmdb;
    $("geoip-ipv4-url").required = !mmdb; $("geoip-ipv6-url").required = !mmdb;
    $("geoip-mmdb-url").required = mmdb && $("geoip-enabled").checked;
  }
  function example() {
    const addr = $("prom-listen").value.trim(), path = $("prom-path").value.trim(), configured = window.rustProxyPrometheusToken?.configured?.() || Boolean(envelope?.config?.prometheus?.bearer_token_env);
    $("prom-scrape-example").textContent = `scrape_configs:\n  - job_name: rustproxy\n    metrics_path: ${JSON.stringify(path)}\n    static_configs:\n      - targets: [${JSON.stringify(addr)}]${configured ? "\n    authorization:\n      credentials_file: /etc/prometheus/rustproxy.token" : ""}`;
  }
  function render() {
    if (!envelope) return; const p = { ...defaults, ...envelope.config.prometheus };
    if (!settingsDirty.has("prometheus-form")) {
      $("prom-enabled").checked = p.enabled; $("prom-listen").value = p.listen; $("prom-path").value = p.path;
      $("prom-cidrs").replaceChildren(window.rustProxyChipInput.create({ className: "prom-cidr-editor", values: p.allowed_cidrs, placeholder: "127.0.0.0/8 / 10.0.0.0/24", label: t("prometheusCidrs"), limit: 64, validate: value => window.rustProxyChipInput.validCidr(value) && (value.includes("/") ? value : value.includes(":") ? `${value}/128` : `${value}/32`), invalidMessage: t("apiTokenCidrInvalid") })); $("prom-trusted-no-token").checked = !!p.allow_trusted_network_without_token;
      for (const [id, key] of [["system", "include_system"], ["vhosts", "include_vhosts"], ["traffic", "include_traffic"], ["backends", "include_backends"], ["docker-vhosts", "include_docker_vhosts"], ["domains", "include_cache_domains"], ["streams", "include_streams"], ["logging", "include_logging"]]) $(`prom-${id}`).checked = p[key];
    }
    const status = latestStatus?.prometheus;
    $("prom-status").textContent = status?.restart_required ? t("restartPending") : status?.active?.enabled ? `${t("prometheusActive")}: ${status.active.listen}${p.path}` : t("prometheusDisabled"); example();

    const geoip = normalizedGeoip(envelope.config.geoip_updates || {});
    if (!settingsDirty.has("geoip-form")) {
      $("geoip-enabled").checked = geoip.enabled !== false; $("geoip-format").value = geoip.format || "csv_pair";
      $("geoip-ipv4-url").value = geoip.ipv4_url || ""; $("geoip-ipv6-url").value = geoip.ipv6_url || "";
      $("geoip-mmdb-url").value = geoip.mmdb_url || "";
      $("geoip-ipv4-checksum-url").value = geoip.ipv4_checksum_url || ""; $("geoip-ipv6-checksum-url").value = geoip.ipv6_checksum_url || "";
      $("geoip-mmdb-checksum-url").value = geoip.mmdb_checksum_url || "";
      $("geoip-max-mib").value = Number(geoip.max_bytes || geoipDefaults.max_bytes) / 1048576;
      $("geoip-interval-hours").value = Number(geoip.interval_seconds || geoipDefaults.interval_seconds) / 3600;
      syncGeoipFormat();
    }
    const geoStatus = latestStatus?.geoip;
    $("geoip-status").textContent = geoStatus?.loaded
      ? geoStatus.format === "mmdb" ? `${t("geoipStatusLoaded")}: ${geoStatus.source}` : `${t("geoipStatusLoaded")}: IPv4 ${fmt(geoStatus.ipv4_ranges)} / IPv6 ${fmt(geoStatus.ipv6_ranges)}`
      : geoip.enabled ? t("geoipStatusMissing") : t("geoipStatusDisabled");

    const admin = envelope.config.administration || {}, adminStatus = latestStatus?.administration;
    if (!settingsDirty.has("administration-form")) {
      $("admin-listen").value = adminStatus?.locked_listen || admin.listen || adminStatus?.desired?.listen || latestStatus?.admin_listen || "127.0.0.1:9090";
      $("admin-tls").checked = !!admin.tls;
      const current = admin.certificate_id || "", generated = document.createElement("option"); generated.value = ""; generated.textContent = t("administrationGeneratedCertificate");
      $("admin-certificate").replaceChildren(generated, ...(envelope.config.tls?.certificates || []).map(cert => { const o = document.createElement("option"); o.value = cert.id; o.textContent = cert.id; return o; })); $("admin-certificate").value = current;
      const extraHosts = additionalAdminHosts(admin.allowed_hosts || [], admin.public_origin);
      $("admin-hosts").value = extraHosts.join("\n");
      $("admin-extra-hosts-details").open = extraHosts.length > 0;
      $("admin-public-origin").value = admin.public_origin || "";
      $("admin-session-days").value = Number(admin.session_days || 30);
      for (const codec of ["zstd", "br", "gzip"]) $(`admin-compression-${codec}`).checked = admin.panel_compression?.[codec] !== false;
    }
    const listenLocked = !!adminStatus?.listen_locked;
    $("admin-listen").disabled = listenLocked; $("admin-listen-lock-note").hidden = !listenLocked;
    const syncAdminTls = () => { $("admin-certificate").disabled = !$("admin-tls").checked; }; syncAdminTls();
    $("admin-status").textContent = adminStatus?.restart_required ? t("restartPending") : adminStatus?.active?.tls ? `${t("administrationActiveHttps")}: ${adminStatus.active.listen}` : `${t("administrationActiveHttp")}: ${adminStatus?.active?.listen || latestStatus?.admin_listen || "-"}`;
    window.rustProxySystemInfo?.render(latestStatus);

    const policy = envelope.config.tls?.policy || { tls12: true, tls13: true, cipher_suites: [] };
    if (!settingsDirty.has("tls-policy-form")) {
      $("tls-policy-12").checked = policy.tls12 !== false;
      $("tls-policy-13").checked = policy.tls13 !== false;
      $("tls-policy-ciphers").value = (policy.cipher_suites || []).join("\n");
      $("tls-policy-pqc").checked = policy.post_quantum === true;
      const groups = policy.key_exchange_groups?.length ? policy.key_exchange_groups : ["secp384r1", "X25519", "secp256r1"];
      $("tls-policy-p384").checked = policy.secp384r1 !== false && groups.includes("secp384r1");
      $("tls-policy-x25519").checked = groups.includes("X25519");
      $("tls-policy-p256").checked = groups.includes("secp256r1");
      $("tls-policy-early").checked = policy.early_data === true;
    }
    const available = latestStatus?.tls?.cipher_suites || [];
    const effective = latestStatus?.tls?.effective_cipher_suites || [];
    const kxGroups = latestStatus?.tls?.key_exchange_groups || [];
    $("tls-policy-key-exchange").textContent = kxGroups.length ? `${t("tlsPqcKeyExchangeGroups")}: ${kxGroups.join(", ")}` : "";
    $("tls-policy-effective").textContent = effective.length ? `${t("tlsEffectiveCiphers")}: ${effective.join(", ")}` : "";
    $("tls-policy-available").textContent = available.length ? `${t("tlsAvailableCiphers")}: ${available.join(", ")}` : "";
    const defaultId = envelope.config.tls?.default_certificate;
    $("tls-policy-default-cert").textContent = defaultId || t("tlsDefaultCertificateFallback");
    window.rustProxyTlsConfigurator?.refresh();
    renderAlertSettings();
    window.rustProxyCertificateApi?.render();
    if (authenticated && active === "certificate-api") void window.rustProxyCertificateApi?.load?.();
  }
  $("tls-policy-change-default-cert").addEventListener("click", () => {
    setPanel("tls");
    window.rustProxyCertificates?.select("installed");
    const id = envelope?.config?.tls?.default_certificate;
    if (id) {
      const row = [...document.querySelectorAll("#certificate-list .certificate-row")].find(item => item.dataset.certificateId === id);
      if (row) { row.open = true; row.scrollIntoView({ block: "center", behavior: "smooth" }); }
    }
  });
  $("geoip-format").addEventListener("change", syncGeoipFormat); $("geoip-enabled").addEventListener("change", syncGeoipFormat);
  bindSettingsForm("geoip-form", next => {
    next.geoip_updates = {
      enabled: $("geoip-enabled").checked, format: $("geoip-format").value,
      ipv4_url: $("geoip-ipv4-url").value.trim(), ipv6_url: $("geoip-ipv6-url").value.trim(), mmdb_url: $("geoip-mmdb-url").value.trim(),
      ipv4_checksum_url: $("geoip-ipv4-checksum-url").value.trim() || null,
      ipv6_checksum_url: $("geoip-ipv6-checksum-url").value.trim() || null,
      mmdb_checksum_url: $("geoip-mmdb-checksum-url").value.trim() || null,
      max_bytes: Math.round(Number($("geoip-max-mib").value) * 1048576),
      interval_seconds: Math.round(Number($("geoip-interval-hours").value) * 3600)
    };
  }, "geoip", next => next.geoip_updates);
  $("geoip-update-now").addEventListener("click", async () => {
    if (settingsDirty.has("geoip-form")) { toast(t("geoipUpdateSaveFirst"), true); return; }
    const button = $("geoip-update-now"); button.disabled = true;
    $("geoip-status").textContent = t("geoipUpdateWorking");
    try {
      const result = await api("/api/config/geoip/update", { method: "POST" });
      if (result.database) latestStatus = { ...(latestStatus || {}), geoip: result.database };
      render();
      toast(t(result.outcome === "updated" ? "geoipUpdateUpdated" : result.outcome === "busy" ? "geoipUpdateBusy" : "geoipUpdateCurrent"));
    } catch (error) { toast(error.message, true); render(); }
    finally { button.disabled = false; }
  });
  bindSettingsForm("prometheus-form", next => {
    next.prometheus = {
      enabled: $("prom-enabled").checked, listen: $("prom-listen").value.trim(), path: $("prom-path").value.trim(), allowed_cidrs: $("prom-cidrs").firstElementChild?.read?.() || [], bearer_token_env: envelope?.config?.prometheus?.bearer_token_env || null, allow_trusted_network_without_token: $("prom-trusted-no-token").checked,
      include_system: $("prom-system").checked, include_vhosts: $("prom-vhosts").checked, include_traffic: $("prom-traffic").checked, include_backends: $("prom-backends").checked, include_docker_vhosts: $("prom-docker-vhosts").checked, include_cache_domains: $("prom-domains").checked, include_streams: $("prom-streams").checked, include_logging: $("prom-logging").checked
    };
  }, "prometheus");
  bindSettingsForm("administration-form", next => {
    const locked = !!latestStatus?.administration?.listen_locked;
    next.administration = { listen: locked ? null : $("admin-listen").value.trim(), tls: $("admin-tls").checked, certificate_id: $("admin-tls").checked ? ($("admin-certificate").value || null) : null, allowed_hosts: additionalAdminHosts($("admin-hosts").value.split(/[\n,]+/), $("admin-public-origin").value.trim()), public_origin: $("admin-public-origin").value.trim() || null, session_days: Number($("admin-session-days").value), panel_compression: Object.fromEntries(["zstd", "br", "gzip"].map(codec => [codec, $(`admin-compression-${codec}`).checked])) };
  }, "administration");
  const ALERT_DEFAULTS = { enabled: true, notifications: true, certificate_expiry: true, certificate_warning_days: 14, certificate_error_days: 3, certificate_renewal: true, acme_runtime: true, file_descriptors: true, file_descriptors_warning_percent: 80, file_descriptors_error_percent: 95, geoip: true, prometheus: true, update: true };
  const ALERT_CHECKS = { "alerts-enabled": "enabled", "alerts-notifications": "notifications", "alerts-certificate-expiry": "certificate_expiry", "alerts-certificate-renewal": "certificate_renewal", "alerts-acme-runtime": "acme_runtime", "alerts-file-descriptors": "file_descriptors", "alerts-geoip": "geoip", "alerts-prometheus": "prometheus", "alerts-update": "update" };
  const ALERT_NUMBERS = { "alerts-certificate-warning": "certificate_warning_days", "alerts-certificate-error": "certificate_error_days", "alerts-fd-warning": "file_descriptors_warning_percent", "alerts-fd-error": "file_descriptors_error_percent" };
  function syncAlertSettings() {
    const on = $("alerts-enabled").checked;
    for (const id of [...Object.keys(ALERT_CHECKS), ...Object.keys(ALERT_NUMBERS)]) if (id !== "alerts-enabled") $(id).disabled = !on;
    $("alerts-certificate-warning").disabled = !on || !$("alerts-certificate-expiry").checked;
    $("alerts-certificate-error").disabled = !on || !$("alerts-certificate-expiry").checked;
    $("alerts-fd-warning").disabled = !on || !$("alerts-file-descriptors").checked;
    $("alerts-fd-error").disabled = !on || !$("alerts-file-descriptors").checked;
    for (const group of document.querySelectorAll("#alerts-form .alerts-settings-group")) group.classList.toggle("is-off", !on);
  }
  function renderAlertSettings() {
    if (!$("alerts-form")) return;
    const value = { ...ALERT_DEFAULTS, ...(envelope?.config?.alerts || {}) };
    if (!settingsDirty.has("alerts-form")) {
      for (const [id, key] of Object.entries(ALERT_CHECKS)) $(id).checked = value[key] !== false;
      for (const [id, key] of Object.entries(ALERT_NUMBERS)) $(id).value = value[key];
    }
    syncAlertSettings();
    const active = Array.isArray(latestStatus?.alerts) ? latestStatus.alerts : null;
    $("alerts-active").textContent = active === null ? "" : active.length ? t("alertsTitle").replace("{count}", active.length) + ": " + active.map(alert => window.rustProxyAlerts?.text?.(alert) || alert.kind).join(" / ") : t("appHealthAlertsNone");
  }
  $("alerts-form").addEventListener("change", syncAlertSettings);
  bindSettingsForm("alerts-form", next => {
    const value = {};
    for (const [id, key] of Object.entries(ALERT_CHECKS)) value[key] = $(id).checked;
    for (const [id, key] of Object.entries(ALERT_NUMBERS)) { const number = Number($(id).value); if (!Number.isInteger(number)) throw fieldError($(id), t("alertSettingsNumberInvalid")); value[key] = number; }
    if (value.certificate_error_days >= value.certificate_warning_days) throw fieldError($("alerts-certificate-error"), t("alertSettingsCertificateOrder"));
    if (value.file_descriptors_error_percent <= value.file_descriptors_warning_percent) throw fieldError($("alerts-fd-error"), t("alertSettingsPercentOrder"));
    next.alerts = value;
  }, "alerts");
  bindSettingsForm("tls-policy-form", next => {
    if (!$("tls-policy-12").checked && !$("tls-policy-13").checked) throw fieldError($("tls-policy-12"), t("tlsPolicyVersionRequired"));
    if ($("tls-policy-pqc").checked && !$("tls-policy-13").checked) throw fieldError($("tls-policy-13"), t("tlsPqcTls13Required"));
    const chosenSuites = $("tls-policy-ciphers").value.split(/[\n,]+/).map(v => v.trim()).filter(Boolean);
    if (chosenSuites.length && $("tls-policy-13").checked && !chosenSuites.some(name => name.startsWith("TLS13_"))) throw fieldError($("tls-policy-13"), t("tlsSuitesTls13Required"));
    if (chosenSuites.length && $("tls-policy-12").checked && !chosenSuites.some(name => !name.startsWith("TLS13_"))) throw fieldError($("tls-policy-12"), t("tlsSuitesTls12Required"));
    if ($("tls-policy-early").checked && !$("tls-policy-13").checked) throw fieldError($("tls-policy-13"), t("tlsEarlyTls13Required"));
    const groups = [["tls-policy-p384", "secp384r1"], ["tls-policy-x25519", "X25519"], ["tls-policy-p256", "secp256r1"]]
      .filter(([id]) => $(id).checked).map(([, group]) => group);
    if (!groups.length) throw fieldError($("tls-policy-p384"), t("tlsKxOneRequired"));
    next.tls ||= {}; next.tls.policy = {
      tls12: $("tls-policy-12").checked, tls13: $("tls-policy-13").checked,
      cipher_suites: chosenSuites, post_quantum: $("tls-policy-pqc").checked,
      secp384r1: $("tls-policy-p384").checked, key_exchange_groups: groups.length === 3 ? [] : groups,
      early_data: $("tls-policy-early").checked
    };
  }, "tls");
  $("admin-tls").addEventListener("change", () => { $("admin-certificate").disabled = !$("admin-tls").checked; });
  $("prometheus-form").addEventListener("input", example);
  $("prom-preview").addEventListener("click", async () => {
    const epoch = authEpoch, button = $("prom-preview"); button.disabled = true;
    try {
      const response = await fetch("/api/metrics", { credentials: "same-origin", headers: { "Accept": "text/plain" } }); if (!response.ok) throw new Error(`${t("prometheusPreviewFailed")} (${response.status})`);
      const text = await response.text(); if (epoch !== authEpoch || !authenticated) return; $("prom-preview-output").textContent = text.slice(0, 262144); $("prom-preview-output").hidden = false;
    } catch (error) { if (epoch === authEpoch) toast(error.message, true); } finally { button.disabled = false; }
  });
  const HELP_CLAMP_LENGTH = 220;
  function decorateSettings() {
    const panel = $("panel-settings"); if (!panel) return;
    const restart = t("restartFieldBadge");
    panel.querySelectorAll("[data-restart]").forEach(node => { const span = node.querySelector(":scope > span"); if (span && span.dataset.restartBadge !== restart) span.dataset.restartBadge = restart; node.title = t("restartFieldHelp"); });
    panel.querySelectorAll(".settings-page .fine:not([role=status]):not(.help-clamp)").forEach(node => {
      if (node.id?.endsWith("-status") || node.closest(".certificate-api-credential-item, .acl-picker, .docker-container-state, .metric-info-popover, dialog")) return;
      if ((node.textContent || "").trim().length < HELP_CLAMP_LENGTH) return;
      node.classList.add("help-clamp"); node.tabIndex = 0; node.setAttribute("aria-expanded", "false");
      const toggle = () => { const open = !node.classList.contains("is-open"); node.classList.toggle("is-open", open); node.setAttribute("aria-expanded", String(open)); };
      node.addEventListener("click", event => { if (event.target.closest("a, button")) return; toggle(); });
      node.addEventListener("keydown", event => { if (event.key === "Enter" || event.key === " ") { event.preventDefault(); toggle(); } });
    });
  }
  let decorateQueued = false;
  const queueDecorate = () => { if (decorateQueued) return; decorateQueued = true; requestAnimationFrame(() => { decorateQueued = false; decorateSettings(); }); };
  if (typeof MutationObserver === "function" && $("panel-settings")) new MutationObserver(queueDecorate).observe($("panel-settings"), { childList: true, subtree: true });
  queueDecorate();
  window.rustProxySettings = { select, selectHttpTab, syncLocation, render, refreshSearch: applySettingsSearch, current: () => active, scrollToApiTokens, reset() { if (search) search.value = ""; applySettingsSearch(); select(validTab(rememberedTab) ? rememberedTab : "appearance", false, false); selectPolicyTab("block-allow"); selectCacheTab("general"); selectLoggingTab("outputs"); selectHttpTab("http2"); window.rustProxyCertificateApi?.reset(); window.rustProxyApiTokens?.reset?.(); window.rustProxyPrometheusToken?.reset?.(); $("prom-preview-output").textContent = ""; $("prom-preview-output").hidden = true; } };
  select(active); render();
})();
