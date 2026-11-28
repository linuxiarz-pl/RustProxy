"use strict";
(() => {
  const sortColumns = ["service", "hostname", "status", "backend", "scheme", "published"];
  let observations = [], pools = [], poolRoutes = [], poolIndex = new Map(), dockerAlerts = [], labelIssues = [], systemHistory = new Map(), showHidden = false, listPrefs = { sort: "service", descending: false };
  const collapsedMetrics = new Set(), metricHistory = new Map();
  function normalizeListPrefs(preferences) { return { sort: sortColumns.includes(preferences?.docker_vhost_sort) ? preferences.docker_vhost_sort : "service", descending: preferences?.docker_vhost_descending === true }; }
  function syncSortDirection() { const control = $("docker-vhost-sort-direction"); if (!control) return; control.textContent = listPrefs.descending ? "↓" : "↑"; control.setAttribute("aria-label", t(listPrefs.descending ? "backendSortDescending" : "backendSortAscending")); }
  function applyPreferences(preferences) { listPrefs = normalizeListPrefs(preferences); if ($("docker-vhost-sort")) $("docker-vhost-sort").value = listPrefs.sort; syncSortDirection(); applyViewFilters(); }
  async function saveListPrefs() { if (!authenticated) return; try { listPrefs = normalizeListPrefs(await window.rustProxyPreferences.update({ docker_vhost_sort: listPrefs.sort, docker_vhost_descending: listPrefs.descending })); if ($("docker-vhost-sort")) $("docker-vhost-sort").value = listPrefs.sort; syncSortDirection(); applyViewFilters(); } catch (error) { if (error.status !== 401) toast(error.message, true); } }
  const LIVE_KEY = "rustproxy.docker.live-view";
  const HIDDEN_KEY = "rustproxy.docker.hidden-vhosts";
  const cfg = () => envelope?.config?.docker_agents || { agents: [] };
  const PROVISION_PREFIX = "RPDA1-", CUSTOM_IP = "__custom__", MAX_DOMAINS = 16, MAX_CERTIFICATES = 32;
  const cleanDomain = value => String(value || "").trim().replace(/\.$/, "").toLowerCase();
  function agentDomains(agent) { const list = Array.isArray(agent?.domains) && agent.domains.length ? agent.domains : (agent?.base_domain ? [agent.base_domain] : []); return [...new Set(list.map(cleanDomain).filter(Boolean))]; }
  function agentCertificates(agent) { return [...new Set([agent?.certificate_id, ...(agent?.certificate_ids || [])].filter(Boolean))]; }
  function masterDomain(agent, assignment) { const domains = agentDomains(agent), wanted = cleanDomain(assignment?.domain); return domains.includes(wanted) ? wanted : (domains[0] || ""); }
  function hostInDomains(host, domains) { host = cleanDomain(host); return domains.some(domain => host === domain || host.endsWith(`.${domain}`)); }
  function validDnsName(value) { return value.length <= 253 && /^[a-z0-9.-]+$/.test(value) && !value.startsWith(".") && !value.endsWith(".") && value.split(".").every(part => part && part.length <= 63 && !part.startsWith("-") && !part.endsWith("-")); }
  function certificateNames(cert) { const inventory = typeof certificateInventory !== "undefined" && certificateInventory instanceof Map ? certificateInventory.get(cert.id) : null; const names = inventory?.covered_hosts?.length ? inventory.covered_hosts : (cert.covered_hosts?.length ? cert.covered_hosts : (cert.hosts || [])); return names.map(name => String(name).toLowerCase()); }
  function nameCovers(pattern, host) { if (pattern === host) return 2; if (!pattern.startsWith("*.")) return 0; const suffix = pattern.slice(1); return host.length > suffix.length && host.endsWith(suffix) && !host.slice(0, -suffix.length).includes(".") ? 1 : 0; }
  function pickCertificate(ids, hosts) {
    let best = null;
    for (const id of ids) {
      const cert = (envelope?.config?.tls?.certificates || []).find(item => item.id === id); if (!cert) continue;
      const names = certificateNames(cert); let exact = 0;
      if (!hosts.every(host => { const score = Math.max(0, ...names.map(name => nameCovers(name, host))); if (score === 2) exact++; return score > 0; })) continue;
      if (!best || exact > best.exact || (exact === best.exact && names.length < best.size)) best = { id, exact, size: names.length };
    }
    return best?.id || "";
  }
  const obs = id => observations.find(item => item.agent_id === id);
  const hasUnobservedAgent = () => (cfg().agents || []).some(agent => agent.enabled !== false && !obs(agent.id));
  const firstListener = () => envelope?.config?.listeners?.endpoints?.find(item => item.enabled !== false)?.id || "http";
  const defaultHealth = () => ({ mode: "tcp", path: "/", host: null, interval_ms: 5000, timeout_ms: 2000, slow_response_ms: 1500, fall: 3, rise: 2, expected_status_min: 200, expected_status_max: 399 });
  const defaultPassiveHealth = () => ({ enabled: false, count_connect_errors: true, count_timeouts: true, count_io_errors: true, count_http_5xx: true, count_slow_responses: false, fall: null, rise: null });
  const defaultProxyTimeouts = () => ({ connect_timeout_seconds: 10, response_header_timeout_seconds: 120, read_timeout_seconds: 60, send_timeout_seconds: 60 });
  const liveEnabled = () => localStorage.getItem(LIVE_KEY) === "1";
  function loadHidden() { try { const value = JSON.parse(localStorage.getItem(HIDDEN_KEY) || "[]"); return new Set(Array.isArray(value) ? value.filter(item => typeof item === "string") : []); } catch { return new Set(); } }
  let hiddenVhosts = loadHidden();
  const viewKey = (agentId, serviceKey) => `${agentId}|${serviceKey}`;
  function saveHidden() { try { localStorage.setItem(HIDDEN_KEY, JSON.stringify([...hiddenVhosts].sort())); } catch { } }
  function expandedHost(value, baseDomain) { const host = String(value || "").trim().replace(/\.$/, "").toLowerCase(); return host && host.includes(".") ? host : host && baseDomain ? `${host}.${baseDomain}` : ""; }
  function publicListener(agent) {
    const endpoints = envelope?.config?.listeners?.endpoints || [], wanted = new Set(agent?.listener_ids || []), candidates = endpoints.filter(item => item.enabled !== false && wanted.has(item.id));
    return candidates.find(item => item.binding?.tls === true) || candidates[0] || null;
  }
  function proxiedUrl(agent, hostname, domain = masterDomain(agent)) {
    const host = expandedHost(hostname, domain); if (!host) return "";
    const listener = publicListener(agent), secure = !!listener?.binding?.tls, scheme = secure ? "https" : "http", address = String(listener?.binding?.address || "");
    const match = address.match(/:(\d+)$/), port = match ? Number(match[1]) : (secure ? 443 : 80), suffix = port === (secure ? 443 : 80) ? "" : `:${port}`;
    return `${scheme}://${host}${suffix}/`;
  }
  function selectedListenerBindings(agent) {
    const wanted = new Set(agent?.listener_ids || []);
    return (envelope?.config?.listeners?.endpoints || []).filter(item => item.enabled !== false && wanted.has(item.id)).flatMap(item => {
      const addresses = [item.binding?.address, ...(item.additional_addresses || [])].filter(Boolean);
      return addresses.map(address => ({ address, tls: !!item.binding?.tls }));
    });
  }
  function canForceSsl(agent) {
    const bindings = selectedListenerBindings(agent), tlsPorts = new Set(); let hasHttp = false;
    for (const binding of bindings) {
      if (!binding.tls) { hasHttp = true; continue; }
      const match = String(binding.address || "").match(/:(\d+)$/); if (match) tlsPorts.add(Number(match[1]));
    }
    return hasHttp && tlsPorts.size > 0 && (tlsPorts.has(443) || tlsPorts.size === 1);
  }

  function input(value = "", type = "text", cls = "") { const node = el("input"); node.type = type; node.value = value ?? ""; if (cls) node.className = cls; return node; }
  function labeled(key, control, help = "") { const label = el("label", undefined, "docker-field"); label.append(el("span", t(key)), control); if (help) label.append(el("small", help, "fine")); return label; }
  function checkboxField(key, control) { const field = el("div", undefined, "docker-field docker-checkbox-field"), label = el("label", undefined, "check vh-check"); label.append(control, el("span", t("enabled"))); field.append(el("span", t(key)), label); return field; }
  function selectedProfileIds(value) { return [...new Set([value?.acl_profile_id, ...(value?.acl_profile_ids || [])].filter(Boolean))]; }
  function profileChoices(initial, className) {
    return window.rustProxyAclPicker.create(initial, className);
  }
  function readProfileChoices(scope, selector) {
    return window.rustProxyAclPicker.read(scope.querySelector(selector));
  }
  function profileWarning(choices, inheritedCount = 0) {
    const warning = el("p", t("multiAclWarning"), "fine acl-stack-warning");
    const sync = () => {
      const selected = window.rustProxyAclPicker.count(choices);
      warning.hidden = (selected || inheritedCount) < 2;
    };
    choices.addEventListener("change", sync); sync(); return warning;
  }
  function profileField(key, picker, help) {
    const wrapper = el("div", undefined, "docker-field docker-profile-field");
    wrapper.append(el("span", t(key)), picker);
    if (help) wrapper.append(el("small", help, "fine"));
    return wrapper;
  }
  function aliasEditor(initial = [], onChange = () => { }, scope = { domains: [], master: () => "" }) {
    const field = el("div", undefined, "docker-field docker-alias-field host-chip-field"), box = el("div", undefined, "host-chip-editor docker-alias-editor"), inputNode = input("", "text", "docker-alias-input");
    field.append(el("span", t("dockerAliases"))); inputNode.maxLength = 253; inputNode.placeholder = "alias1 / app.example.com"; inputNode.setAttribute("aria-label", t("dockerAliasAdd"));
    const aliasDomain = el("select", undefined, "docker-alias-domain"); aliasDomain.setAttribute("aria-label", t("dockerAliasDomain")); aliasDomain.title = t("dockerAliasDomain");
    const fillAliasDomains = () => { const current = aliasDomain.value; aliasDomain.replaceChildren(); const master = el("option", `.${scope.master() || "…"} (${t("dockerDomainMasterShort")})`); master.value = ""; aliasDomain.append(master); const masterName = scope.master(); for (const domain of scope.domains) { if (domain === masterName) continue; const option = el("option", `.${domain}`); option.value = domain; aliasDomain.append(option); } aliasDomain.value = [...aliasDomain.options].some(option => option.value === current) ? current : ""; aliasDomain.hidden = aliasDomain.options.length < 2; };
    fillAliasDomains();
    const values = [];
    const normalize = raw => {
      let value = String(raw || "").trim().toLowerCase().replace(/\.$/, ""); if (!value) return null;
      if (!value.includes(".") && aliasDomain.value) value = `${value}.${aliasDomain.value}`;
      if (!validDnsName(value)) throw new Error(t("vhHostInvalid"));
      if (value.includes(".") && scope.domains.length && !hostInDomains(value, scope.domains)) throw new Error(t("dockerAliasOutsideDomains").replace("{host}", value).replace("{domains}", scope.domains.join(", ")));
      return value;
    };
    const sync = () => {
      box.querySelectorAll(".host-chip").forEach(node => node.remove());
      for (const value of values) {
        const chip = el("span", undefined, "host-chip"); chip.append(el("span", value)); chip.title = value.includes(".") ? value : `${value}.${scope.master()}`; const remove = el("button", "×"); remove.type = "button"; remove.setAttribute("aria-label", `${t("remove")} ${value}`);
        remove.addEventListener("click", () => { values.splice(values.indexOf(value), 1); sync(); onChange(); }); chip.append(remove); box.insertBefore(chip, inputNode);
      }
    };
    const add = (raw, changed = true) => { const value = normalize(raw); if (!value || values.includes(value)) return; values.push(value); sync(); if (changed) onChange(); };
    const consume = raw => { for (const part of String(raw || "").split(/[\s,]+/).filter(Boolean)) add(part); inputNode.value = ""; };
    inputNode.addEventListener("keydown", event => { if (event.key === "Enter" || event.key === ",") { event.preventDefault(); try { consume(inputNode.value); } catch (error) { toast(error.message, true); } } });
    inputNode.addEventListener("blur", () => { if (!inputNode.value.trim()) return; try { consume(inputNode.value); } catch (error) { toast(error.message, true); } });
    inputNode.addEventListener("paste", event => { const value = event.clipboardData?.getData("text") || ""; if (!/[\s,]/.test(value.trim())) return; event.preventDefault(); try { consume(value); } catch (error) { toast(error.message, true); } });
    box.append(inputNode); const editorRow = el("div", undefined, "docker-alias-row"); editorRow.append(box, aliasDomain); field.append(editorRow); field.title = t("dockerAliasesHelp"); inputNode.title = t("dockerAliasesHelp");
    for (const value of initial) { const clean = String(value || "").trim().toLowerCase().replace(/\.$/, ""); if (clean && !values.includes(clean)) values.push(clean); } sync();
    return { node: field, read() { if (inputNode.value.trim()) consume(inputNode.value); return [...values]; }, count: () => values.length, peek: () => [...values], input: inputNode, refresh() { fillAliasDomains(); sync(); } };
  }
  function serviceBindings(service) {
    if (!service) return [];
    if (Array.isArray(service.bindings) && service.bindings.length) return service.bindings;
    if (service.public_port) return [{ bind_ip: service.bind_ip || "", public_port: service.public_port }];
    return [];
  }
  function ipFamily(ip) { return String(ip || "").includes(":") ? 6 : 4; }
  function bindingSupports(binding, ip) {
    const bind = String(binding?.bind_ip || "").trim();
    if (!bind) return true;
    if (bind === "0.0.0.0") return ipFamily(ip) === 4;
    if (bind === "::") return ipFamily(ip) === 6;
    return bind === ip;
  }
  function targetOptions(inventory, service, assignment, agent) {
    const byIp = new Map();
    const add = (ip, label) => { if (ip && !byIp.has(ip)) byIp.set(ip, label || ip); };
    for (const address of inventory?.addresses || []) {
      const details = [address.interface, address.scope, address.source].filter(Boolean).join(" · ");
      if (!service || serviceBindings(service).some(binding => bindingSupports(binding, address.ip))) add(address.ip, details ? `${address.ip} (${details})` : address.ip);
    }
    for (const binding of serviceBindings(service)) {
      const ip = String(binding.bind_ip || "");
      if (ip && ip !== "0.0.0.0" && ip !== "::" && !ip.startsWith("127.") && ip !== "::1") add(ip, `${ip} (${t("dockerBindingIp")})`);
    }
    if (assignment?.target_ip) add(assignment.target_ip, assignment.target_ip);
    return [...byIp.entries()];
  }
  function prettyFingerprint(value) { const compact = String(value || "").replace(/[^a-fA-F0-9]/g, "").toUpperCase(); return compact.length === 64 ? compact.match(/.{1,2}/g).join(":") : (value || "-"); }
  function checkedAgo(value) {
    if (!value) return t("dockerNeverChecked");
    const seconds = Math.max(0, Math.round((Date.now() - Number(value)) / 1000));
    if (seconds < 2) return t("dockerJustNow");
    if (seconds < 60) return t("dockerSecondsAgo").replace("{seconds}", seconds);
    return t("dockerMinutesAgo").replace("{minutes}", Math.floor(seconds / 60));
  }
  function securityInfo(agent, state) {
    const https = String(agent?.endpoint || "").toLowerCase().startsWith("https://");
    const pinned = !!agent?.tls_fingerprint_sha256;
    if (!https) return { key: "dockerTlsPlain", cls: "warn", detail: t("dockerTlsPlainHelp") };
    if (pinned) return { key: "dockerTlsPinned", cls: state?.ok ? "live" : "", detail: `${t("dockerTlsFingerprint")}: ${prettyFingerprint(agent.tls_fingerprint_sha256)}` };
    if (state?.ok) return { key: "dockerTlsPublicCa", cls: "live", detail: t("dockerTlsPublicCaHelp") };
    return { key: "dockerTlsPublicCa", cls: "", detail: t("dockerTlsPublicCaHelp") };
  }
  function updateSecurityBadge(row) {
    const endpoint = row.querySelector(".docker-agent-endpoint")?.value || "", fingerprint = row.querySelector(".docker-agent-fingerprint")?.value || "";
    const info = securityInfo({ endpoint, tls_fingerprint_sha256: fingerprint }, null), badge = row.querySelector(".docker-agent-security-badge");
    if (badge) { badge.textContent = t(info.key); badge.className = `pill docker-agent-security-badge ${info.cls}`.trim(); }
    const summaryBadge = row.querySelector(".docker-agent-summary-security"); if (summaryBadge) { summaryBadge.textContent = t(info.key); summaryBadge.className = `pill docker-agent-summary-security ${info.cls}`.trim(); }
    const hint = row.querySelector(".docker-agent-security-hint"); if (hint) hint.textContent = info.detail;
  }

  function decodeProvisionCode(raw) {
    const code = String(raw || "").replace(/\s+/g, "");
    if (!code.startsWith(PROVISION_PREFIX)) throw new Error(t("dockerProvisionInvalid"));
    let payload;
    try {
      const body = code.slice(PROVISION_PREFIX.length).replace(/-/g, "+").replace(/_/g, "/"), padded = body + "=".repeat((4 - body.length % 4) % 4);
      const binary = atob(padded), data = Uint8Array.from(binary, ch => ch.charCodeAt(0));
      payload = JSON.parse(new TextDecoder().decode(data));
    } catch { throw new Error(t("dockerProvisionInvalid")); }
    const endpoint = String(payload?.endpoint || ""), fingerprint = String(payload?.fingerprint || "").replace(/[^a-fA-F0-9]/g, "").toLowerCase();
    if (!/^https?:\/\/[^/?#\s]+$/i.test(endpoint) || (fingerprint && fingerprint.length !== 64)) throw new Error(t("dockerProvisionInvalid"));
    const base = { name: String(payload.name || "").slice(0, 96), endpoint, fingerprint, agentVersion: String(payload.agent || "") };
    if (payload?.v === 2) {
      const enrollment = String(payload.enroll || ""), expires = Number(payload.expires) || 0;
      if (enrollment.length < 24 || enrollment.length > 512 || fingerprint.length !== 64 || !endpoint.startsWith("https://")) throw new Error(t("dockerProvisionInvalid"));
      if (expires && expires * 1000 < Date.now()) throw new Error(t("dockerProvisionExpired"));
      return { ...base, enrollment, expires };
    }
    const token = String(payload?.token || "");
    if (payload?.v !== 1 || token.length < 24 || token.length > 512) throw new Error(t("dockerProvisionInvalid"));
    return { ...base, token };
  }
  function certificateNameKind(name) {
    const clean = cleanDomain(name);
    if (clean.startsWith("*.")) return "dockerCertNameWildcard";
    if (clean.startsWith("www.")) return "dockerCertNameWww";
    const agentDomainSet = new Set((cfg().agents || []).flatMap(agentDomains));
    return agentDomainSet.has(clean) || clean.split(".").length === 2 ? "dockerCertNameApex" : "dockerCertNameSubdomain";
  }
  const describeCertificateName = name => `${name} (${t(certificateNameKind(name))})`;
  function domainOptionsFor(selected) {
    const known = new Map(), add = (domain, detail) => { domain = cleanDomain(domain).replace(/^\*\./, ""); if (!domain || !domain.includes(".") || !validDnsName(domain)) return; const list = known.get(domain) || []; if (detail && !list.includes(detail)) list.push(detail); known.set(domain, list); };
    const agentsByDomain = new Map();
    for (const agent of cfg().agents || []) for (const domain of agentDomains(agent)) agentsByDomain.set(domain, [...(agentsByDomain.get(domain) || []), agent.name || agent.id]);
    for (const [domain, agents] of agentsByDomain) add(domain, `${t(agents.length > 1 ? "dockerAgentsShared" : "dockerAgent")}: ${agents.join(", ")}`);
    for (const cert of envelope?.config?.tls?.certificates || []) for (const name of certificateNames(cert)) if (name.startsWith("*.")) add(name, `${t("vhCertificate")}: ${cert.id} (${t("dockerCertNameWildcard")})`);
    for (const domain of selected) add(domain, "");
    return [...known.entries()].map(([id, details]) => ({ id, title: id, detail: details.join(" · ") }));
  }
  function domainPicker(selected) {
    return window.rustProxyChoicePicker.create({
      className: "docker-agent-domains", selected, items: domainOptionsFor(selected), limit: MAX_DOMAINS, markFirst: "dockerDomainMaster", makeFirst: "dockerDomainMakeMaster",
      labels: { choose: "dockerDomainsChoose", selected: "dockerDomainsSelected", none: "dockerDomainsNone", search: "dockerDomainsSearch", addHint: "dockerDomainsAddHint", empty: "dockerDomainsEmpty" },
      custom: raw => { const domain = cleanDomain(raw).replace(/^\*\./, ""); if (!domain) return null; if (!domain.includes(".") || !validDnsName(domain)) throw new Error(`${t("dockerDomainInvalid")}: ${raw}`); return { id: domain, title: domain }; }
    });
  }
  function certificatePicker(selected) {
    const items = (envelope?.config?.tls?.certificates || []).map(cert => { const names = certificateNames(cert); return { id: cert.id, title: cert.id, detail: names.slice(0, 4).map(describeCertificateName).join(", ") + (names.length > 4 ? ` +${names.length - 4}` : ""), search: names.join(" "), badge: cert.issuer ? "ACME" : "", badgeClass: "is-allow" }; });
    return window.rustProxyChoicePicker.create({ className: "docker-agent-certificates", selected, items, limit: MAX_CERTIFICATES, unknownDetail: "dockerCertificateUnknown", labels: { choose: "dockerCertificatesChoose", selected: "dockerCertificatesSelected", none: "dockerCertificatesNone", empty: "dockerCertificatesEmpty" } });
  }
  function addressGroup(address, primary) {
    const sources = String(address.source || "").split(/[\s,]+/).filter(Boolean);
    if (address.ip === primary || sources.some(source => ["override", "route", "public_api"].includes(source))) return "recommended";
    if (sources.includes("bridge")) return "bridge";
    return "host";
  }
  function detectedAddresses(agentId) {
    const inventory = obs(agentId)?.inventory || {}, primary = inventory.public_ip || "";
    return (inventory.addresses || []).map(address => {
      const details = [address.interface, address.scope, address.source].filter(Boolean).join(" · ");
      return { ip: address.ip, label: details ? `${address.ip} (${details})` : address.ip, group: addressGroup(address, primary), primary: address.ip === primary };
    });
  }
  function targetIpControl(agent, current) {
    const wrap = el("div", undefined, "docker-target-control"), select = el("select", undefined, "docker-agent-target"), custom = input("", "text", "docker-agent-target-custom mono");
    custom.placeholder = "10.0.0.20 / 2001:db8::20"; custom.maxLength = 45; custom.spellcheck = false;
    const auto = el("option", t("dockerTargetAutoDetected")); auto.value = ""; select.append(auto);
    const detected = detectedAddresses(agent?.id);
    for (const [group, key] of [["recommended", "dockerTargetGroupRecommended"], ["host", "dockerTargetGroupHost"], ["bridge", "dockerTargetGroupBridge"]]) {
      const items = detected.filter(item => item.group === group); if (!items.length) continue;
      const holder = el("optgroup"); holder.label = t(key);
      for (const item of items) { const option = el("option", item.primary ? `★ ${item.label}` : item.label); option.value = item.ip; holder.append(option); }
      select.append(holder);
    }
    const customOption = el("option", t("dockerTargetCustom")); customOption.value = CUSTOM_IP; select.append(customOption);
    current = String(current || "");
    if (!current) select.value = ""; else if (detected.some(item => item.ip === current)) select.value = current; else { select.value = CUSTOM_IP; custom.value = current; }
    const hint = el("small", "", "fine docker-target-hint");
    const sync = () => {
      custom.hidden = select.value !== CUSTOM_IP; custom.required = select.value === CUSTOM_IP;
      const chosen = detected.find(item => item.ip === select.value);
      hint.textContent = chosen?.group === "bridge" ? t("dockerTargetBridgeHint") : "";
      hint.hidden = !hint.textContent;
    };
    select.addEventListener("change", () => { sync(); if (select.value === CUSTOM_IP) custom.focus(); }); sync();
    if (!detected.length) wrap.title = t("dockerTargetNoDetected");
    wrap.append(select, custom, hint);
    return { node: wrap, read() { if (select.value !== CUSTOM_IP) return select.value || null; const value = custom.value.trim(); if (!value) throw fieldError(custom, t("dockerTargetCustomRequired")); return value; } };
  }
  function percent(part, total) { return total > 0 ? Math.max(0, Math.min(100, part / total * 100)) : 0; }
  function meterItem(label, used, total, text) {
    const item = el("div", undefined, "docker-system-item docker-system-meter-item"), pct = percent(used, total), meter = el("i", undefined, "docker-system-meter"), fill = el("b");
    fill.style.width = `${pct.toFixed(1)}%`; if (pct >= 90) meter.classList.add("is-high"); else if (pct >= 75) meter.classList.add("is-warn");
    meter.append(fill); item.append(el("span", label), el("strong", text), meter); item.title = `${pct.toFixed(1)}%`; return item;
  }
  function recordHistory() {
    const limit = window.rustProxyOverviewSamples?.getLimit?.() || 120, live = new Set();
    for (const observation of observations) {
      live.add(observation.agent_id);
      const system = observation.ok ? observation.inventory?.system : null; if (!system) continue;
      const samples = systemHistory.get(observation.agent_id) || [];
      if (samples.at(-1)?.t === observation.checked_at_unix_ms) continue;
      const total = Number(system.memory_total_bytes), available = Number(system.memory_available_bytes);
      samples.push({ t: observation.checked_at_unix_ms, cpu: system.cpu_percent, memory: total > 0 && Number.isFinite(available) ? (total - available) / total * 100 : undefined, load1: system.load1, rx: system.network_rx_bytes_per_second, tx: system.network_tx_bytes_per_second });
      while (samples.length > limit) samples.shift();
      systemHistory.set(observation.agent_id, samples);
    }
    for (const id of [...systemHistory.keys()]) if (!live.has(id)) systemHistory.delete(id);
  }
  function sparkline(values, max = null, secondary = null) {
    const series = values.map(value => Number(value)).filter(Number.isFinite), extra = (secondary || []).map(value => Number(value)).filter(Number.isFinite);
    if (series.length < 2) return null;
    const peak = max ?? Math.max(1, ...series, ...extra), svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
    svg.setAttribute("viewBox", "0 0 100 20"); svg.setAttribute("preserveAspectRatio", "none"); svg.setAttribute("class", "docker-system-spark"); svg.setAttribute("aria-hidden", "true");
    const draw = (list, cls) => { const line = document.createElementNS("http://www.w3.org/2000/svg", "polyline"); line.setAttribute("class", cls); line.setAttribute("points", list.map((value, index) => `${(index * 100 / Math.max(1, list.length - 1)).toFixed(2)},${(19 - Math.min(1, value / peak) * 18).toFixed(2)}`).join(" ")); svg.append(line); };
    draw(series, "docker-spark-primary"); if (extra.length > 1) draw(extra, "docker-spark-secondary");
    return svg;
  }
  function systemDetails(system, compact = false, history = []) {
    if (!system || typeof system !== "object") return null;
    const pick = key => (history || []).map(sample => sample[key]).filter(value => value !== undefined && value !== null);
    const has = value => value !== undefined && value !== null && value !== "";
    const grid = el("div", undefined, `docker-system-grid${compact ? " is-compact" : ""}`), add = (key, value, title = "") => { if (!has(value)) return; const item = el("div", undefined, "docker-system-item"); item.append(el("span", t(key)), el("strong", String(value))); item.title = title ? `${value}\n${title}` : String(value); grid.append(item); };
    const withSpark = (spark) => { if (spark && !compact) grid.lastElementChild?.append(spark); };
    if (!compact) { add("dockerSystemOs", [system.os, system.arch].filter(Boolean).join(" · "), system.kernel ? `${t("dockerSystemKernel")}: ${system.kernel}` : ""); grid.lastElementChild?.classList.add("is-wide"); }
    if (has(system.runtime)) add("dockerSystemRuntime", `${system.runtime === "podman" ? "Podman" : "Docker"}${system.runtime_version ? ` ${system.runtime_version}` : ""}`);
    if (has(system.uptime_seconds)) add("dockerSystemUptime", uptime(system.uptime_seconds));
    if (has(system.load1)) { const cpus = Number(system.cpu_count) || 0, load = [system.load1, system.load5, system.load15].filter(has).map(value => Number(value).toFixed(2)).join(" / "); add("dockerSystemLoad", load, cpus ? `${t("dockerSystemCpus")}: ${cpus} · ${t("dockerSystemLoadPerCpu")}: ${(Number(system.load1) / cpus).toFixed(2)}` : ""); withSpark(sparkline(pick("load1"), Math.max(1, Number(system.cpu_count) || 1, ...pick("load1")))); }
    if (has(system.cpu_percent)) { grid.append(meterItem(t("dockerSystemCpu"), Number(system.cpu_percent), 100, `${Number(system.cpu_percent).toFixed(1)}%${system.cpu_count ? ` · ${system.cpu_count} ${t("dockerSystemCores")}` : ""}`)); withSpark(sparkline(pick("cpu"), 100)); }
    if (has(system.memory_total_bytes) && has(system.memory_available_bytes)) { const total = Number(system.memory_total_bytes), used = Math.max(0, total - Number(system.memory_available_bytes)); grid.append(meterItem(t("dockerSystemMemory"), used, total, `${bytes(used)} / ${bytes(total)}`)); withSpark(sparkline(pick("memory"), 100)); }
    if (!compact && Number(system.swap_total_bytes) > 0 && has(system.swap_free_bytes)) { const total = Number(system.swap_total_bytes), used = Math.max(0, total - Number(system.swap_free_bytes)); grid.append(meterItem(t("dockerSystemSwap"), used, total, `${bytes(used)} / ${bytes(total)}`)); }
    if (has(system.disk_total_bytes) && has(system.disk_free_bytes)) { const total = Number(system.disk_total_bytes), used = Math.max(0, total - Number(system.disk_free_bytes)); grid.append(meterItem(t("dockerSystemDisk"), used, total, `${bytes(used)} / ${bytes(total)}`)); }
    if (has(system.network_rx_bytes_per_second) || has(system.network_rx_bytes)) {
      const rate = has(system.network_rx_bytes_per_second) ? `↓ ${rateBytes(system.network_rx_bytes_per_second)}/s · ↑ ${rateBytes(system.network_tx_bytes_per_second)}/s` : t("dockerSystemRatePending");
      add("dockerSystemNetwork", rate, has(system.network_rx_bytes) ? `${t("dockerSystemNetworkTotal")}: ↓ ${bytes(Number(system.network_rx_bytes))} · ↑ ${bytes(Number(system.network_tx_bytes))}` : ""); grid.lastElementChild?.classList.add("is-wide"); withSpark(sparkline(pick("rx"), null, pick("tx")));
    }
    if (has(system.containers_running)) add("dockerSystemContainers", `${fmt(system.containers_running)} / ${fmt(system.containers_total)}`, `${t("dockerSystemContainersHelp")}${has(system.images) ? ` · ${t("dockerSystemImages")}: ${fmt(system.images)}` : ""}`);
    if (!compact && has(system.images)) add("dockerSystemImages", fmt(system.images));
    return grid.children.length ? grid : null;
  }
  function renderAgentDiagnostics(holder) {
    if (!holder) return;
    const agentId = holder.dataset.agentId, state = agentId ? obs(agentId) : null; holder.replaceChildren();
    if (!state) { holder.hidden = true; return; }
    holder.hidden = false;
    const head = el("div", undefined, "docker-agent-diagnostics-head"), inventory = state.inventory;
    head.append(el("span", t("dockerAgentDiagnostics"), "small-label"), el("span", `${t("dockerLastChecked")}: ${checkedAgo(state.checked_at_unix_ms)}`, "fine"));
    if (inventory) head.append(el("span", `${t("dockerHost")}: ${inventory.hostname} · ${t("dockerAgentVersion")}: ${inventory.agent_version} · ${t("dockerServices")}: ${(inventory.services || []).length}`, "fine"));
    holder.append(head);
    if (!state.ok && state.error) holder.append(el("p", state.error, "fine docker-agent-diagnostics-error"));
    const system = systemDetails(inventory?.system, true); if (system) holder.append(system);
  }
  function renderSettingsDiagnostics() { document.querySelectorAll("#docker-agent-settings-list .docker-agent-diagnostics").forEach(renderAgentDiagnostics); }

  const LABEL_EXAMPLE = `services:
  shop:
    image: nginx:alpine
    ports:
      - "8080:80"
    labels:
      rustproxy.enable: "true"
      rustproxy.host: "shop"
      rustproxy.domain: "apps.example.com"
      rustproxy.aliases: "sklep, www.shop.apps.example.com"
      rustproxy.port: "80"
      rustproxy.scheme: "http"
      rustproxy.force_ssl: "true"
      rustproxy.websockets: "true"
      rustproxy.cache: "false"
      rustproxy.compression: "true"
      rustproxy.preserve_host: "true"`;
  function openLabelHelp() {
    const dialog = $("location-help-dialog"), title = $("location-help-title"), body = $("location-help-body"); if (!dialog || !title || !body) return;
    title.textContent = t("dockerLabelHelpTitle");
    const table = el("table", undefined, "docker-label-table"), tbody = el("tbody");
    for (const [label, key] of [["rustproxy.enable", "dockerLabelHelpEnable"], ["rustproxy.host", "dockerLabelHelpHost"], ["rustproxy.domain", "dockerLabelHelpDomain"], ["rustproxy.aliases", "dockerLabelHelpAliases"], ["rustproxy.port", "dockerLabelHelpPort"], ["rustproxy.scheme", "dockerLabelHelpScheme"], ["rustproxy.force_ssl", "dockerLabelHelpForceSsl"], ["rustproxy.websockets", "dockerLabelHelpWebsockets"], ["rustproxy.cache", "dockerLabelHelpCache"], ["rustproxy.compression", "dockerLabelHelpCompression"], ["rustproxy.preserve_host", "dockerLabelHelpPreserveHost"]]) {
      const tr = el("tr"), name = el("td"); name.append(el("code", label)); tr.append(name, el("td", t(key))); tbody.append(tr);
    }
    table.append(tbody);
    const pre = el("pre", undefined, "docker-label-example"), code = el("code", LABEL_EXAMPLE); pre.append(code);
    const copy = el("button", t("copyEntry"), "outline docker-label-copy"); copy.type = "button"; copy.addEventListener("click", async () => { try { await navigator.clipboard.writeText(LABEL_EXAMPLE); toast(t("copied")); } catch { const range = document.createRange(); range.selectNodeContents(code); const selection = getSelection(); selection.removeAllRanges(); selection.addRange(range); } });
    const exampleHead = el("div", undefined, "docker-label-example-head"); exampleHead.append(el("h3", t("dockerLabelHelpExample")), copy);
    const docs = el("a", t("dockerLabelHelpDocs"), "docs-link"); docs.href = "/docs#doc=docs%2FDOCKER_DISCOVERY.md&section=publishing-from-container-labels"; docs.target = "_blank"; docs.rel = "noopener noreferrer";
    body.replaceChildren(el("p", t("dockerLabelHelpIntro"), "location-doc-intro"), table, exampleHead, pre, el("p", t("dockerLabelHelpNote"), "fine"), docs);
    dialog.showModal();
  }
  function publishedApps() {
    const agents = cfg().agents || [], out = [];
    for (const route of poolRoutes) {
      if (route.enabled === false || !(route.hosts || []).length) continue;
      const agent = agents.find(item => item.id === route.agent_id); if (!agent) continue;
      const service = (obs(agent.id)?.inventory?.services || []).find(item => item.key === route.service_key);
      const member = poolIndex.get(route.pool_id)?.members?.[0];
      out.push({ agent, route, service, member, hosts: route.hosts });
    }
    return out.sort((a, b) => compareText(`${a.agent.name}\u0000${a.hosts[0]}`, `${b.agent.name}\u0000${b.hosts[0]}`));
  }
  function revealService(agentId, serviceKey) {
    const row = [...document.querySelectorAll("#docker-discovery-list .docker-service-row")].find(item => item.dataset.viewKey === viewKey(agentId, serviceKey)); if (!row) return;
    const card = row.closest(".docker-agent-card"); if (card?.classList.contains("is-services-collapsed")) setAgentCollapsed(card, false);
    const group = row.closest(".docker-service-group"); if (group) group.open = true;
    if (row.hidden) { if ($("docker-search")) $("docker-search").value = ""; showHidden = true; applyViewFilters(); }
    const editor = row.querySelector(".docker-service-editor"); if (editor) editor.open = true;
    row.scrollIntoView({ block: "start", behavior: "smooth" }); row.classList.add("is-highlighted"); setTimeout(() => row.classList.remove("is-highlighted"), 2000);
  }
  function openPublishedList() {
    const dialog = $("location-help-dialog"), title = $("location-help-title"), body = $("location-help-body"); if (!dialog || !title || !body) return;
    const apps = publishedApps();
    title.textContent = `${t("dockerPublishedTitle")} (${apps.length})`;
    const search = el("input", "", "docker-published-search"); search.type = "search"; search.placeholder = t("dockerPublishedSearch"); search.setAttribute("aria-label", t("dockerPublishedSearch"));
    const table = el("table", undefined, "docker-published-table"), head = el("thead"), headRow = el("tr"), tbody = el("tbody");
    for (const key of ["dockerPublishedAddress", "dockerPublishedService", "dockerPublishedAgent", "dockerPublishedBackend", "status", ""]) headRow.append(el("th", key ? t(key) : ""));
    head.append(headRow); table.append(head, tbody);
    for (const item of apps) {
      const tr = el("tr"), address = el("td", undefined, "docker-published-hosts"), url = proxiedUrl(item.agent, item.hosts[0], "");
      const appLink = (host, cls) => { const node = el("a", host, cls); const target = proxiedUrl(item.agent, host, ""); node.href = target || "#"; node.target = "_blank"; node.rel = "noopener noreferrer"; node.title = t("dockerPublishedOpenNew"); return node; };
      address.append(appLink(item.hosts[0], "docker-published-main"));
      if (item.hosts.length > 1) { const aliases = el("small", undefined, "fine docker-published-aliases"); item.hosts.slice(1).forEach((host, index) => { if (index) aliases.append(", "); aliases.append(appLink(host)); }); address.append(aliases); }
      const service = el("td"); service.append(el("b", item.service?.technical_name || item.route.service_key)); if (item.service) service.append(el("small", `${item.service.container_name} · ${item.service.image}`, "fine"));
      if (item.route.source === "labels") service.append(el("span", t("dockerLabelPublished"), "pill live docker-label-badge"));
      const statusKey = !item.service ? "dockerServiceMissing" : item.member?.status === "up" ? "dockerPublishedUp" : item.member?.status === "down" ? "dockerPublishedDown" : "dockerPublishedChecking";
      const statusCls = !item.service || item.member?.status === "down" ? "danger" : item.member?.status === "up" ? "live" : "warn";
      const status = el("td"); status.append(el("span", t(statusKey), `pill ${statusCls}`));
      const actions = el("td", undefined, "docker-published-actions"), configure = el("button", t("dockerPublishedConfigure"), "quiet"); configure.type = "button"; configure.addEventListener("click", () => { dialog.close(); revealService(item.agent.id, item.route.service_key); });
      const open = el("a", `${t("dockerOpenApp")} ↗`, "outline docker-published-open"); open.href = url || "#"; open.target = "_blank"; open.rel = "noopener noreferrer"; open.title = t("dockerPublishedOpenNew"); open.hidden = !url;
      const actionRow = el("div"); actionRow.append(open, configure); actions.append(actionRow);
      tr.append(address, service, el("td", item.agent.name || item.agent.id), el("td", item.member?.address || item.member?.url || "-", "mono"), status, actions);
      tr.dataset.search = `${item.hosts.join(" ")} ${item.route.service_key} ${item.service?.container_name || ""} ${item.service?.image || ""} ${item.agent.name || ""} ${item.agent.id}`.toLowerCase();
      tbody.append(tr);
    }
    const empty = el("p", t(apps.length ? "dockerPublishedNoMatches" : "dockerPublishedEmpty"), "fine docker-published-empty"); empty.hidden = !!apps.length;
    search.addEventListener("input", () => { const query = search.value.trim().toLowerCase(); let visible = 0; for (const tr of tbody.children) { tr.hidden = !!query && !tr.dataset.search.includes(query); if (!tr.hidden) visible += 1; } empty.hidden = visible > 0; });
    const wrap = el("div", undefined, "docker-published-wrap"); wrap.append(table);
    body.replaceChildren(search, wrap, empty);
    dialog.classList.add("is-wide"); dialog.addEventListener("close", () => dialog.classList.remove("is-wide"), { once: true });
    dialog.showModal(); search.focus();
  }
  const AGENT_COLLAPSE_KEY = "rustproxy.docker.collapsedAgents";
  function collapsedAgents() { try { return new Set(JSON.parse(localStorage.getItem(AGENT_COLLAPSE_KEY) || "[]")); } catch { return new Set(); } }
  function setAgentCollapsed(card, collapsed) {
    const set = collapsedAgents(); if (collapsed) set.add(card.dataset.agentId); else set.delete(card.dataset.agentId);
    try { localStorage.setItem(AGENT_COLLAPSE_KEY, JSON.stringify([...set].slice(-64))); } catch { }
    card.classList.toggle("is-services-collapsed", collapsed); card._syncCollapse?.(); applyViewFilters();
  }
  function agentCollapseControl(card, list) {
    const button = el("button", "", "quiet docker-agent-collapse"), note = el("p", "", "fine docker-agent-collapsed-note"); button.type = "button";
    card._syncCollapse = () => {
      const collapsed = card.classList.contains("is-services-collapsed"), rows = [...list.querySelectorAll(".docker-service-row")], published = rows.filter(row => row.dockerSort?.published === 0).length;
      button.textContent = t(collapsed ? "dockerAgentExpandServices" : "dockerAgentCollapseServices"); button.setAttribute("aria-expanded", String(!collapsed));
      note.textContent = t("dockerAgentServicesCollapsed").replace("{count}", rows.length).replace("{published}", published); note.hidden = !collapsed;
    };
    button.addEventListener("click", () => setAgentCollapsed(card, !card.classList.contains("is-services-collapsed")));
    card.classList.toggle("is-services-collapsed", collapsedAgents().has(card.dataset.agentId)); card._syncCollapse();
    return { button, note };
  }
  function agentSettingsRow(agent = null, options = {}) {
    const value = agent || { id: "", name: "", enabled: true, endpoint: "https://127.0.0.1:9876", token: "", tls_fingerprint_sha256: null, domains: [], poll_interval_seconds: 30, certificate_ids: [], acl_profile_id: null, default_target_ip: null, listener_ids: [firstListener()], assignments: [] };
    const row = el("details", undefined, "docker-agent-settings entity vh-location docker-agent-row"); row.open = !agent || !!options.provision; row.dataset.originalId = agent?.id || ""; row._assignments = structuredClone(value.assignments || []);
    const head = el("div", undefined, "card-heading"), title = el("div"), titleText = el("h3", value.name || value.id || t("dockerAgentNew")); title.append(el("span", t("dockerAgent"), "small-label"), titleText);
    const enabled = input("", "checkbox", "docker-agent-enabled switch"); enabled.checked = value.enabled !== false;
    const enabledLabel = el("label", undefined, "check"); enabledLabel.append(enabled, el("span", t("enabled")));
    const state = agent ? obs(agent.id) : null, stateBadge = el("span", state?.ok ? t("dockerConnected") : state ? t("dockerError") : t("dockerWaiting"), `pill docker-agent-status-badge ${state?.ok ? "live" : ""}`.trim());
    const remove = action(t("remove"), () => { row.remove(); setSettingsDirty("docker-agents-form"); }), actions = el("div", undefined, "entity-actions docker-agent-heading-actions");
    const testWrap = el("span", undefined, "docker-agent-test-wrap"), testButton = el("button", t("dockerTestConnection"), "outline docker-agent-test"), testResult = el("div", "", "docker-agent-test-result"); testButton.type = "button"; testResult.hidden = true; testResult.setAttribute("role", "status"); testWrap.append(testButton, testResult);
    actions.append(enabledLabel, stateBadge, testWrap, remove); head.append(title, actions);
    const id = input(value.id, "text", "docker-agent-id"); id.maxLength = 64; id.required = true; id.pattern = "[A-Za-z0-9_\\-]{1,64}"; if (agent) id.readOnly = true;
    const name = input(value.name, "text", "docker-agent-name"); name.maxLength = 96; name.required = true;
    name.addEventListener("input", () => { titleText.textContent = name.value.trim() || id.value.trim() || t("dockerAgentNew"); });
    const endpoint = input(value.endpoint, "url", "docker-agent-endpoint"); endpoint.required = true; endpoint.placeholder = "https://10.0.0.20:9876";
    const token = input(value.token, "password", "docker-agent-token"); token.minLength = 24; token.maxLength = 512; token.required = true; token.autocomplete = "new-password";
    const fingerprint = input(value.tls_fingerprint_sha256 || "", "text", "docker-agent-fingerprint mono"); fingerprint.maxLength = 128; fingerprint.placeholder = "SHA-256"; fingerprint.spellcheck = false;
    const poll = input(value.poll_interval_seconds ?? 30, "number", "docker-agent-poll"); poll.min = 5; poll.max = 3600; poll.required = true;
    const target = targetIpControl(agent, value.default_target_ip || value.target_ip_override || ""); row._readTarget = target.read;
    const domains = domainPicker(agentDomains(value)); row._domains = domains;
    const domainsField = profileField("dockerDomains", domains, t("dockerDomainsHelp"));
    const certificateIds = agentCertificates(value), certMode = el("select", undefined, "docker-agent-certificate-mode");
    for (const [mode, key] of [["auto", "dockerCertificateAuto"], ["selected", "dockerCertificateSelected"]]) { const option = el("option", t(key)); option.value = mode; certMode.append(option); }
    certMode.value = certificateIds.length ? "selected" : "auto";
    const certificates = certificatePicker(certificateIds); row._certificates = certificates;
    const certificateField = el("div", undefined, "docker-field docker-profile-field docker-certificate-field"), certificateHelp = el("small", "", "fine");
    certificateField.append(el("span", t("dockerCertificates")), certMode, certificates, certificateHelp);
    const syncCertificateMode = () => { const selected = certMode.value === "selected"; certificates.hidden = !selected; certificateHelp.textContent = t(selected ? "dockerCertificateSelectedHelp" : "dockerCertificateAutoHelp"); };
    certMode.addEventListener("change", syncCertificateMode); syncCertificateMode();
    const defaultAcl = profileChoices(selectedProfileIds(value), "docker-agent-acl-profile");
    const defaultAclField = profileField("dockerDefaultAcl", defaultAcl, t("dockerDefaultAclHelp"));
    defaultAclField.append(profileWarning(defaultAcl));
    const provision = el("details", undefined, "docker-provision"), provisionSummary = el("summary"); provisionSummary.append(el("span", t("dockerProvisionTitle")), el("small", t("dockerProvisionSummary"), "fine"));
    const provisionInput = document.createElement("textarea"); provisionInput.className = "docker-provision-code mono"; provisionInput.rows = 2; provisionInput.spellcheck = false; provisionInput.autocomplete = "off"; provisionInput.placeholder = "RPDA1-…"; provisionInput.setAttribute("aria-label", t("dockerProvisionTitle"));
    const provisionStatus = el("small", t("dockerProvisionHelp"), "fine docker-provision-status");
    provision.append(provisionSummary, provisionInput, provisionStatus); provision.open = !!options.provision;
    let provisioning = false;
    const applyProvision = async () => {
      const raw = provisionInput.value.trim(); if (!raw || provisioning) return;
      try {
        provisioning = true;
        const data = decodeProvisionCode(raw), fire = node => node.dispatchEvent(new Event("input", { bubbles: true }));
        if (data.enrollment) {
          provisionStatus.classList.remove("is-error"); provisionStatus.textContent = t("dockerProvisionEnrolling");
          const reply = await api("/api/docker/enroll", { method: "POST", body: JSON.stringify({ endpoint: data.endpoint, tls_fingerprint_sha256: data.fingerprint, enrollment_token: data.enrollment }) });
          data.token = reply.token;
        }
        if (!name.value.trim() && data.name) { name.value = data.name; fire(name); }
        endpoint.value = data.endpoint; token.value = data.token; fingerprint.value = data.fingerprint;[endpoint, token, fingerprint].forEach(fire);
        provisionInput.value = ""; provisionStatus.textContent = t("dockerProvisionApplied").replace("{endpoint}", data.endpoint); provisionStatus.classList.remove("is-error");
        updateSecurityBadge(row); setSettingsDirty("docker-agents-form");
      } catch (error) { provisionStatus.textContent = error.message; provisionStatus.classList.add("is-error"); }
      finally { provisioning = false; }
    };
    provisionInput.addEventListener("paste", () => setTimeout(() => void applyProvision(), 0));
    provisionInput.addEventListener("change", () => void applyProvision());
    provisionInput.addEventListener("keydown", event => { if (event.key === "Enter") { event.preventDefault(); void applyProvision(); } });
    row.focusProvision = () => { provision.open = true; provisionInput.focus(); };
    const labelPublish = input("", "checkbox", "docker-agent-label-publish switch"); labelPublish.checked = value.label_publish === true;
    const labelField = checkboxField("dockerLabelPublish", labelPublish), labelHelp = el("small", undefined, "fine docker-label-help"), labelInfo = el("button", "?", "docker-label-info rp-info-icon"); labelInfo.type = "button"; labelInfo.setAttribute("aria-haspopup", "dialog"); labelInfo.dataset.uiIconName = "none"; labelInfo.title = t("dockerLabelHelpTitle"); labelInfo.setAttribute("aria-label", t("dockerLabelHelpTitle")); labelInfo.addEventListener("click", openLabelHelp);
    labelHelp.append(el("span", t("dockerLabelPublishHelp")), labelInfo); labelField.append(labelHelp);
    let closeBubble = null;
    const showBubble = (text, kind) => {
      testResult.textContent = text; testResult.className = `docker-agent-test-result${kind ? ` is-${kind}` : ""}`; testResult.hidden = false;
      if (!closeBubble) { closeBubble = event => { if (!testWrap.contains(event.target)) { testResult.hidden = true; document.removeEventListener("pointerdown", closeBubble); closeBubble = null; } }; document.addEventListener("pointerdown", closeBubble); }
    };
    testResult.addEventListener("click", () => { testResult.hidden = true; });
    testButton.addEventListener("click", async () => {
      testButton.disabled = true; showBubble(t("dockerTestRunning"), "running");
      try {
        const data = await api("/api/docker/test", { method: "POST", body: JSON.stringify({ endpoint: endpoint.value.trim().replace(/\/$/, ""), token: token.value, tls_fingerprint_sha256: fingerprint.value.trim() || null }) });
        if (data.ok) showBubble(t("dockerTestOk").replace("{host}", data.hostname || "-").replace("{version}", data.agent_version || "-").replace("{services}", data.services ?? 0).replace("{ms}", data.elapsed_ms ?? "-"), "ok");
        else showBubble(`${t("dockerTestFailed")}: ${data.error || "-"}`, "error");
      } catch (error) { showBubble(`${t("dockerTestFailed")}: ${error.message}`, "error"); }
      finally { testButton.disabled = false; }
    });
    // Collapsed: one row (state, name/ID, endpoint, transport security, status, Enabled).
    // Expanded: provisioning, diagnostics and four sections holding every field.
    const section = (number, key, cls) => { const box = el("section", undefined, `location-card docker-agent-section ${cls}`), heading = el("h4", undefined, "location-card-title"), grid = el("div", undefined, "field-grid docker-agent-grid"); heading.append(el("span", number, "location-step"), el("span", t(key))); box.append(heading, grid); return [box, grid]; };
    const [connectionBox, connectionGrid] = section("1", "dockerAgentSectionConnection", "docker-agent-connection");
    const [authBox, authGrid] = section("2", "dockerAgentSectionAuth", "docker-agent-auth");
    const [domainBox, domainGrid] = section("3", "dockerAgentSectionDomains", "docker-agent-domain-section");
    const [publishBox, publishGrid] = section("4", "dockerAgentSectionPublish", "docker-agent-publish");
    const idField = labeled("dockerAgentId", id);
    connectionGrid.append(labeled("dockerAgentName", name), idField, labeled("dockerAgentEndpoint", endpoint, t("dockerAgentEndpointHelp")), labeled("dockerPollInterval", poll, t("dockerPollIntervalHelp")));
    const security = el("div", undefined, "docker-agent-security"), secBadge = el("span", "", "pill docker-agent-security-badge"), secHint = el("span", "", "fine docker-agent-security-hint"); security.append(secBadge, secHint);
    authGrid.append(labeled("dockerAgentToken", token), labeled("dockerTlsFingerprint", fingerprint, t("dockerTlsFingerprintHelp")), security);
    domainGrid.append(domainsField, certificateField);
    const listenerField = el("div", undefined, "docker-agent-listener-field"); listenerField.append(el("span", t("dockerListeners"), "docker-agent-field-label"));
    const listenerControl = window.rustProxyIntegrations.bindings(listenerField, value.listener_ids || [], !agent); listenerField.querySelector(".listener-choices")?.classList.add("docker-agent-listener-choices"); row._readListeners = listenerControl.read;
    publishGrid.append(listenerField, labeled("dockerDefaultTarget", target.node, t("dockerDefaultTargetHelp")), defaultAclField, labelField);
    const diagnostics = el("div", undefined, "docker-agent-diagnostics"); diagnostics.dataset.agentId = agent?.id || ""; renderAgentDiagnostics(diagnostics);
    const summary = el("summary", undefined, "location-summary docker-agent-summary-row");
    const sumState = el("span", undefined, `loc-state ${state?.ok ? "is-ok" : state ? "is-bad" : "is-unknown"}`), sumTitle = el("span", undefined, "docker-agent-summary-title"), sumEndpoint = el("span", value.endpoint || "-", "loc-path docker-agent-summary-endpoint"), sumSecurity = el("span", "", "pill docker-agent-summary-security"), sumBadges = el("span", undefined, "docker-agent-summary-badges");
    const sumId = el("code", value.id || "", "docker-agent-summary-id"); sumTitle.append(titleText, sumId);
    sumBadges.append(stateBadge, enabledLabel); summary.append(sumState, sumTitle, sumEndpoint, sumSecurity, sumBadges);
    title.remove(); head.remove();
    const body = el("div", undefined, "location-body docker-agent-body"), sections = el("div", undefined, "location-cards docker-agent-sections");
    sections.append(connectionBox, authBox, domainBox, publishBox);
    const footer = el("div", undefined, "redirect-rule-actions docker-agent-actions"); actions.replaceChildren(testWrap, remove); footer.append(actions);
    body.append(provision, diagnostics, sections, footer);
    row.append(summary, body);
    row.addEventListener("invalid", () => { row.open = true; }, true);
    const syncSummary = () => { sumEndpoint.textContent = endpoint.value.trim() || "-"; sumId.textContent = id.value.trim(); };
    endpoint.addEventListener("input", () => { updateSecurityBadge(row); syncSummary(); }); fingerprint.addEventListener("input", () => updateSecurityBadge(row)); id.addEventListener("input", syncSummary); updateSecurityBadge(row);
    window.rustProxyAutoId.attach(id, { elements: [name], taken: () => [...(cfg().agents || []).map(item => item.id), ...[...document.querySelectorAll("#docker-agent-settings-list .docker-agent-id")].filter(node => node !== id).map(node => node.value.trim())].filter(Boolean) });
    return row;
  }
  function renderSettings() {
    const target = $("docker-agent-settings-list"); if (!target || !envelope) return;
    if (settingsDirty.has("docker-agents-form")) { renderSettingsDiagnostics(); return; }
    const openRows = new Set([...target.querySelectorAll(".docker-agent-settings[open]")].map(row => row.dataset.originalId).filter(Boolean));
    target.replaceChildren(...(cfg().agents || []).map(agent => { const row = agentSettingsRow(agent); if (openRows.has(agent.id)) row.open = true; return row; })); if (!target.children.length) target.append(el("p", t("dockerNoAgents"), "empty"));
    renderAlertSettings();
    if (!settingsObservationsRequested && authenticated && (cfg().agents || []).length) { settingsObservationsRequested = true; void refresh(false); }
  }
  let settingsObservationsRequested = false;
  const ALERT_DEFAULTS = { enabled: true, disk_percent: 90, memory_percent: 95, load_per_cpu: 2, service_missing: true, container_unhealthy: true };
  function renderAlertSettings() {
    const holder = $("docker-alert-settings"); if (!holder || !envelope) return;
    const value = { ...ALERT_DEFAULTS, ...(cfg().alerts || {}) }, box = el("details", undefined, "docker-alert-editor"), summary = el("summary");
    summary.append(el("span", t("dockerAlertSettings")), el("small", t("dockerAlertSettingsHelp"), "fine")); box.append(summary);
    const grid = el("div", undefined, "field-grid docker-alert-grid"), check = (cls, checked) => { const node = input("", "checkbox", cls); node.checked = checked; return node; };
    const num = (cls, val, min, max, step = 1) => { const node = input(val, "number", cls); node.min = min; node.max = max; node.step = step; node.required = true; return node; };
    grid.append(checkboxField("dockerAlertEnabled", check("docker-alert-enabled switch", value.enabled !== false)),
      labeled("dockerAlertDisk", num("docker-alert-disk", value.disk_percent, 50, 100)),
      labeled("dockerAlertMemory", num("docker-alert-memory", value.memory_percent, 50, 100)),
      labeled("dockerAlertLoad", num("docker-alert-load", value.load_per_cpu, 0.1, 64, 0.1)),
      checkboxField("dockerAlertServiceMissing", check("docker-alert-missing switch", value.service_missing !== false)),
      checkboxField("dockerAlertUnhealthy", check("docker-alert-unhealthy switch", value.container_unhealthy !== false)));
    box.append(grid); holder.replaceChildren(box);
  }
  function collectAlertSettings() {
    const holder = $("docker-alert-settings"); if (!holder?.querySelector(".docker-alert-grid")) return structuredClone(cfg().alerts || ALERT_DEFAULTS);
    const n = cls => Number(holder.querySelector(cls).value);
    return { enabled: holder.querySelector(".docker-alert-enabled").checked, disk_percent: n(".docker-alert-disk"), memory_percent: n(".docker-alert-memory"), load_per_cpu: n(".docker-alert-load"), service_missing: holder.querySelector(".docker-alert-missing").checked, container_unhealthy: holder.querySelector(".docker-alert-unhealthy").checked };
  }
  function collectSettings() {
    const rows = [...$("docker-agent-settings-list").querySelectorAll(".docker-agent-settings")];
    return {
      alerts: collectAlertSettings(),
      agents: rows.map(row => {
        const listenerIds = row._readListeners?.() || []; if (!listenerIds.length) throw fieldError(row.querySelector(".docker-agent-listener-choices") || row, t("dockerListenersRequired"));
        const domains = row._domains.read(); if (!domains.length) { row._domains.querySelector("details").open = true; throw fieldError(row._domains.querySelector(".acl-picker-search") || row, t("dockerDomainsRequired")); }
        const certificateIds = row.querySelector(".docker-agent-certificate-mode").value === "selected" ? row._certificates.read() : [];
        if (row.querySelector(".docker-agent-certificate-mode").value === "selected" && !certificateIds.length) throw fieldError(row.querySelector(".docker-agent-certificate-mode"), t("dockerCertificatesRequired"));
        const assignments = structuredClone(row._assignments || []);
        for (const assignment of assignments) if (assignment.domain && !domains.includes(cleanDomain(assignment.domain))) assignment.domain = domains[0];
        return {
          id: row.querySelector(".docker-agent-id").value.trim(), name: row.querySelector(".docker-agent-name").value.trim(), enabled: row.querySelector(".docker-agent-enabled").checked,
          endpoint: row.querySelector(".docker-agent-endpoint").value.trim().replace(/\/$/, ""), token: row.querySelector(".docker-agent-token").value,
          tls_fingerprint_sha256: row.querySelector(".docker-agent-fingerprint").value.trim() || null, domains,
          poll_interval_seconds: Number(row.querySelector(".docker-agent-poll").value), label_publish: row.querySelector(".docker-agent-label-publish").checked, certificate_ids: certificateIds, acl_profile_id: null, acl_profile_ids: readProfileChoices(row, ".docker-agent-acl-profile"), default_target_ip: row._readTarget(),
          listener_ids: listenerIds, assignments
        };
      })
    };
  }

  function runtimeFor(agentId, serviceKey) { const route = poolRoutes.find(item => item.agent_id === agentId && item.service_key === serviceKey); return route ? poolIndex.get(route.pool_id) : null; }
  function healthStatus(runtime, assignment, stale) {
    if (stale) return { key: "dockerBackendMissing", cls: "warn" }; if (!assignment || assignment.enabled === false) return { key: "dockerBackendNotActive", cls: "" }; if (!runtime) return { key: "dockerBackendChecking", cls: "" };
    const member = runtime.members?.[0]; if (!member) return { key: "dockerBackendChecking", cls: "" }; if (runtime.health_mode === "off") return { key: "dockerBackendHealthOff", cls: "" };
    const map = { up: "dockerBackendUp", down: "dockerBackendDown", checking: "dockerBackendChecking", draining: "dockerBackendDraining", disabled: "dockerBackendNotActive" };
    return { key: map[member.status] || "dockerBackendChecking", cls: member.status === "up" ? "live" : member.status === "down" ? "danger" : "" };
  }
  function runtimeSummary(runtime, assignment, stale) {
    const wrap = el("div", undefined, "docker-runtime"), status = healthStatus(runtime, assignment, stale); wrap.append(el("span", t(status.key), `pill ${status.cls}`.trim()));
    const member = runtime?.members?.[0]; if (!member) { wrap.append(el("span", t("dockerBackendNoMetrics"), "fine")); return wrap; }
    const latency = Number(member.latency_ms || member.ewma_latency_ms || 0), metrics = [`${t("dockerHealthLatency")}: ${latency > 0 ? `${latency.toFixed(1)} ms` : "-"}`, `${t("dockerHealthResult")}: ${member.last_result || "-"}`, `${t("dockerHealthRequests")}: ${Number(member.requests || 0).toLocaleString()}`, `${t("dockerHealthErrors")}: ${Number(member.errors || 0).toLocaleString()}`, `${t("dockerHealthActive")}: ${Number(member.active || 0).toLocaleString()}`];
    wrap.append(el("span", metrics.join(" · "), "fine")); return wrap;
  }
  function syncMetricsToggle() {
    const control = $("docker-metrics-toggle-all"); if (!control) return;
    const sections = [...document.querySelectorAll("#docker-discovery-list .docker-service-metrics")];
    const allOpen = sections.length > 0 && sections.every(section => section.open);
    const key = allOpen ? "dockerCollapseAllMetrics" : "dockerExpandAllMetrics";
    control.disabled = sections.length === 0; control.dataset.i18n = key; control.textContent = t(key);
    control.setAttribute("aria-expanded", String(allOpen));
  }
  // Only statistics sections near the viewport are redrawn on live updates;
  // a section scrolled into view is refreshed right away.
  let metricsFrame = 0;
  const metricsObserver = typeof IntersectionObserver === "function" ? new IntersectionObserver(entries => {
    let revealed = false;
    for (const entry of entries) { const wasOut = entry.target.dockerInView === false; entry.target.dockerInView = entry.isIntersecting; if (entry.isIntersecting && wasOut) revealed = true; }
    if (revealed && !metricsFrame) metricsFrame = requestAnimationFrame(() => { metricsFrame = 0; renderDockerMetrics(); });
  }, { rootMargin: "300px 0px" }) : null;
  function statisticsSection(agent, serviceKey) {
    const section = el("details", undefined, "docker-service-editor docker-service-metrics");
    section.dataset.viewKey = viewKey(agent.id, serviceKey);
    section.dataset.agentId = agent.id; section.dataset.serviceKey = serviceKey;
    section.open = !collapsedMetrics.has(section.dataset.viewKey);
    const summary = el("summary"); summary.append(el("span", t("dockerTrafficStatistics"))); section.append(summary);
    const grid = el("div", undefined, "vhost-live-grid"), fields = {};
    for (const key of ["status", "vhRequests", "vhActive", "vhErrors", "vhLatency", "vhTraffic"]) {
      const item = el("div", undefined, "vhost-live-metric"), value = el("strong", "-");
      item.append(el("span", t(key)), value); fields[key] = value; grid.append(item);
    }
    section.append(grid);
    const chart = el("div", undefined, "vhost-chart"), head = el("div", undefined, "vhost-chart-head");
    const chartValue = el("span", "-", "fine"); head.append(el("span", t("vhLifetimeChart"), "small-label"), chartValue); chart.append(head);
    const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
    svg.setAttribute("viewBox", "0 0 320 54"); svg.setAttribute("preserveAspectRatio", "none"); svg.setAttribute("aria-label", t("vhLifetimeChart"));
    const line = document.createElementNS("http://www.w3.org/2000/svg", "polyline"); line.setAttribute("class", "vhost-chart-line");
    svg.append(line); chart.append(svg); section.append(chart);
    section.dockerMetricView = { fields, chartValue, line }; metricsObserver?.observe(section);
    section.addEventListener("toggle", () => {
      if (section.open) collapsedMetrics.delete(section.dataset.viewKey);
      else collapsedMetrics.add(section.dataset.viewKey);
      syncMetricsToggle(); if (section.open) renderDockerMetrics();
    });
    return section;
  }
  function renderDockerMetrics(status = latestStatus) {
    const observed = status?.vhost_metrics || {};
    const livePools = new Map((status?.backend_pools || []).map(pool => [pool.id, pool]));
    const now = performance.now();
    for (const route of poolRoutes) {
      const value = observed[route.pool_id]; if (!value) continue;
      const history = metricHistory.get(route.pool_id) || { last: null, points: [], bucketSize: 1, pendingSum: 0, pendingCount: 0 };
      if (history.snapshot !== value) {
        const requests = Number(value.requests), transferred = Number(value.bytes_in) + Number(value.bytes_out);
        const sample = rustProxyRateSampling.difference(history.last, [requests, transferred], now, rustProxyRateSampling.cadence("overview_seconds"));
        history.paused = history.last !== null && sample.deltas === null;
        history.last = sample.next; history.rate = sample.deltas ? sample.deltas[0] / sample.seconds : 0;
        history.traffic = sample.deltas ? sample.deltas[1] / sample.seconds : 0;
        if (!history.paused) {
          history.pendingSum += history.rate; history.pendingCount += 1;
          if (history.pendingCount >= history.bucketSize) { history.points.push(history.pendingSum / history.pendingCount); history.pendingSum = 0; history.pendingCount = 0; }
        }
        if (history.points.length >= 120) {
          const compacted = []; for (let i = 0; i < history.points.length; i += 2) compacted.push((history.points[i] + history.points[i + 1]) / 2);
          history.points = compacted; history.bucketSize *= 2;
        }
        history.snapshot = value; history.metrics = value; metricHistory.set(route.pool_id, history);
      }
    }
    // History is sampled always; the DOM is touched only for open sections of
    // the visible panel (a section is refreshed when it is opened).
    if (typeof currentPanel !== "undefined" && currentPanel !== "docker-vhosts") return;
    for (const section of document.querySelectorAll("#docker-discovery-list .docker-service-metrics")) {
      if (!section.open || section.dockerInView === false) continue;
      const [agentId, serviceKey] = [section.dataset.agentId, section.dataset.serviceKey];
      const route = poolRoutes.find(item => item.agent_id === agentId && item.service_key === serviceKey);
      const history = route && metricHistory.get(route.pool_id), metrics = history?.metrics;
      const view = section.dockerMetricView, runtime = route && (livePools.get(route.pool_id) || poolIndex.get(route.pool_id)), members = runtime?.members || [];
      view.fields.status.textContent = !runtime || !members.length ? "-" : runtime.health_mode === "off" ? t("vhHealthDisabled") : `${members.filter(member => member.status === "up").length}/${members.length} ${t("vhUp")}`;
      view.fields.vhRequests.textContent = metrics ? fmt(metrics.requests) : "-";
      view.fields.vhActive.textContent = metrics ? fmt(metrics.active) : "-";
      view.fields.vhErrors.textContent = metrics ? fmt(metrics.errors) : "-";
      view.fields.vhLatency.textContent = Number(metrics?.ewma_latency_ms) > 0 ? `${fmt(metrics.ewma_latency_ms, 1)} ms` : "-";
      view.fields.vhTraffic.textContent = !history || history.paused ? "-" : `${rateBytes(history.traffic)}/s`;
      if (!history) {
        view.chartValue.textContent = "-"; view.chartValue.removeAttribute("title");
        view.line.setAttribute("points", ""); view.line.parentNode?.setAttribute("aria-label", t("vhLifetimeChart"));
        continue;
      }
      const data = history.pendingCount ? [...history.points, history.pendingSum / history.pendingCount] : history.points;
      const plot = window.rustProxyChartScale.liveRate(data);
      view.line.setAttribute("points", plot.points);
      window.rustProxyChartScale.axes(view.line, plot.scale, "rate", data.length,
        { top: 6 / 54, bottom: 50 / 54, clipped: plot.clipped });
      const scaleHint = `${t("vhChartAdaptiveScale")}: 0–${plot.scale.toFixed(1)} ${t("vhReqPerSecond")}${plot.clipped ? ` · ${t("vhChartClippedPeak")}` : ""}`;
      view.line.parentNode?.setAttribute("aria-label", `${t("vhLifetimeChart")} · ${scaleHint}`);
      view.chartValue.textContent = `${history.paused ? "-" : history.rate.toFixed(1)} ${t("vhReqPerSecond")} · ${t("vhPeak")} ${plot.peak.toFixed(1)}`;
      view.chartValue.title = scaleHint;
    }
  }
  function selectHealthMode(value) { const control = el("select", undefined, "docker-health-mode"); for (const [name, key] of [["http", "dockerHealthHttp"], ["tcp", "dockerHealthTcp"], ["off", "dockerHealthOff"]]) { const option = el("option", t(key)); option.value = name; control.append(option); } control.value = value; return control; }
  function numberInput(value, cls, min, max, optional = false) { const node = input(value ?? "", "number", cls); node.min = min; node.max = max; if (!optional) node.required = true; return node; }
  function syncHealthFields(details) { const http = details.querySelector(".docker-health-mode")?.value === "http"; details.querySelectorAll("[data-http-only]").forEach(node => node.hidden = !http); }
  function healthEditor(assignment) {
    const health = { ...defaultHealth(), ...(assignment?.health_check || {}) }, details = el("details", undefined, "docker-health-editor"), summary = el("summary"); summary.append(el("span", t("dockerHealthCheck")), el("small", t("dockerHealthSummary"), "fine")); details.append(summary);
    const grid = el("div", undefined, "field-grid docker-health-grid"), mode = selectHealthMode(health.mode || "tcp"), path = input(health.path || "/", "text", "docker-health-path"), host = input(health.host || "", "text", "docker-health-host"); path.maxLength = 1024; host.maxLength = 253; host.placeholder = t("dockerHealthHostAuto");
    const interval = numberInput(health.interval_ms, "docker-health-interval", 250, 300000), timeout = numberInput(health.timeout_ms, "docker-health-timeout", 50, 60000), slow = numberInput(health.slow_response_ms, "docker-health-slow", 0, 60000), fall = numberInput(health.fall, "docker-health-fall", 1, 20), rise = numberInput(health.rise, "docker-health-rise", 1, 20), statusMin = numberInput(health.expected_status_min, "docker-health-status-min", 100, 599), statusMax = numberInput(health.expected_status_max, "docker-health-status-max", 100, 599);
    const httpFields = [labeled("dockerHealthPath", path), labeled("dockerHealthHost", host), labeled("dockerHealthStatusMin", statusMin), labeled("dockerHealthStatusMax", statusMax)]; httpFields.forEach(node => node.dataset.httpOnly = "1");
    grid.append(labeled("dockerHealthMode", mode), ...httpFields, labeled("dockerHealthInterval", interval), labeled("dockerHealthTimeout", timeout), labeled("dockerHealthSlow", slow), labeled("dockerHealthFall", fall), labeled("dockerHealthRise", rise)); details.append(grid); mode.addEventListener("change", () => syncHealthFields(details)); syncHealthFields(details); return details;
  }
  function passiveHealthEditor(assignment) {
    const passive = { ...defaultPassiveHealth(), ...(assignment?.passive_health || {}) }, details = el("details", undefined, "docker-health-editor docker-passive-health-editor"), summary = el("summary");
    summary.append(el("span", t("dockerPassiveHealth")), el("small", t("dockerPassiveHealthSummary"), "fine")); details.append(summary);
    const grid = el("div", undefined, "field-grid docker-health-grid");
    const enabled = input("", "checkbox", "docker-passive-enabled switch"); enabled.checked = passive.enabled === true;
    const connect = input("", "checkbox", "docker-passive-connect switch"); connect.checked = passive.count_connect_errors !== false;
    const timeouts = input("", "checkbox", "docker-passive-timeouts switch"); timeouts.checked = passive.count_timeouts !== false;
    const io = input("", "checkbox", "docker-passive-io switch"); io.checked = passive.count_io_errors !== false;
    const http5xx = input("", "checkbox", "docker-passive-5xx switch"); http5xx.checked = passive.count_http_5xx !== false;
    const slow = input("", "checkbox", "docker-passive-slow switch"); slow.checked = passive.count_slow_responses === true;
    const fall = numberInput(passive.fall, "docker-passive-fall", 1, 20, true), rise = numberInput(passive.rise, "docker-passive-rise", 1, 20, true);
    const optional = [connect, timeouts, io, http5xx, slow, fall, rise];
    const optionalFields = [checkboxField("vhPassiveConnect", connect), checkboxField("vhPassiveTimeouts", timeouts), checkboxField("vhPassiveIo", io), checkboxField("vhPassive5xx", http5xx), checkboxField("vhPassiveSlow", slow), labeled("vhPassiveFall", fall), labeled("vhPassiveRise", rise)];
    const warning5xx = el("p", t("vhPassive5xxWarning"), "fine docker-passive-5xx-warning");
    const warningSlow = el("p", t("vhPassiveSlowWarning"), "fine docker-passive-slow-warning");
    grid.append(checkboxField("vhPassiveEnabled", enabled), ...optionalFields, warning5xx, warningSlow); details.append(grid);
    const sync = () => {
      optional.forEach(control => { control.disabled = !enabled.checked; });
      optionalFields.forEach(field => { field.hidden = !enabled.checked; });
      warning5xx.hidden = !enabled.checked || !http5xx.checked;
      warningSlow.hidden = !enabled.checked || !slow.checked;
    };
    enabled.addEventListener("change", sync); http5xx.addEventListener("change", sync); slow.addEventListener("change", sync); sync(); return details;
  }
  function collectPassiveHealth(row) {
    const optional = cls => { const value = row.querySelector(cls)?.value?.trim() || ""; return value === "" ? null : Number(value); };
    return {
      enabled: row.querySelector(".docker-passive-enabled")?.checked === true,
      count_connect_errors: row.querySelector(".docker-passive-connect")?.checked !== false,
      count_timeouts: row.querySelector(".docker-passive-timeouts")?.checked !== false,
      count_io_errors: row.querySelector(".docker-passive-io")?.checked !== false,
      count_http_5xx: row.querySelector(".docker-passive-5xx")?.checked !== false,
      count_slow_responses: row.querySelector(".docker-passive-slow")?.checked === true,
      fall: optional(".docker-passive-fall"),
      rise: optional(".docker-passive-rise")
    };
  }
  function aclEditor(assignment, agent) {
    const details = el("details", undefined, "docker-acl-editor"), summary = el("summary"), state = el("small", "", "fine"); summary.append(el("span", t("dockerAccessControl")), state); details.append(summary);
    const profiles = envelope?.config?.acl_profiles || [], nameOf = id => profiles.find(item => item.id === id)?.name || id;
    const inheritedProfiles = selectedProfileIds(agent), explicit = selectedProfileIds(assignment), inherit = assignment?.inherit_acl_profiles !== false;
    const grid = el("div", undefined, "field-grid docker-acl-grid"), profile = profileChoices(explicit.length ? explicit : inherit ? inheritedProfiles : [], "docker-acl-profile");
    details._inheritedProfiles = inheritedProfiles;
    const help = el("small", "", "fine"), profileControl = el("div", undefined, "docker-field docker-profile-field");
    profileControl.append(el("span", t("dockerAclProfile")), profile, help, profileWarning(profile, 0));
    const publicAccess = input("", "checkbox", "docker-acl-public switch"); publicAccess.checked = !explicit.length && !inherit && !assignment?.acl;
    const publicLabel = checkboxField("dockerAclPublic", publicAccess); publicLabel.append(el("small", t("dockerAclPublicHelp"), "fine"));
    const inline = input("", "checkbox", "docker-acl-inline switch"); inline.checked = !!assignment?.acl; const inlineLabel = checkboxField("dockerAclInline", inline); inlineLabel.classList.add("docker-acl-inline-row");
    const defaultAction = el("select", undefined, "docker-acl-default"); for (const value of ["deny", "allow"]) { const option = el("option", t(value)); option.value = value; defaultAction.append(option); } defaultAction.value = assignment?.acl?.default || "deny";
    const rules = document.createElement("textarea"); rules.className = "docker-acl-rules"; rules.rows = 4; rules.maxLength = 32768; rules.spellcheck = false; rules.value = rulesText(assignment?.acl); rules.placeholder = "allow 10.0.0.0/8\ndeny 0.0.0.0/0";
    const sameSet = (a, b) => a.length === b.length && a.every(id => b.includes(id));
    const sync = () => {
      const open = !publicAccess.checked, picked = window.rustProxyAclPicker.read(profile);
      profile.setDisabled?.(!open); profile.classList.toggle("is-disabled", !open); inline.disabled = !open; if (!open) inline.checked = false;
      defaultAction.disabled = !open || !inline.checked; rules.disabled = !open || !inline.checked;
      const inheritedText = inheritedProfiles.map(nameOf).join(", ");
      help.textContent = !inheritedProfiles.length ? t("dockerAclProfileNone")
        : sameSet(picked, inheritedProfiles) ? t("dockerAclInheritedActive").replace("{profiles}", inheritedText)
          : t("dockerAclInheritedOverridden").replace("{profiles}", inheritedText);
      state.textContent = publicAccess.checked ? t("dockerAclStatePublic")
        : picked.length ? `${t("dockerAclStateProfiles")}: ${picked.map(nameOf).join(", ")}${inline.checked ? ` + ${t("dockerAclStateInline")}` : ""}`
          : inline.checked ? t("dockerAclStateInline") : t("dockerAclStateNone");
    };
    publicAccess.addEventListener("change", () => { if (publicAccess.checked) profile.select?.([]); else if (!window.rustProxyAclPicker.read(profile).length) profile.select?.(inheritedProfiles); sync(); });
    inline.addEventListener("change", sync); profile.addEventListener("change", sync); sync();
    grid.append(publicLabel, profileControl, inlineLabel, labeled("dockerAclDefault", defaultAction), labeled("dockerAclRules", rules, t("dockerAclHelp"))); details.append(grid); return details;
  }
  function collectAcl(row) {
    const editor = row.querySelector(".docker-acl-editor"), inherited = editor?._inheritedProfiles || [];
    const picked = readProfileChoices(row, ".docker-acl-profile"), isPublic = row.querySelector(".docker-acl-public")?.checked === true;
    if (isPublic) return { acl_profile_ids: [], inherit_acl_profiles: false };
    if (inherited.length && picked.length === inherited.length && picked.every(id => inherited.includes(id))) return { acl_profile_ids: [], inherit_acl_profiles: true };
    if (!picked.length) return { acl_profile_ids: [], inherit_acl_profiles: !inherited.length };
    return { acl_profile_ids: picked, inherit_acl_profiles: true };
  }
  function cacheEditor(assignment, agent, key, enabled, testHost) {
    const details = el("details", undefined, "docker-cache-editor"), summary = el("summary"); summary.append(el("span", t("dockerCacheSettings")), el("small", t("dockerCacheSettingsHelp"), "fine")); details.append(summary);
    const grid = el("div", undefined, "field-grid docker-cache-grid");
    const ttl = input(assignment?.cache_default_ttl_seconds ?? "", "number", "docker-cache-ttl"); ttl.min = 0; ttl.max = 31536000; ttl.placeholder = String(envelope?.config?.cache?.default_ttl_seconds ?? "");
    grid.append(labeled("dockerCacheTtl", ttl, t("dockerCacheTtlHelp")));
    const vhostId = poolRoutes.find(item => item.agent_id === agent.id && item.service_key === key)?.pool_id || "";
    const rules = window.rustProxyCacheRules?.create?.({ scope: "vhost", vhostId, rules: assignment?.cache_rules || [], ignoreGlobal: assignment?.cache_ignore_global_rules === true, ignoreId: "", autoLoadHits: false, testHost });
    if (rules?.node) { rules.node.classList.add("docker-cache-rules"); details._rules = rules; }
    details.append(grid); if (rules?.node) details.append(rules.node);
    details.addEventListener("toggle", () => { if (details.open && !details.hidden) void rules?.refreshHits?.(); });
    const sync = () => { details.hidden = !enabled.checked; }; enabled.addEventListener("change", sync); sync();
    return details;
  }
  function collectCache(row) {
    const details = row.querySelector(".docker-cache-editor"), ttl = row.querySelector(".docker-cache-ttl")?.value.trim();
    return {
      cache_default_ttl_seconds: ttl === "" || ttl === undefined ? null : Number(ttl),
      cache_rules: details?._rules?.read?.() || [],
      cache_ignore_global_rules: details?._rules?.ignoreGlobal?.() === true,
    };
  }
  function selectFrom(values, current, cls) { const control = el("select", undefined, cls); for (const [value, key] of values) { const option = el("option", t(key)); option.value = value; control.append(option); } control.value = current; return control; }
  function basicAuthControls(assignment) {
    const basic = assignment?.basic_auth || {}, enabled = input("", "checkbox", "docker-basic-enabled switch"); enabled.checked = basic.enabled === true;
    const realm = input(basic.realm || "Restricted", "text", "docker-basic-realm"); realm.maxLength = 128;
    const requireTls = input("", "checkbox", "docker-basic-tls switch"); requireTls.checked = basic.require_tls !== false;
    const forward = input("", "checkbox", "docker-basic-forward switch"); forward.checked = basic.forward_credentials === true;
    const users = el("div", undefined, "docker-basic-users docker-wide-field");
    const addRow = (user = {}) => {
      if (users.children.length >= 64) { toast(t("basic.too_many_users"), true); return; }
      const row = el("div", undefined, "docker-basic-user"), name = input(user.username || "", "text", "docker-basic-username"), password = input("", "password", "docker-basic-password");
      name.maxLength = 128; name.placeholder = t("username"); name.autocomplete = "off"; password.maxLength = 128; password.autocomplete = "new-password"; password.placeholder = user.password_hash ? t("basicKeepPassword") : t("basicPassword");
      const state = el("small", t(user.password_hash ? "basicHashSaved" : "basicHashRequired"), "fine"), remove = el("button", t("remove"), "quiet"); remove.type = "button";
      remove.addEventListener("click", () => { row.remove(); users.dispatchEvent(new Event("change", { bubbles: true })); });
      row.userHash = user.password_hash || ""; row._state = state; row.append(name, password, state, remove); users.append(row);
    };
    for (const user of basic.users || []) addRow(user);
    const add = el("button", t("basicAddUser"), "outline docker-basic-add"); add.type = "button"; add.addEventListener("click", () => { addRow(); users.dispatchEvent(new Event("change", { bubbles: true })); });
    const fields = [checkboxField("dockerBasicEnabled", enabled), labeled("basicRealm", realm), checkboxField("basicRequireTls", requireTls), checkboxField("basicForward", forward), users, add, el("p", t("dockerBasicHelp"), "fine docker-wide-field")];
    const sync = () => { for (const control of [realm, requireTls, forward, add, ...users.querySelectorAll("input, button")]) control.disabled = !enabled.checked; };
    enabled.addEventListener("change", sync); users.addEventListener("change", sync); sync();
    return { fields, enabled, count: () => users.children.length };
  }
  async function prepareBasicAuth(row) {
    if (row.querySelector(".docker-basic-enabled")?.checked !== true) return;
    for (const user of row.querySelectorAll(".docker-basic-user")) {
      const name = user.querySelector(".docker-basic-username").value.trim(), password = user.querySelector(".docker-basic-password");
      if (!name) throw new Error(t("basic.invalid_username"));
      if (!password.value) { if (!user.userHash) throw new Error(t("basicHashRequired")); continue; }
      const result = await api("/api/basic-auth/hash", { method: "POST", body: JSON.stringify({ username: name, password: password.value }) });
      user.userHash = result.password_hash; password.value = ""; password.placeholder = t("basicKeepPassword"); user._state.textContent = t("basicHashSaved");
    }
    if (!row.querySelector(".docker-basic-user")) throw new Error(t("basic.users_required"));
  }
  function collectBasicAuth(row) {
    const enabled = row.querySelector(".docker-basic-enabled")?.checked === true, users = [...row.querySelectorAll(".docker-basic-user")].map(user => ({ username: user.querySelector(".docker-basic-username").value.trim(), password_hash: user.userHash })).filter(user => user.username && user.password_hash);
    if (!enabled && !users.length) return null;
    return { enabled, realm: row.querySelector(".docker-basic-realm")?.value.trim() || "Restricted", require_tls: row.querySelector(".docker-basic-tls")?.checked === true, forward_credentials: row.querySelector(".docker-basic-forward")?.checked === true, users };
  }
  function securityEditor(assignment) {
    const details = el("details", undefined, "docker-security-editor"), summary = el("summary"), state = el("small", "", "fine"); summary.append(el("span", t("dockerSecurity")), state); details.append(summary);
    const grid = el("div", undefined, "field-grid docker-security-grid");
    const method = assignment?.method_policy || {}, methodMode = selectFrom([["off", "vhOff"], ["allow", "locationMethodAllow"], ["block", "locationMethodBlock"]], method.mode || "off", "docker-method-mode");
    const methodList = document.createElement("textarea"); methodList.className = "docker-method-list"; methodList.rows = 3; methodList.maxLength = 1024; methodList.value = (method.methods || []).join("\n");
    const methodListField = labeled("vhMethodList", methodList); methodListField.classList.add("docker-wide-field");
    const rate = assignment?.rate_limit || {}, access = rate.country_access || {};
    const rateEnabled = input("", "checkbox", "docker-rate-enabled switch"); rateEnabled.checked = rate.enabled === true;
    const requests = numberInput(rate.requests ?? 120, "docker-rate-requests", 1, 1000000), windowSeconds = numberInput(rate.window_seconds ?? 60, "docker-rate-window", 1, 3600), burst = numberInput(rate.burst ?? 30, "docker-rate-burst", 0, 1000000);
    const countryMode = selectFrom([["off", "vhOff"], ["block", "vhCountryBlock"], ["allow", "vhCountryAllow"]], access.mode || "off", "docker-country-mode");
    const countryList = document.createElement("textarea"); countryList.className = "docker-country-list"; countryList.rows = 2; countryList.maxLength = 1024; countryList.value = (access.countries || []).join("\n");
    const countryListField = labeled("vhCountryList", countryList, t("dockerCountryHelp")); countryListField.classList.add("docker-wide-field");
    const security = assignment?.security_headers || {}, hsts = security.hsts || {};
    const hstsEnabled = input("", "checkbox", "docker-hsts switch"); hstsEnabled.checked = hsts.enabled === true;
    const hstsAge = numberInput(hsts.max_age_seconds ?? 31536000, "docker-hsts-age", 0, 63072000), hstsSub = input("", "checkbox", "docker-hsts-sub switch"); hstsSub.checked = hsts.include_subdomains === true;
    const nosniff = input("", "checkbox", "docker-nosniff switch"); nosniff.checked = security.nosniff === true;
    const frame = selectFrom([["preserve", "vhPreserve"], ["deny", "vhDeny"], ["sameorigin", "vhSameorigin"]], security.frame_options || "preserve", "docker-frame");
    const referrer = input(security.referrer_policy || "", "text", "docker-referrer"); referrer.maxLength = 256; referrer.placeholder = "strict-origin-when-cross-origin";
    const cloudflare = input("", "checkbox", "docker-cloudflare-ip switch"); cloudflare.checked = assignment?.cloudflare_client_ip === true;
    const heading = key => el("h4", t(key), "docker-subheading"), basic = basicAuthControls(assignment);
    grid.append(heading("dockerBasicSection"), ...basic.fields,
      heading("vhTrafficMethodsSection"), labeled("vhMethodMode", methodMode), methodListField,
      heading("vhTrafficRateSection"), checkboxField("vhRateEnabled", rateEnabled), labeled("vhRateRequests", requests), labeled("vhRateWindow", windowSeconds), labeled("vhRateBurst", burst),
      heading("vhTrafficCountrySection"), labeled("vhCountryMode", countryMode), countryListField,
      heading("dockerSecurityHeaders"), checkboxField("vhHsts", hstsEnabled), labeled("vhHstsAge", hstsAge), checkboxField("vhHstsSub", hstsSub), checkboxField("vhNosniff", nosniff), labeled("vhFrame", frame), labeled("vhReferrer", referrer),
      heading("dockerClientIp"), checkboxField("vhCloudflareClientIp", cloudflare));
    details.append(grid);
    window.rustProxyMethodPicker?.attach(methodList);
    window.rustProxyCountryPicker?.attach(countryList);
    const sync = () => {
      methodList.disabled = methodMode.value === "off"; countryList.disabled = countryMode.value === "off";
      for (const control of [requests, windowSeconds, burst]) control.disabled = !rateEnabled.checked;
      for (const control of [hstsAge, hstsSub]) control.disabled = !hstsEnabled.checked;
      const parts = [];
      if (basic.enabled.checked) parts.push(`Basic Auth (${basic.count()})`);
      if (methodMode.value !== "off") parts.push(t("dockerMethodsShort"));
      if (rateEnabled.checked) parts.push(`${requests.value}/${windowSeconds.value}s`);
      if (countryMode.value !== "off") parts.push(t("dockerCountriesShort"));
      if (hstsEnabled.checked || nosniff.checked || frame.value !== "preserve" || referrer.value.trim()) parts.push(t("dockerHeadersShort"));
      state.textContent = parts.length ? parts.join(" · ") : t("dockerSecurityNone");
    };
    details.addEventListener("input", sync); details.addEventListener("change", sync); sync();
    return details;
  }
  function collectSecurity(row) {
    const q = cls => row.querySelector(cls), lines = value => String(value || "").split(/[\s,;]+/).map(item => item.trim().toUpperCase()).filter(Boolean);
    const methodMode = q(".docker-method-mode")?.value || "off", countryMode = q(".docker-country-mode")?.value || "off", rateEnabled = q(".docker-rate-enabled")?.checked === true;
    const countries = countryMode === "off" ? [] : lines(q(".docker-country-list")?.value);
    const rate = rateEnabled || countryMode !== "off" ? { enabled: rateEnabled, requests: Number(q(".docker-rate-requests").value), window_seconds: Number(q(".docker-rate-window").value), burst: Number(q(".docker-rate-burst").value), country_access: { mode: countryMode, countries } } : null;
    const hsts = q(".docker-hsts")?.checked === true, nosniff = q(".docker-nosniff")?.checked === true, frame = q(".docker-frame")?.value || "preserve", referrer = q(".docker-referrer")?.value.trim() || "";
    const security = hsts || nosniff || frame !== "preserve" || referrer ? { hsts: { enabled: hsts, max_age_seconds: Number(q(".docker-hsts-age").value), include_subdomains: q(".docker-hsts-sub")?.checked === true, preload: false }, nosniff, frame_options: frame, referrer_policy: referrer || null } : null;
    return {
      method_policy: { mode: methodMode, methods: methodMode === "off" ? [] : lines(q(".docker-method-list")?.value) },
      rate_limit: rate, security_headers: security,
      cloudflare_client_ip: q(".docker-cloudflare-ip")?.checked === true,
      basic_auth: collectBasicAuth(row),
    };
  }
  function diagnosticsEditor(assignment) {
    const details = el("details", undefined, "docker-diagnostics-editor"), summary = el("summary"), state = el("small", "", "fine"); summary.append(el("span", t("dockerDiagnostics")), state); details.append(summary);
    const grid = el("div", undefined, "field-grid docker-diagnostics-grid");
    const box = (cls, value) => { const node = input("", "checkbox", `${cls} switch`); node.checked = value === true; return node; };
    const timing = box("docker-timing-headers", assignment?.timing_headers), backend = box("docker-backend-header", assignment?.backend_header), backendTiming = box("docker-backend-timing-header", assignment?.backend_timing_header);
    grid.append(checkboxField("vhTimingHeaders", timing), checkboxField("vhBackendHeader", backend), checkboxField("vhBackendTimingHeader", backendTiming));
    details.append(grid);
    const sync = () => {
      const enabled = [[timing, "Server-Timing"], [backend, "X-RustProxy-Backend"], [backendTiming, "X-RustProxy-Backend-Time"]].filter(([control]) => control.checked).map(([, label]) => label);
      state.textContent = enabled.length ? enabled.join(" · ") : t("dockerDiagnosticsHelp");
    };
    details.addEventListener("change", sync); sync();
    return details;
  }
  // HTTP policies: an ordinary Docker service section, like Security or Proxy timeouts.
  function policyEditor(assignment, row) {
    const details = el("details", undefined, "docker-policy-editor"), summary = el("summary"), state = el("small", "", "fine");
    summary.append(el("span", t("policyTitle")), state); details.append(summary);
    let ruleCount = (assignment?.policy?.rules || []).length;
    const sync = () => {
      const rules = details.querySelector(".policy-visual:not([hidden]) .policy-rules");
      if (rules) ruleCount = rules.querySelectorAll(":scope > .policy-rule").length;
      state.textContent = ruleCount ? t("dockerPolicyRuleCount").replace("{count}", ruleCount) : t("dockerPolicyNone");
    };
    const policy = window.rustProxyPolicy.create({ value: assignment?.policy || {}, scope: "vhost", onChange: () => { row.classList.add("is-dirty"); sync(); } });
    details.append(policy.node); row._readPolicy = () => policy.read();
    details.addEventListener("input", sync); details.addEventListener("change", sync); sync();
    return details;
  }
  function collectDiagnostics(row) {
    const on = cls => row.querySelector(cls)?.checked === true;
    return { timing_headers: on(".docker-timing-headers"), backend_header: on(".docker-backend-header"), backend_timing_header: on(".docker-backend-timing-header") };
  }
  function timeoutEditor(assignment) {
    const value = { ...defaultProxyTimeouts(), ...(assignment?.proxy_timeouts || {}) }, details = el("details", undefined, "docker-timeout-editor"), summary = el("summary"); summary.append(el("span", t("dockerProxyTimeouts")), el("small", t("dockerProxyTimeoutsHelp"), "fine")); details.append(summary);
    const grid = el("div", undefined, "field-grid docker-timeout-grid");
    grid.append(labeled("vhProxyConnectTimeout", numberInput(value.connect_timeout_seconds ?? 10, "docker-proxy-connect", 1, 300)), labeled("vhProxyHeaderTimeout", numberInput(value.response_header_timeout_seconds ?? 120, "docker-proxy-header", 1, 86400)), labeled("vhProxyReadTimeout", numberInput(value.read_timeout_seconds ?? 60, "docker-proxy-read", 1, 86400)), labeled("vhProxySendTimeout", numberInput(value.send_timeout_seconds ?? 60, "docker-proxy-send", 1, 86400)));
    details.append(grid); return details;
  }
  function collectHealth(row) { const n = cls => Number(row.querySelector(cls).value); return { mode: row.querySelector(".docker-health-mode").value, path: row.querySelector(".docker-health-path").value.trim() || "/", host: row.querySelector(".docker-health-host").value.trim() || null, interval_ms: n(".docker-health-interval"), timeout_ms: n(".docker-health-timeout"), slow_response_ms: n(".docker-health-slow"), fall: n(".docker-health-fall"), rise: n(".docker-health-rise"), expected_status_min: n(".docker-health-status-min"), expected_status_max: n(".docker-health-status-max") }; }
  function collectAssignment(row) {
    const inline = row.querySelector(".docker-acl-inline")?.checked;
    return {
      service_key: row.dataset.key, hostname: row.querySelector(".docker-hostname").value.trim().toLowerCase().replace(/\.$/, ""), domain: row.querySelector(".docker-master-domain")?.value || null, aliases: row._readAliases?.() || [], target_ip: row.querySelector(".docker-target-ip").value || null,
      enabled: true, scheme: row.querySelector(".docker-scheme").value, preserve_host: row.querySelector(".docker-preserve-host").checked, force_ssl: row.querySelector(".docker-force-ssl").checked, websockets: row.querySelector(".docker-websockets").checked, http2_enabled: row.querySelector(".docker-http2-enabled").checked, http3_enabled: row.querySelector(".docker-http3-enabled").checked, cache_enabled: row.querySelector(".docker-cache-enabled").checked, transform_enabled: row.querySelector(".docker-transform-enabled").checked, compression_enabled: row.querySelector(".docker-compression-enabled").checked,
      compression_zstd: null, compression_br: null, compression_gzip: null, compression_deflate: null,
      acl_profile_id: null, ...collectAcl(row), ...collectCache(row), ...collectSecurity(row), ...collectDiagnostics(row),
      allow_certificate_mismatch: row.querySelector(".docker-cert-mismatch")?.checked === true,
      acl: inline && row.querySelector(".docker-acl-public")?.checked !== true ? { default: row.querySelector(".docker-acl-default").value, rules: parseRules(row.querySelector(".docker-acl-rules").value) } : null,
      proxy_timeouts: { connect_timeout_seconds: Number(row.querySelector(".docker-proxy-connect").value), response_header_timeout_seconds: Number(row.querySelector(".docker-proxy-header").value), read_timeout_seconds: Number(row.querySelector(".docker-proxy-read").value), send_timeout_seconds: Number(row.querySelector(".docker-proxy-send").value) },
      health_check: collectHealth(row), passive_health: collectPassiveHealth(row), policy: row._readPolicy?.() || {}
    };
  }
  async function saveAssignment(agentId, row, publish) {
    row._ensureEditor?.();
    const current = structuredClone(cfg()), agent = current.agents.find(item => item.id === agentId); if (!agent) return false;
    const index = (agent.assignments || []).findIndex(item => item.service_key === row.dataset.key);
    if (publish) {
      await prepareBasicAuth(row);
      const assignment = collectAssignment(row); if (!assignment.hostname) throw new Error(t("dockerHostnameRequired"));
      const domains = agentDomains(agent);
      if (!assignment.domain && !assignment.hostname.includes(".")) throw new Error(t("dockerDomainsRequired"));
      if (assignment.hostname.includes(".") && domains.length && !hostInDomains(assignment.hostname, domains)) throw new Error(t("dockerAliasOutsideDomains").replace("{host}", assignment.hostname).replace("{domains}", domains.join(", ")));
      const previous = index >= 0 ? agent.assignments[index] : null;
      const consentNames = item => JSON.stringify([item?.hostname || "", ...(item?.aliases || [])].map(v => v.toLowerCase().replace(/\.$/, "")).sort());
      if (assignment.allow_certificate_mismatch && (!previous?.allow_certificate_mismatch || consentNames(assignment) !== consentNames(previous)) && !(await appConfirm(t("dockerCertMismatchConfirm"), { danger: true }))) return false;
      if (index >= 0) agent.assignments[index] = assignment; else agent.assignments.push(assignment);
    }
    else if (row.dataset.fromLabels === "1") { const assignment = { ...collectAssignment(row), enabled: false }; if (index >= 0) agent.assignments[index] = assignment; else agent.assignments.push(assignment); }
    else if (index >= 0) agent.assignments.splice(index, 1);
    const saved = await saveSection("docker-agents", current); if (saved) row.classList.remove("is-dirty"); return saved;
  }

  function shortUptime(started) {
    const since = Date.parse(started || ""); if (!Number.isFinite(since)) return "";
    let seconds = Math.max(0, Math.floor((Date.now() - since) / 1000)); const days = Math.floor(seconds / 86400); seconds %= 86400; const hours = Math.floor(seconds / 3600), minutes = Math.floor(seconds % 3600 / 60);
    return days ? `${days}d ${hours}h` : hours ? `${hours}h ${minutes}m` : `${minutes}m`;
  }
  function containerChip(label, value, cls = "", ratio = null) {
    const chip = el("span", undefined, `docker-container-chip ${cls}`.trim()); chip.append(el("span", label, "docker-container-chip-label"), el("b", value));
    if (ratio != null) { const bar = el("span", undefined, "docker-container-chip-bar"), fill = el("i"); const pct = Math.max(0, Math.min(100, ratio * 100)); fill.style.width = `${pct.toFixed(1)}%`; if (pct >= 90) chip.classList.add("is-danger"); else if (pct >= 75) chip.classList.add("is-warn"); bar.append(fill); chip.append(bar); }
    return chip;
  }
  function containerStateLine(container) {
    const line = el("span", undefined, "docker-container-state"), state = String(container.state || "");
    if (state) {
      const stateCls = state === "running" ? "live" : ["restarting", "exited", "dead", "removing"].includes(state) ? "danger" : "warn";
      const pill = el("span", state, `pill docker-container-pill ${stateCls}`); const uptime = state === "running" ? shortUptime(container.started_at) : "";
      if (uptime) pill.append(el("small", ` ${uptime}`, "docker-container-uptime"));
      if (container.started_at) pill.title = `${t("dockerContainerStarted")}: ${new Date(container.started_at).toLocaleString()}`;
      line.append(pill);
    }
    if (container.health) {
      const healthText = { healthy: t("dockerContainerHealthy"), unhealthy: t("dockerContainerUnhealthy"), starting: t("dockerContainerHealthStarting"), none: t("dockerContainerNoHealthcheck") }[container.health] || container.health;
      const healthCls = { healthy: "live", unhealthy: "danger", starting: "warn" }[container.health] || "muted";
      const pill = el("span", healthText, `pill docker-container-pill docker-container-health ${healthCls}`); if (container.health === "none") pill.title = t("dockerContainerNoHealthcheckHelp"); line.append(pill);
    }
    if (container.cpu_percent != null) { const cpu = Number(container.cpu_percent); line.append(containerChip("CPU", `${cpu.toFixed(1)}%`, "", cpu / 100)); }
    if (container.memory_bytes != null) { const used = Number(container.memory_bytes), limit = Number(container.memory_limit_bytes || 0); const chip = containerChip("RAM", bytes(used), "", limit ? used / limit : null); if (limit) chip.title = `${bytes(used)} / ${bytes(limit)} (${percent(used, limit).toFixed(1)}%)`; line.append(chip); }
    if (container.restart_count != null) { const restarts = Number(container.restart_count); const chip = containerChip(t("dockerContainerRestarts"), fmt(restarts), restarts > 0 ? "is-warn" : ""); line.append(chip); }
    return line;
  }
  function assignmentRow(agent, inventory, service, assignment, stale = false) {
    const key = assignment?.service_key || service.key, row = el("article", undefined, "docker-service-row"); row.dataset.key = key; row.dataset.viewKey = viewKey(agent.id, key); if (assignment?.from_labels) row.dataset.fromLabels = "1";
    const runtime = runtimeFor(agent.id, key), member = runtime?.members?.[0], technicalName = service?.technical_name || assignment?.service_key || "";
    row.dockerSort = {
      service: technicalName.toLowerCase(), hostname: String(assignment?.hostname || service?.technical_name || "" || technicalName).toLowerCase(),
      status: stale ? 4 : assignment?.enabled === false || !assignment ? 3 : member?.status === "up" ? 0 : member?.status === "down" ? 1 : 2,
      backend: String(assignment?.target_ip || agent.default_target_ip || inventory?.public_ip || "").toLowerCase(), scheme: String(assignment?.scheme || "http"), published: assignment && assignment.enabled !== false ? 0 : 1,
    };
    const top = el("div", undefined, "docker-service-head"), publish = input("", "checkbox", "docker-publish switch"); publish.checked = !!assignment && assignment.enabled !== false;
    publish.setAttribute("role", "switch");
    publish.setAttribute("aria-checked", String(publish.checked));
    const publishLabel = el("label", undefined, "docker-publish-field");
    publishLabel.append(el("span", t("dockerPublish"), "docker-publish-text"), publish);
    const meta = el("div", undefined, "docker-service-meta"), technical = service?.technical_name || assignment?.service_key || "-", bindings = serviceBindings(service).map(binding => `${binding.bind_ip || "*"}:${binding.public_port}`).join(", ");
    meta.append(el("b", technical), el("span", stale ? t("dockerServiceMissing") : `${service.container_name} · ${service.image}`), el("span", stale ? assignment.service_key : `${service.private_port}/tcp → ${bindings || "-"}`));
    const fromLabels = assignment?.from_labels === true, issue = labelIssues.find(item => item.agent_id === agent.id && item.service_key === key);
    if (fromLabels) { const badge = el("span", t("dockerLabelPublished"), "pill live docker-label-badge"); badge.title = t("dockerLabelPublishedHelp"); meta.append(badge); }
    if (issue) { const badge = el("span", t("dockerLabelIssue"), "pill warn docker-label-badge"); badge.title = issue.error; meta.append(badge); }
    const container = service?.container;
    if (container && (container.state || container.health || container.cpu_percent != null || container.memory_bytes != null)) {
      meta.append(containerStateLine(container));
    }
    const visibility = el("button", "", "quiet docker-view-toggle"); visibility.type = "button";
    const syncVisibility = () => { visibility.textContent = t(hiddenVhosts.has(row.dataset.viewKey) ? "dockerUnhideVhost" : "dockerHideVhost"); }; syncVisibility(); visibility.addEventListener("click", () => { const key = row.dataset.viewKey; if (hiddenVhosts.has(key)) hiddenVhosts.delete(key); else hiddenVhosts.add(key); saveHidden(); syncVisibility(); applyViewFilters(); });
    const openApp = el("a", t("dockerOpenApp"), "outline docker-open-app"); openApp.target = "_blank"; openApp.rel = "noopener noreferrer";
    const liveLogs = el("button", t("liveLogs"), "outline docker-open-logs"); liveLogs.type = "button";
    liveLogs.title = t("dockerLiveAccessLogsHelp");
    liveLogs.addEventListener("click", () => {
      const route = poolRoutes.find(item => item.agent_id === agent.id && item.service_key === key);
      if (publish.checked && route?.pool_id) window.rustProxyLogs?.open(route.pool_id);
    });
    const syncOpenActions = hostname => {
      const url = proxiedUrl(agent, hostname, row.querySelector(".docker-master-domain")?.value || masterDomain(agent, assignment));
      openApp.href = url || "#"; openApp.hidden = !publish.checked || !url; openApp.title = url || "";
      liveLogs.hidden = !publish.checked;
      liveLogs.disabled = !publish.checked || !poolRoutes.some(item => item.agent_id === agent.id && item.service_key === key && item.pool_id);
      publish.setAttribute("aria-checked", String(publish.checked));
    };
    const domainSelect = el("select", undefined, "docker-master-domain"), domains = agentDomains(agent); domainSelect.setAttribute("aria-label", t("dockerMasterDomain"));
    for (const domain of domains) { const option = el("option", `.${domain}`); option.value = domain; domainSelect.append(option); }
    domainSelect.value = masterDomain(agent, assignment); domainSelect.disabled = domains.length < 2;
    syncOpenActions(assignment?.hostname || service?.technical_name || "");
    const quickActions = el("div", undefined, "docker-service-quick-actions"); quickActions.append(openApp, liveLogs);
    const headActions = el("div", undefined, "docker-service-head-actions"); headActions.append(runtimeSummary(runtime, assignment, stale), quickActions, visibility); top.append(publishLabel, meta, headActions); row.append(top);

    const editor = el("details", undefined, "docker-service-editor"), editorSummary = el("summary"), editorTitle = el("span", t("dockerConfigureService")), editorHint = el("small", "", "fine docker-config-hint"); editorSummary.append(editorTitle, editorHint); editor.append(editorSummary);
    // The editor is the largest part of a service card (hundreds of elements
    // each); build it on first open, or right before saving, instead of for
    // every service on every render. Until then the summary, search and quick
    // actions use the stored assignment.
    const hintFor = ({ hostname, domain, targetLabel, scheme, h2, h3, aliasCount }) => `${expandedHost(hostname || technical, domain) || hostname || technical} → ${String(scheme || "http").toUpperCase()} · ${targetLabel} · H1${h2 ? "/H2" : ""}${h3 ? "/H3" : ""}${aliasCount ? ` · +${aliasCount} ${t("dockerAliasesShort")}` : ""}`;
    const initialHost = assignment?.hostname || service?.technical_name || "";
    let host = null, apply = null, editorBuilt = false;
    const hostValue = () => host ? host.value : initialHost;
    row.dockerSyncActions = () => syncOpenActions(hostValue());
    const initialTargetLabel = () => { const ip = assignment?.target_ip || ""; if (!ip) return agent.default_target_ip ? `${t("dockerBackendIpAuto")} (${agent.default_target_ip})` : t("dockerBackendIpAuto"); return targetOptions(inventory, service, assignment, agent).find(([value]) => value === ip)?.[1] || ip; };
    editorHint.textContent = hintFor({ hostname: initialHost.trim(), domain: masterDomain(agent, assignment), targetLabel: initialTargetLabel(), scheme: assignment?.scheme, h2: assignment?.http2_enabled !== false, h3: assignment ? assignment.http3_enabled !== false : false, aliasCount: (assignment?.aliases || []).length });
    row.dockerSearchText = [initialHost, ...(assignment?.aliases || []), assignment?.target_ip || "", assignment?.scheme || "http"].join(" ").toLowerCase();
    const buildEditor = () => {
      if (editorBuilt) return; editorBuilt = true;
      const route = el("div", undefined, "docker-route-grid"); host = input(initialHost, "text", "docker-hostname"); host.maxLength = 253; host.placeholder = service?.technical_name || "app1";
      let aliases; const aliasChanged = () => { updateHint?.(); row.dispatchEvent(new Event("input", { bubbles: true })); }; aliases = aliasEditor(assignment?.aliases || [], aliasChanged, { domains, master: () => domainSelect.value }); row._readAliases = aliases.read;
      const hostField = el("label", undefined, "docker-field docker-hostname-field"), hostRow = el("div", undefined, "docker-hostname-row"), hostHelp = el("small", "", "fine");
      hostRow.append(host, domainSelect); hostField.append(el("span", t("dockerHostname")), hostRow, hostHelp);
      const syncHostHelp = () => { const full = expandedHost(host.value, domainSelect.value); hostHelp.textContent = `${t("dockerHostnameHelp").replace("{domain}", domainSelect.value || "-")}${full ? ` → ${full}` : ""}`; };
      domainSelect.addEventListener("change", () => { syncHostHelp(); aliases.refresh(); syncOpenActions(host.value); updateHint(); }); host.addEventListener("input", syncHostHelp);
      const target = el("select", undefined, "docker-target-ip"), auto = el("option", agent.default_target_ip ? `${t("dockerBackendIpAuto")} (${agent.default_target_ip})` : t("dockerBackendIpAuto")); auto.value = ""; target.append(auto); for (const [ip, label] of targetOptions(inventory, service, assignment, agent)) { const option = el("option", label); option.value = ip; target.append(option); } target.value = assignment?.target_ip || "";
      const scheme = el("select", undefined, "docker-scheme"); for (const name of ["http", "https"]) { const option = el("option", name.toUpperCase()); option.value = name; scheme.append(option); } scheme.value = assignment?.scheme || "http";
      const preserve = input("", "checkbox", "docker-preserve-host switch"); preserve.checked = assignment?.preserve_host !== false; const preserveLabel = checkboxField("dockerPreserveHost", preserve); preserveLabel.classList.add("docker-preserve-field");
      const forceSsl = input("", "checkbox", "docker-force-ssl switch"), forceCapable = canForceSsl(agent); forceSsl.checked = assignment ? assignment.force_ssl === true : forceCapable; forceSsl.disabled = !forceCapable; const forceSslField = checkboxField("dockerForceSsl", forceSsl); if (!forceCapable) forceSslField.append(el("small", t("dockerForceSslUnavailable"), "fine"));
      const websockets = input("", "checkbox", "docker-websockets switch"); websockets.checked = assignment?.websockets !== false; const websocketField = checkboxField("dockerWebsockets", websockets);
      const cacheEnabled = input("", "checkbox", "docker-cache-enabled switch"); cacheEnabled.checked = assignment?.cache_enabled === true; const cacheField = checkboxField("dockerCache", cacheEnabled);
      const transformEnabled = input("", "checkbox", "docker-transform-enabled switch"); transformEnabled.checked = assignment?.transform_enabled === true; const transformField = checkboxField("dockerTransform", transformEnabled);
      const compressionEnabled = input("", "checkbox", "docker-compression-enabled switch"); compressionEnabled.checked = assignment?.compression_enabled !== false; const compressionField = checkboxField("dockerCompression", compressionEnabled); compressionField.title = t("dockerCompressionHelp");
      const switches = el("div", undefined, "docker-switch-row"); switches.append(preserveLabel, forceSslField, websocketField, cacheField, compressionField, transformField);
      const certMismatch = input("", "checkbox", "docker-cert-mismatch switch"); certMismatch.checked = assignment?.allow_certificate_mismatch === true;
      certMismatch.disabled = !agentCertificates(agent).length;
      if (certMismatch.disabled) certMismatch.checked = false;
      const mismatchLabel = el("label", undefined, "check");
      mismatchLabel.append(certMismatch, el("span", t("dockerCertMismatchForce")));
      mismatchLabel.title = t(certMismatch.disabled ? "dockerCertMismatchUnavailable" : "dockerCertMismatchWarning");
      const certificateBar = el("div", undefined, "docker-service-certificate-bar");
      const certificateHint = el("small", "", "fine docker-certificate-hint"); certificateBar.append(mismatchLabel, certificateHint);
      const syncCertificateHint = () => {
        const ids = agentCertificates(agent), hosts = [expandedHost(host.value.trim() || technical, domainSelect.value), ...aliases.peek().map(alias => expandedHost(alias, domainSelect.value))].filter(Boolean);
        certificateHint.classList.remove("is-warn");
        if (!ids.length) {
          const all = (envelope?.config?.tls?.certificates || []).map(cert => cert.id), uncovered = hosts.filter(name => !pickCertificate(all, [name])), picked = hosts.length ? pickCertificate(all, hosts.slice(0, 1)) : "";
          if (uncovered.length) { certificateHint.textContent = t("dockerCertificateHintAutoMissing").replace("{hosts}", uncovered.join(", ")); certificateHint.classList.add("is-warn"); }
          else certificateHint.textContent = picked ? t("dockerCertificateHintAutoMatched").replace("{id}", picked) : t("dockerCertificateHintAuto");
          return;
        }
        const picked = pickCertificate(ids, hosts);
        certificateHint.textContent = picked ? t("dockerCertificateHintMatched").replace("{id}", picked) : t(certMismatch.checked ? "dockerCertificateHintForced" : "dockerCertificateHintGeneric").replace("{id}", ids[0]);
      };
      const backendIpSettings = el("div", undefined, "docker-backend-ip-settings");
      backendIpSettings.append(labeled("dockerBackendIp", target), certificateBar);

      const h2Enabled = input("", "checkbox", "docker-http2-enabled switch"); h2Enabled.checked = assignment?.http2_enabled !== false;
      const h3Enabled = input("", "checkbox", "docker-http3-enabled switch"); h3Enabled.checked = assignment ? assignment.http3_enabled !== false : false;
      const protocolBox = el("details", undefined, "docker-protocol-editor"), protocolSummary = el("summary");
      protocolSummary.append(el("span", t("dockerFrontendProtocols")), el("small", t("dockerFrontendProtocolsHelp"), "fine"));
      const protocolOptions = el("div", undefined, "docker-protocol-options");
      const h1 = el("span", undefined, "docker-protocol-fixed");
      h1.append(el("strong", "HTTP/1.1"), el("small", t("dockerHttp1Always"), "fine"));
      protocolOptions.append(h1, checkboxField("dockerHttp2Enabled", h2Enabled), checkboxField("dockerHttp3Enabled", h3Enabled));
      protocolBox.append(protocolSummary, protocolOptions);
      route.append(hostField, aliases.node, backendIpSettings, labeled("dockerBackendScheme", scheme), switches); syncHostHelp();
      editor.append(route, protocolBox, aclEditor(assignment, agent), securityEditor(assignment), cacheEditor(assignment, agent, key, cacheEnabled, () => expandedHost(host.value.trim() || technical, domainSelect.value)), diagnosticsEditor(assignment), policyEditor(assignment, row), timeoutEditor(assignment), healthEditor(assignment), passiveHealthEditor(assignment));
      const actions = el("div", undefined, "docker-service-actions"); apply = el("button", t("dockerApplyService"), "outline docker-apply"); apply.type = "button"; apply.disabled = !publish.checked; apply.addEventListener("click", async () => { apply.disabled = true; try { await saveAssignment(agent.id, row, true); } catch (error) { toast(error.message, true); } finally { if (row.isConnected) apply.disabled = !publish.checked; } }); actions.append(apply); editor.append(actions);
      function updateHint() { syncCertificateHint(); editorHint.textContent = hintFor({ hostname: host.value.trim(), domain: domainSelect.value, targetLabel: target.selectedOptions?.[0]?.textContent || t("dockerBackendIpAuto"), scheme: scheme.value, h2: h2Enabled.checked, h3: h3Enabled.checked, aliasCount: aliases.count() }); } updateHint();
      for (const control of [host, aliases.input, target, scheme]) { control.addEventListener("input", updateHint); control.addEventListener("change", updateHint); }
      for (const control of [h2Enabled, h3Enabled, certMismatch]) control.addEventListener("change", updateHint);
      host.addEventListener("input", () => syncOpenActions(host.value));
      host.addEventListener("input", () => { row.dockerSearchText = ""; });
    };
    row._ensureEditor = buildEditor;
    editor.addEventListener("toggle", () => { if (editor.open) buildEditor(); });
    row.append(editor);
    if (agent.enabled !== false && assignment && assignment.enabled !== false) row.append(statisticsSection(agent, key));
    row.addEventListener("input", event => { if (!event.target.classList.contains("docker-publish")) row.classList.add("is-dirty"); }); row.addEventListener("change", event => { if (!event.target.classList.contains("docker-publish")) row.classList.add("is-dirty"); });
    publish.addEventListener("change", async () => {
      const wanted = publish.checked; publish.disabled = true; if (apply) apply.disabled = true;
      syncOpenActions(hostValue());
      try { const saved = await saveAssignment(agent.id, row, wanted); if (!saved) publish.checked = !wanted; } catch (error) { publish.checked = !wanted; toast(error.message, true); }
      finally { publish.setAttribute("aria-checked", String(publish.checked)); if (row.isConnected) { publish.disabled = false; if (apply) apply.disabled = !publish.checked; row.classList.toggle("is-unpublished", !publish.checked); syncOpenActions(hostValue()); } }
    });
    row.classList.toggle("is-unpublished", !publish.checked); return row;
  }

  function addressSummary(inventory) { const addresses = inventory.addresses || []; if (!addresses.length && inventory.public_ip) return inventory.public_ip; return addresses.map(address => { const details = [address.interface, address.scope, address.source].filter(Boolean).join("/"); return details ? `${address.ip} (${details})` : address.ip; }).join(" · "); }
  function renderAlertsBanner(target) {
    if (!dockerAlerts.length) return;
    const box = el("details", undefined, `card docker-alerts ${dockerAlerts.some(alert => alert.severity === "error") ? "is-error" : "is-warning"}`), summary = el("summary");
    summary.append(el("strong", t("dockerAlertsTitle").replace("{count}", dockerAlerts.length)), el("span", t("dockerAlertsHelp"), "fine"));
    const list = el("ul", undefined, "docker-alert-list");
    for (const alert of dockerAlerts) { const item = el("li", undefined, `is-${alert.severity}`); item.append(el("span", alert.severity === "error" ? "●" : "▲", "docker-alert-icon"), el("span", window.rustProxyDockerDashboard?.alertText?.(alert) || alert.kind)); list.append(item); }
    box.append(summary, list); box.open = dockerAlerts.length <= 5; target.append(box);
  }
  function renderDiscovery() {
    const target = $("docker-discovery-list"); if (!target || !envelope) return; metricsObserver?.disconnect(); target.replaceChildren(); const agents = cfg().agents || [];
    renderAlertsBanner(target);
    if (!agents.length) { target.append(el("p", t("dockerNoAgentsConfigured"), "card empty")); applyViewFilters(); return; }
    for (const agent of agents) {
      const state = obs(agent.id), box = el("article", undefined, "card docker-agent-card"); box.dataset.agentId = agent.id; box.dataset.searchText = `${agent.id} ${agent.name || ""} ${agentDomains(agent).join(" ")}`.toLowerCase(); const head = el("div", undefined, "card-heading"), left = el("div"); left.append(el("span", agent.id, "small-label"), el("h2", agent.name));
      const badges = el("div", undefined, "entity-actions"), connection = el("span", state?.ok ? t("dockerConnected") : state ? t("dockerError") : t("dockerWaiting"), `pill ${state?.ok ? "live" : ""}`), sec = securityInfo(agent, state); badges.append(el("span", t(sec.key), `pill ${sec.cls}`.trim()), connection); head.append(left, badges); box.append(head);
      if (!agent.enabled) { box.append(el("p", t("dockerAgentDisabled"), "fine")); target.append(box); continue; }
      if (!state) box.append(el("p", t("dockerNoObservation"), "fine"));
      else if (!state.ok) { const error = el("div", undefined, "docker-agent-error"); error.append(el("b", t("dockerAgentConnectionFailed")), el("p", state.error || t("dockerUnknownPollError"), "fine")); box.append(error); }
      if (!state?.inventory) { const rows = el("div", undefined, "docker-service-list"); for (const item of agent.assignments || []) rows.append(assignmentRow(agent, null, null, item, true)); if (!rows.children.length) rows.append(el("p", t("dockerNoPublishedPorts"), "empty")); box.append(rows); target.append(box); continue; }
      const inv = state.inventory, defaultIp = agent.default_target_ip || agent.target_ip_override || t("dockerTargetAuto"), serviceCount = (inv.services || []).length, overview = el("div", undefined, "docker-agent-overview"); box.dataset.searchText += ` ${inv.hostname || ""}`.toLowerCase();
      overview.append(el("span", `${t("dockerHost")}: ${inv.hostname}`), el("span", `${t("dockerServices")}: ${serviceCount}`), el("span", `${t("dockerLastChecked")}: ${checkedAgo(state.checked_at_unix_ms)}`), el("span", agentDomains(agent).map(domain => `*.${domain}`).join(" · ") || t("dockerDomainsNone")));
      const sys = inv.system; if (sys?.runtime) overview.append(el("span", `${sys.runtime === "podman" ? "Podman" : "Docker"}${sys.runtime_version ? ` ${sys.runtime_version}` : ""}`));
      if (sys?.load1 != null) overview.append(el("span", `${t("dockerSystemLoad")}: ${Number(sys.load1).toFixed(2)}`));
      if (sys?.uptime_seconds != null) overview.append(el("span", `${t("dockerSystemUptime")}: ${uptime(sys.uptime_seconds)}`));
      box.append(overview);
      const agentDetails = el("details", undefined, "docker-agent-details"), detailsSummary = el("summary", t("dockerAgentDetails")), summary = el("div", undefined, "docker-agent-summary");
      const defaultAclName = selectedProfileIds(agent).map(id => ((envelope?.config?.acl_profiles || []).find(profile => profile.id === id)?.name || id)).join(", ") || t("dockerDefaultAclNone");
      summary.append(el("span", `${t("dockerAgentVersion")}: ${inv.agent_version}`), el("span", `${t("dockerAgentPollEvery")}: ${agent.poll_interval_seconds ?? 30}s`), el("span", `${t("dockerCertificates")}: ${agentCertificates(agent).join(", ") || t("dockerCertificateAuto")}`), el("span", `${t("dockerDefaultAcl")}: ${defaultAclName}`), el("span", `${t("dockerDetectedIps")}: ${addressSummary(inv) || t("unavailable")}`), el("span", `${t("dockerDefaultTarget")}: ${defaultIp}`), el("span", `${t("dockerDomains")}: ${agentDomains(agent).join(", ") || "-"}`)); if (inv.certificate_sha256) summary.append(el("span", `${t("dockerTlsFingerprint")}: ${prettyFingerprint(inv.certificate_sha256)}`, "mono docker-fingerprint")); agentDetails.append(detailsSummary, summary);
      const history = systemHistory.get(agent.id) || [], system = systemDetails(inv.system, false, history); if (system) { const systemBlock = el("div", undefined, "docker-agent-system"), head = el("div", undefined, "docker-agent-system-head"); head.append(el("span", t("dockerAgentSystem"), "small-label")); if (history.length > 1) head.append(el("span", t("dockerSystemHistory").replace("{minutes}", Math.max(1, Math.round((history.at(-1).t - history[0].t) / 60000))), "fine")); systemBlock.append(head, system); agentDetails.append(systemBlock); }
      box.append(agentDetails);
      const rows = el("div", undefined, "docker-service-list"), assignments = new Map((agent.assignments || []).map(item => [item.service_key, item]));
      for (const route of poolRoutes) if (route.agent_id === agent.id && route.source === "labels" && route.assignment && !assignments.has(route.service_key)) assignments.set(route.service_key, { ...route.assignment, from_labels: true });
      for (const service of inv.services || []) rows.append(assignmentRow(agent, inv, service, assignments.get(service.key), false)); for (const item of agent.assignments || []) if (!(inv.services || []).some(service => service.key === item.service_key)) rows.append(assignmentRow(agent, inv, null, item, true)); if (!rows.children.length) rows.append(el("p", t("dockerNoPublishedPorts"), "empty")); groupServiceRows(agent, rows); const collapse = agentCollapseControl(box, rows); badges.prepend(collapse.button); box.append(collapse.note, rows); target.append(box);
    }
    applyViewFilters();
    renderDockerMetrics();
  }
  function serviceGroup(key) {
    const compose = /^compose:([^/]+)\//.exec(key || ""); if (compose) return { id: `compose:${compose[1]}`, name: compose[1], type: "compose" };
    const container = /^container:(.+):\d+\/[a-z]+$/.exec(key || ""); if (container) return { id: `container:${container[1]}`, name: container[1], type: "container" };
    return null;
  }
  const GROUP_STATE_KEY = "rustproxy.docker.collapsedGroups";
  function collapsedGroups() { try { return new Set(JSON.parse(localStorage.getItem(GROUP_STATE_KEY) || "[]")); } catch { return new Set(); } }
  function saveCollapsedGroups(set) { try { localStorage.setItem(GROUP_STATE_KEY, JSON.stringify([...set].slice(-256))); } catch { } }
  function groupServiceRows(agent, holder) {
    const rows = [...holder.querySelectorAll(":scope > .docker-service-row")], buckets = new Map();
    for (const row of rows) { const group = serviceGroup(row.dataset.key); if (!group) continue; if (!buckets.has(group.id)) buckets.set(group.id, { group, rows: [] }); buckets.get(group.id).rows.push(row); }
    const collapsed = collapsedGroups();
    for (const { group, rows: members } of buckets.values()) {
      if (members.length < 2) continue;
      const stateKey = `${agent.id}|${group.id}`, box = el("details", undefined, "docker-service-group"), summary = el("summary"), body = el("div", undefined, "docker-service-group-rows");
      box.open = !collapsed.has(stateKey); box.dataset.groupKey = stateKey;
      const published = members.filter(row => row.dockerSort?.published === 0).length;
      const hosts = members.filter(row => row.dockerSort?.published === 0).map(row => { try { return new URL(row.querySelector(".docker-open-app")?.href || "").host; } catch { return row.querySelector(".docker-hostname")?.value?.trim(); } }).filter(Boolean);
      summary.append(el("span", group.type === "compose" ? "Compose" : t("dockerGroupContainer"), "pill"), el("strong", group.name), el("span", t("dockerGroupCount").replace("{count}", members.length).replace("{published}", published), "fine"));
      if (hosts.length) summary.append(el("span", hosts.slice(0, 4).join(", ") + (hosts.length > 4 ? " …" : ""), "fine docker-service-group-hosts"));
      box.append(summary, body); members[0].before(box); body.append(...members);
      box.dockerSort = members[0].dockerSort;
      box.addEventListener("toggle", () => { const set = collapsedGroups(); if (box.open) set.delete(stateKey); else set.add(stateKey); saveCollapsedGroups(set); });
    }
  }
  function sortRowsIn(holder) {
    const rows = [...holder.querySelectorAll(":scope > .docker-service-row")];
    rows.sort((left, right) => { const a = left.dockerSort?.[listPrefs.sort] ?? "", b = right.dockerSort?.[listPrefs.sort] ?? ""; const result = typeof a === "number" && typeof b === "number" ? a - b : compareText(a, b); return listPrefs.descending ? -result : result; });
    for (const row of rows) holder.append(row);
  }
  function sortServiceRows(card) {
    const holder = card.querySelector(".docker-service-list"); if (!holder) return;
    for (const group of holder.querySelectorAll(":scope > .docker-service-group")) { const body = group.querySelector(".docker-service-group-rows"); sortRowsIn(body); group.dockerSort = body.querySelector(".docker-service-row")?.dockerSort; }
    const rows = [...holder.querySelectorAll(":scope > .docker-service-row, :scope > .docker-service-group")];
    rows.sort((left, right) => { const a = left.dockerSort?.[listPrefs.sort] ?? "", b = right.dockerSort?.[listPrefs.sort] ?? ""; const result = typeof a === "number" && typeof b === "number" ? a - b : compareText(a, b); return listPrefs.descending ? -result : result; });
    for (const row of rows) holder.append(row);
  }
  function applyViewFilters() {
    const query = ($("docker-search")?.value || "").trim().toLowerCase();
    for (const card of document.querySelectorAll("#docker-discovery-list .docker-agent-card")) {
      sortServiceRows(card);
      const agentMatch = !!query && (card.dataset.searchText || "").includes(query);
      const rows = [...card.querySelectorAll(".docker-service-row")]; let visible = 0;
      for (const row of rows) {
        const viewHidden = hiddenVhosts.has(row.dataset.viewKey);
        const matches = !query || agentMatch || `${row.textContent} ${row.dockerSearchText || ""} ${[...row.querySelectorAll("input, select")].map(control => control.value || "").join(" ")}`.toLowerCase().includes(query);
        row.classList.toggle("is-view-hidden", viewHidden);
        row.hidden = (!showHidden && viewHidden) || !matches;
        if (!row.hidden) visible += 1;
      }
      for (const group of card.querySelectorAll(".docker-service-group")) group.hidden = ![...group.querySelectorAll(".docker-service-row")].some(row => !row.hidden);
      card.hidden = rows.length ? visible === 0 : (!!query && !(card.dataset.searchText || "").includes(query));
      const list = card.querySelector(".docker-service-list"), collapsed = card.classList.contains("is-services-collapsed") && !query;
      if (list) list.hidden = collapsed; const note = card.querySelector(".docker-agent-collapsed-note"); if (note) note.hidden = !collapsed;
    }
    const hideDisabled = $("docker-hide-disabled");
    if (hideDisabled) {
      const pending = [...document.querySelectorAll("#docker-discovery-list .docker-service-row")].filter(row => row.dockerSort?.published === 1 && !hiddenVhosts.has(row.dataset.viewKey)).length;
      hideDisabled.disabled = pending === 0; hideDisabled.textContent = `${t("dockerHideDisabled")}${pending ? ` (${pending})` : ""}`;
    }
    const toggle = $("docker-show-hidden"); if (toggle) { const key = showHidden ? "dockerHideHidden" : "dockerShowHidden"; toggle.dataset.i18n = key; toggle.textContent = t(key); }
    syncMetricsToggle();
  }
  function syncLiveSwitch() { const control = $("docker-live-refresh"); if (control) control.checked = liveEnabled(); }
  function canLiveRender() { const target = $("docker-discovery-list"); return !target?.querySelector(".docker-service-row.is-dirty, .docker-service-editor:not(.docker-service-metrics)[open], .docker-agent-details[open]") && !document.activeElement?.closest?.(".docker-service-row"); }
  let dockerLoading = null, dockerForcePending = false;
  async function refresh(force = false, context = null) {
    if (!authenticated) return;
    if (dockerLoading) {
      if (force) dockerForcePending = true;
      return dockerLoading;
    }
    dockerLoading = loadDocker(force, context);
    try { return await dockerLoading; }
    finally {
      dockerLoading = null;
      if (dockerForcePending && authenticated) { dockerForcePending = false; void refresh(true); }
      else dockerForcePending = false;
    }
  }
  async function loadDocker(force = false, context = null) {
    const button = $("docker-refresh"), epoch = authEpoch;
    if (button && force) button.disabled = true;
    const options = force ? { method: "POST", body: "{}" } : {};
    if (context?.signal) options.signal = context.signal;
    try {
      const data = await api(force ? "/api/docker/refresh" : "/api/docker", options);
      if (!authenticated || epoch !== authEpoch || (context?.isCurrent && !context.isCurrent())) return;
      observations = data.observations || []; pools = data.pools || []; poolRoutes = data.pool_routes || []; dockerAlerts = data.alerts || []; labelIssues = data.label_issues || []; recordHistory();
      poolIndex = new Map(pools.map(pool => [pool.id, pool]));
      document.querySelectorAll("#docker-discovery-list .docker-service-row").forEach(row => row.dockerSyncActions?.());
      renderSettings(); renderSettingsDiagnostics(); if (force || canLiveRender()) renderDiscovery();
      else renderDockerMetrics();
    } catch (error) {
      if (force && error?.name !== "AbortError" && authenticated && epoch === authEpoch) toast(error.message, true);
    } finally { if (button) button.disabled = false; }
  }

  $("docker-refresh")?.addEventListener("click", () => void refresh(true));
  $("docker-metrics-toggle-all")?.addEventListener("click", () => {
    const sections = [...document.querySelectorAll("#docker-discovery-list .docker-service-metrics")];
    const expand = !sections.every(section => section.open);
    for (const section of sections) {
      section.open = expand;
      if (expand) collapsedMetrics.delete(section.dataset.viewKey);
      else collapsedMetrics.add(section.dataset.viewKey);
    }
    syncMetricsToggle();
  });
  $("docker-live-refresh")?.addEventListener("change", event => { localStorage.setItem(LIVE_KEY, event.target.checked ? "1" : "0"); rustProxyRefresh.sync(); });
  $("docker-settings-open")?.addEventListener("click", () => { setPanel("settings"); window.rustProxySettings?.select("docker-agents"); });
  $("docker-search")?.addEventListener("input", applyViewFilters);
  $("docker-vhost-sort")?.addEventListener("change", event => { listPrefs.sort = event.target.value; void saveListPrefs(); applyViewFilters(); });
  $("docker-vhost-sort-direction")?.addEventListener("click", () => { listPrefs.descending = !listPrefs.descending; syncSortDirection(); void saveListPrefs(); applyViewFilters(); });
  $("docker-hide-disabled")?.addEventListener("click", () => {
    for (const row of document.querySelectorAll("#docker-discovery-list .docker-service-row")) if (row.dockerSort?.published === 1) hiddenVhosts.add(row.dataset.viewKey);
    saveHidden();
    document.querySelectorAll("#docker-discovery-list .docker-view-toggle").forEach(button => { const row = button.closest(".docker-service-row"); if (row) button.textContent = t(hiddenVhosts.has(row.dataset.viewKey) ? "dockerUnhideVhost" : "dockerHideVhost"); });
    applyViewFilters();
  });
  $("docker-show-hidden")?.addEventListener("click", () => { showHidden = !showHidden; applyViewFilters(); });
  $("docker-published-open")?.addEventListener("click", openPublishedList);
  $("docker-agent-add")?.addEventListener("click", () => { const target = $("docker-agent-settings-list"); target.querySelector(".empty")?.remove(); target.append(agentSettingsRow()); setSettingsDirty("docker-agents-form"); });
  $("docker-agent-provision")?.addEventListener("click", () => { const target = $("docker-agent-settings-list"); target.querySelector(".empty")?.remove(); const row = agentSettingsRow(null, { provision: true }); target.append(row); setSettingsDirty("docker-agents-form"); row.scrollIntoView({ block: "nearest" }); row.focusProvision(); });
  $("docker-agents-form")?.addEventListener("input", () => setSettingsDirty("docker-agents-form")); $("docker-agents-form")?.addEventListener("change", () => setSettingsDirty("docker-agents-form"));
  $("docker-agents-form")?.addEventListener("submit", async event => {
    event.preventDefault(); const form = event.currentTarget; if (!envelope || busy) return; try {
      await withFormSubmitState(form, event.submitter, async () => {
        const next = collectSettings();
        const changingAcceptedCertificate = next.agents.some(agent => {
          const previous = (cfg().agents || []).find(old => old.id === agent.id);
          return previous && JSON.stringify(agentCertificates(previous)) !== JSON.stringify(agent.certificate_ids) && agent.assignments.some(item => item.allow_certificate_mismatch);
        });
        if (changingAcceptedCertificate && !(await appConfirm(t("dockerCertMismatchConfirm"), { danger: true }))) return;
        if (await saveSection("docker-agents", next)) { setSettingsDirty("docker-agents-form", false); await refresh(true); }
      });
    } catch (error) { toast(error.message, true); }
  });
  rustProxyRefresh.register("docker", {
    interval: () => 5,
    active: () => currentPanel === "docker-vhosts" && canLiveRender() && (liveEnabled() || hasUnobservedAgent()),
    run: async context => refresh(false, context)
  });
  window.rustProxyDocker = { observations: () => observations, routes: () => poolRoutes, agentDomains, systemDetails, render() { syncLiveSwitch(); renderSettings(); renderDiscovery(); if (currentPanel === "docker-vhosts" && authenticated) { rustProxyRefresh.sync(); void rustProxyRefresh.manual("docker"); } }, refresh, renderStatus: renderDockerMetrics, applyPreferences, reset() { observations = []; systemHistory = new Map(); settingsObservationsRequested = false; pools = []; poolRoutes = []; poolIndex = new Map(); collapsedMetrics.clear(); metricHistory.clear(); showHidden = false; listPrefs = { sort: "service", descending: false }; hiddenVhosts = loadHidden(); if ($("docker-search")) $("docker-search").value = ""; if ($("docker-vhost-sort")) $("docker-vhost-sort").value = listPrefs.sort; syncSortDirection(); $("docker-discovery-list")?.replaceChildren(); $("docker-agent-settings-list")?.replaceChildren(); syncLiveSwitch(); applyViewFilters(); } };
})();
