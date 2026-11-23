// Location conditions editor and the routing tester. The pure helpers mirror
// src/config/snapshot.rs (select_route) and src/vhost/conditions.rs and are checked
// against tests/fixtures/routing_conditions_cases.json by tools/dev/test_routing_tester.js.
const RT_SOURCES = [["header", "rtSourceHeader"], ["cookie", "rtSourceCookie"], ["query", "rtSourceQuery"], ["method", "rtSourceMethod"], ["ip", "rtSourceIp"], ["host", "rtSourceHost"], ["country", "rtSourceCountry"]];
const RT_OPERATORS = [["equals", "rtOpEquals"], ["exists", "rtOpExists"], ["prefix", "rtOpPrefix"], ["suffix", "rtOpSuffix"], ["contains", "rtOpContains"], ["regex", "rtOpRegex"], ["cidr", "rtOpCidr"]];
function rtOperatorsFor(source) {
  if (source === "ip") return ["cidr"];
  if (source === "method" || source === "country") return ["equals"];
  if (source === "host") return ["equals", "prefix", "suffix", "contains", "regex"];
  return ["equals", "exists", "prefix", "suffix", "contains", "regex"];
}
// Rust regex → JS RegExp (common subset; a leading (?i) becomes the i flag).
function rtRegex(pattern, insensitive = false) {
  let flags = insensitive ? "i" : "", body = pattern;
  const inline = body.match(/^\(\?([imsx]+)\)/);
  if (inline) { body = body.slice(inline[0].length); if (inline[1].includes("i")) flags += flags.includes("i") ? "" : "i"; if (inline[1].includes("s")) flags += "s"; if (inline[1].includes("m")) flags += "m"; }
  return new RegExp(body, `${flags}u`);
}
function rtIpToBits(text) {
  const value = String(text).trim();
  if (/^\d{1,3}(\.\d{1,3}){3}$/.test(value)) {
    const parts = value.split(".").map(Number); if (parts.some(p => p > 255)) return null;
    return { v6: false, bits: parts.reduce((acc, p) => (acc << 8n) | BigInt(p), 0n) };
  }
  if (!value.includes(":")) return null;
  let [head, tail] = value.split("::"); if (value.split("::").length > 2) return null;
  const hextets = s => (s ? s.split(":") : []);
  let left = hextets(head), right = tail === undefined ? [] : hextets(tail);
  const last = (right.length ? right : left)[(right.length ? right : left).length - 1];
  const v4 = last && last.includes(".") ? rtIpToBits(last) : null;
  if (v4) { const list = right.length ? right : left; list.pop(); list.push(((v4.bits >> 16n) & 0xffffn).toString(16), (v4.bits & 0xffffn).toString(16)); }
  const fill = 8 - left.length - right.length; if (tail === undefined && fill !== 0) return null; if (fill < 0) return null;
  const all = [...left, ...Array(tail === undefined ? 0 : fill).fill("0"), ...right];
  if (all.length !== 8 || all.some(h => !/^[0-9a-f]{1,4}$/i.test(h))) return null;
  const bits = all.reduce((acc, h) => (acc << 16n) | BigInt(parseInt(h, 16)), 0n);
  if (bits >> 32n === 0xffffn) return { v6: false, bits: bits & 0xffffffffn }; // IPv4-mapped, like canonical_ip()
  return { v6: true, bits };
}
function rtCidrContains(network, ip) {
  const [addr, len] = String(network).trim().split("/"); const net = rtIpToBits(addr), target = rtIpToBits(ip);
  if (!net || !target || net.v6 !== target.v6) return false;
  const width = net.v6 ? 128 : 32, prefix = len === undefined ? width : Number(len);
  if (!Number.isInteger(prefix) || prefix < 0 || prefix > width) return false;
  const shift = BigInt(width - prefix); return (net.bits >> shift) === (target.bits >> shift);
}
function rtHeaderValues(request, name) {
  const lower = name.toLowerCase(); return (request.headers || []).filter(([key]) => key.toLowerCase() === lower).map(([, value]) => value.trim());
}
function rtConditionValues(condition, request) {
  const name = (condition.name || "").trim();
  switch (condition.source) {
    case "header": return rtHeaderValues(request, name);
    case "cookie": return rtHeaderValues(request, "cookie").flatMap(v => v.split(";")).map(p => p.trim()).filter(p => p.includes("=")).map(p => [p.slice(0, p.indexOf("=")), p.slice(p.indexOf("=") + 1)]).filter(([n]) => n === name).map(([, v]) => v.trim());
    case "query": return request.query === null || request.query === undefined ? [] : request.query.split("&").map(p => p.includes("=") ? [p.slice(0, p.indexOf("=")), p.slice(p.indexOf("=") + 1)] : [p, ""]).filter(([n]) => n === name).map(([, v]) => v);
    case "method": return [String(request.method || "GET").toUpperCase()];
    case "host": return [String(request.host || "").replace(/\.$/, "").toLowerCase()];
    case "country": return request.country ? [String(request.country).toUpperCase()] : [];
    case "ip": return [String(request.client_ip || "")];
    default: return [];
  }
}
// Mirrors CompiledCondition::matches(). Throws for patterns the browser cannot run.
function rtConditionMatches(condition, request) {
  const op = condition.operator || "equals", source = condition.source || "header";
  const fold = (condition.ignore_case && ["header", "cookie", "query"].includes(source)) || source === "host";
  const values = (condition.values || []).map(v => String(v).trim());
  const raw = rtConditionValues(condition, request);
  const norm = value => {
    if (source === "method" || source === "country") return value.toUpperCase();
    if (source === "host") return value.replace(/\.$/, "").toLowerCase();
    return fold ? value.toLowerCase() : value;
  };
  let hit;
  if (op === "exists") hit = raw.length > 0;
  else if (op === "cidr") hit = values.some(net => rtCidrContains(net, request.client_ip));
  else if (op === "regex") { const list = values.map(v => rtRegex(v, fold)); hit = raw.some(v => list.some(r => r.test(v))); }
  else {
    const patterns = values.map(norm), test = { equals: (v, p) => v === p, prefix: (v, p) => v.startsWith(p), suffix: (v, p) => v.endsWith(p), contains: (v, p) => v.includes(p) }[op];
    hit = raw.some(v => patterns.some(p => test(norm(v), p)));
  }
  return hit !== Boolean(condition.negate);
}
function rtNormalizePrefix(prefix) { let value = String(prefix || "/").trim(); if (!value.startsWith("/")) value = `/${value}`; if (value.length > 1) value = value.replace(/\/+$/, ""); return value || "/"; }
function rtPrefixMatches(prefix, path) { return prefix === "/" || path === prefix || path.startsWith(`${prefix}/`); }
// Evaluates every location like select_route() and returns the winner plus a trace.
function rtEvaluate(routes, request) {
  const path = String(request.path || "/").replace(/%2f/gi, "/");
  const trace = routes.map((route, index) => {
    const type = route.match_type || "prefix", internal = route.internal === true, enabled = route.enabled !== false;
    let pathMatch = false, error = null;
    try {
      if (type === "exact") pathMatch = route.path_prefix === path;
      else if (type === "prefix" || type === "prefix_priority") pathMatch = rtPrefixMatches(rtNormalizePrefix(route.path_prefix), path);
      else if (type === "regex" || type === "regex_insensitive") pathMatch = rtRegex(route.path_prefix, type === "regex_insensitive").test(path);
      else if (type === "any") pathMatch = true;
    } catch (cause) { error = cause.message; }
    const conditions = (route.conditions || []).map(condition => { try { return rtConditionMatches(condition, request); } catch (cause) { error = cause.message; return false; } });
    const usable = enabled && !internal && !error && conditions.every(Boolean);
    return { route, index, type, pathMatch, conditions, usable, error, conditional: (route.conditions || []).length > 0, prefixLength: rtNormalizePrefix(route.path_prefix).length };
  });
  const ok = item => item.pathMatch && item.usable;
  const exact = trace.filter(i => i.type === "exact" && ok(i));
  if (exact.length) return { winner: exact.find(i => i.conditional) || exact[0], trace };
  let prefix = null;
  for (const item of trace) {
    if (!["prefix", "prefix_priority"].includes(item.type) || !ok(item)) continue;
    if (!prefix || item.prefixLength > prefix.prefixLength || (item.prefixLength === prefix.prefixLength && item.conditional && !prefix.conditional)) prefix = item;
  }
  if (prefix?.type === "prefix_priority") return { winner: prefix, trace };
  const regex = trace.find(i => ["regex", "regex_insensitive", "any"].includes(i.type) && ok(i));
  return { winner: regex || prefix || null, trace };
}
if (typeof window !== "undefined") window.rustProxyRoutingCore = { evaluate: rtEvaluate, conditionMatches: rtConditionMatches, cidrContains: rtCidrContains };

// Editor for a location's conditions. Returns read() → array of conditions.
function conditionsEditor(parent, values = [], onChange = () => { }) {
  const box = el("div", undefined, "vh-wide rt-conditions"), list = el("div", undefined, "rt-condition-list"); box.append(list); parent.append(box);
  const empty = text("p", "rtNoConditions", "fine rt-empty"); box.prepend(empty);
  const add = (value = { source: "header", operator: "equals", values: [] }) => {
    if (list.children.length >= 16) { toast(t("rtTooMany"), true); return; }
    const row = el("div", undefined, "rt-condition");
    const source = document.createElement("select"), name = document.createElement("input"), operator = document.createElement("select"), valuesInput = document.createElement("textarea");
    source.setAttribute("aria-label", t("rtSource")); operator.setAttribute("aria-label", t("rtOperator")); name.setAttribute("aria-label", t("rtName")); valuesInput.setAttribute("aria-label", t("rtValues"));
    for (const [v, key] of RT_SOURCES) { const o = text("option", key); o.value = v; source.append(o); }
    source.value = value.source || "header"; name.type = "text"; name.maxLength = 128; name.value = value.name || ""; valuesInput.rows = 1; valuesInput.spellcheck = false; valuesInput.maxLength = 8192; valuesInput.value = (value.values || []).join("\n");
    const negate = document.createElement("input"), ignore = document.createElement("input"); negate.type = ignore.type = "checkbox"; negate.className = ignore.className = "switch"; negate.checked = value.negate === true; ignore.checked = value.ignore_case === true;
    const negateLabel = el("label", undefined, "check rt-flag"), ignoreLabel = el("label", undefined, "check rt-flag"); negateLabel.append(negate, text("span", "rtNegate")); ignoreLabel.append(ignore, text("span", "lbHashIgnoreCase"));
    const remove = button("remove", () => { row.remove(); refresh(); onChange(); });
    const fillOperators = chosen => { operator.replaceChildren(...rtOperatorsFor(source.value).map(v => { const o = text("option", RT_OPERATORS.find(([x]) => x === v)[1]); o.value = v; return o; })); operator.value = rtOperatorsFor(source.value).includes(chosen) ? chosen : rtOperatorsFor(source.value)[0]; };
    const syncRow = () => {
      const named = ["header", "cookie", "query"].includes(source.value);
      // .check labels set their own display, so the hidden attribute is not enough.
      name.hidden = !named; ignoreLabel.hidden = !named; ignoreLabel.style.display = named ? "" : "none"; valuesInput.hidden = operator.value === "exists";
      name.placeholder = { header: "X-Beta", cookie: "session", query: "tenant" }[source.value] || "";
      valuesInput.placeholder = { ip: "10.0.0.0/8\n2001:db8::/32", method: "POST\nPUT", country: "PL\nDE", host: "beta.example.com" }[source.value] || t("rtValuesPlaceholder");
    };
    fillOperators(value.operator || "equals"); syncRow();
    source.addEventListener("change", () => { fillOperators(operator.value); syncRow(); });
    operator.addEventListener("change", syncRow);
    row.read = () => {
      const result = { source: source.value, operator: operator.value };
      if (!name.hidden) result.name = name.value.trim();
      if (operator.value !== "exists") result.values = valuesInput.value.split("\n").map(v => v.trim()).filter(Boolean);
      if (negate.checked) result.negate = true;
      if (!ignoreLabel.hidden && ignore.checked) result.ignore_case = true;
      return result;
    };
    row.append(source, name, operator, valuesInput, negateLabel, ignoreLabel, remove); list.append(row); refresh();
  };
  const refresh = () => { empty.hidden = list.children.length > 0; };
  box.append(button("rtAddCondition", () => { add(); onChange(); }));
  for (const value of values) add(value); refresh();
  return { read: () => [...list.children].map(row => row.read()), count: () => list.children.length };
}

// Routing tester for the Locations tab: works on the unsaved draft.
function routingTester(parent, readRoutes) {
  const box = el("details", undefined, "vh-wide rt-tester"); box.append(text("summary", "rtTester")); parent.append(box);
  const body = el("div", undefined, "rt-tester-body"); box.append(body);
  const grid = el("div", undefined, "vh-grid"); body.append(grid);
  const method = field(grid, "rt-method", "rtSourceMethod", "GET", "select", { values: ["GET", "HEAD", "POST", "PUT", "PATCH", "DELETE", "OPTIONS"].map(m => [m, m]) });
  const url = field(grid, "rt-url", "rtUrl", "/", "text", { maxLength: 4096 }); url.placeholder = "https://app.example.com/api/v2/items?tenant=acme";
  const ip = field(grid, "rt-ip", "rtSourceIp", "203.0.113.10", "text", { maxLength: 64 });
  const country = field(grid, "rt-country", "rtSourceCountry", "", "text", { maxLength: 2 }); country.placeholder = "PL";
  const headers = field(grid, "rt-headers", "rtHeaders", "", "textarea", { rows: 3, maxLength: 8192 }); headers.placeholder = "X-Beta: 1\nCookie: session=abc; staff=1\nUser-Agent: Mozilla/5.0";
  for (const control of [method, url, ip, country, headers]) control.removeAttribute("name");
  const out = el("div", undefined, "rt-result"); body.append(out);
  const run = () => {
    out.replaceChildren();
    let routes; try { routes = readRoutes(); } catch (cause) { out.append(el("p", cause.message, "fine rt-error")); return; }
    const parsed = lbParseSample(url.value || "/"), hosts = lines(read("hosts")?.value || "");
    const request = {
      method: method.value, path: parsed.path || "/", query: parsed.query, host: parsed.host || hosts.find(h => !h.startsWith("*")) || "",
      client_ip: ip.value.trim(), country: country.value.trim().toUpperCase() || null,
      headers: headers.value.split("\n").map(line => line.trim()).filter(line => line.includes(":")).map(line => [line.slice(0, line.indexOf(":")).trim(), line.slice(line.indexOf(":") + 1).trim()])
    };
    const { winner, trace } = rtEvaluate(routes, request);
    const verdict = el("div", undefined, "rt-verdict");
    const routeName = winner ? winner.route.id : t("rtMainSource");
    verdict.append(text("span", "rtResult"), el("strong", routeName));
    const target = rtTarget(winner?.route || null, request); if (target) verdict.append(el("span", ` → ${target}`, "rt-target"));
    if (winner?.conditional) verdict.append(text("span", "rtNotCached", "fine rt-badge"));
    out.append(verdict);
    const table = el("table", undefined, "lb-sim-table rt-trace"), head = el("tr");
    for (const key of ["locationId", "locationMatchType", "rtPathColumn", "rtConditionsColumn"]) head.append(text("th", key));
    table.append(head);
    for (const item of trace) {
      const tr = el("tr"); if (item === winner) tr.classList.add("is-winner");
      const mark = ok => el("span", ok ? "✓" : "✗", ok ? "rt-ok" : "rt-no");
      const conditionsCell = el("td");
      if (item.error) conditionsCell.append(el("span", `${t("rtBrowserRegex")}: ${item.error}`, "rt-no"));
      else if (!item.conditional) conditionsCell.append(el("span", "—", "fine"));
      else item.conditions.forEach((ok, i) => { const c = item.route.conditions[i]; conditionsCell.append(mark(ok), el("span", ` ${c.negate ? "!" : ""}${c.source}${c.name ? `(${c.name})` : ""} ${c.operator || "equals"} `, "rt-cond")); });
      const pathCell = el("td"); pathCell.append(mark(item.pathMatch)); if (item.route.enabled === false || item.route.internal) pathCell.append(el("span", ` ${t(item.route.internal ? "locationInternal" : "vhOff")}`, "fine"));
      tr.append(el("td", item.route.id), el("td", t(`locationMatch_${item.type}`)), pathCell, conditionsCell); table.append(tr);
    }
    out.append(table, text("p", "rtTesterHelp", "fine"));
  };
  // Backend for the chosen route: pinned backend, group or vhost pool + algorithm.
  const rtTarget = (route, request) => {
    if (route && (route.response || route.redirect)) return t(route.response ? "locationReturnShort" : "locationRedirectShort");
    if (route?.source?.type === "web_server") return `${t("locationWebServerShort")} ${route.source.web_service_id || ""}`;
    if (route?.backend_id) return route.backend_id;
    const members = balancingMembers(), explicit = Boolean(route?.backend_ids?.length);
    const pool = lbEligible(explicit ? members.filter(m => route.backend_ids.includes(m.id)) : members, explicit);
    if (!pool.length) return t("lbSimNoMembers");
    const own = route?.load_balancing, algorithm = own ? own.algorithm : str("algorithm"), hash = own ? own.hash || { source: "path" } : vhostBalancingControl?.hash() || {};
    const sticky = own ? own.sticky || "off" : str("sticky-mode");
    const label = t(LB_ALGORITHMS.find(([v]) => v === algorithm)?.[1] || "vhAlgorithm");
    let key = null;
    if (sticky === "ip_hash" || algorithm === "ip_hash") key = request.client_ip;
    else if (algorithm === "hash") {
      const settings = hash, source = settings.source || "path";
      if (source === "header") key = rtHeaderValues(request, settings.name || "").join(",") || null;
      else if (source === "cookie") key = rtConditionValues({ source: "cookie", name: settings.name }, request)[0] || null;
      else if (source === "ip") key = request.client_ip;
      else key = lbHashKey(settings, `https://${request.host || "host"}${request.path}${request.query !== null && request.query !== undefined ? `?${request.query}` : ""}`);
      if (key && settings.ignore_case && !["ip", "host"].includes(source)) key = key.toLowerCase();
    }
    if (key) return `${lbRank(str("id") || "vhost", key, pool)[0].id} (${label}, ${t("lbSimKey")}: ${key})`;
    return `${pool.map(m => m.id).join(", ")} (${label})`;
  };
  box.addEventListener("input", event => { event.stopPropagation(); run(); });
  box.addEventListener("change", event => event.stopPropagation());
  box.addEventListener("toggle", () => { if (box.open) run(); });
  return { run: () => { if (box.open) run(); } };
}
