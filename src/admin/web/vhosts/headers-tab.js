// Headers tab of the vhost editor: live preview of the headers RustProxy sends to the
// backend and to the client, example values for %[variables] and diagnostic cards.
const HEADER_VARIABLE_NAMES = new Set(HEADER_VARIABLES.map(([name]) => name));
const HEADER_RESPONSE_ONLY = new Set(HEADER_VARIABLES.filter(([, only]) => only).map(([name]) => name));
let headerExampleContext = { member: "", location: "main", cache: "MISS" };

// Example values for header variables, based on the draft (first eligible backend…).
function headerExampleVars(context = headerExampleContext) {
  const members = (typeof balancingMembers === "function" ? balancingMembers() : []).filter(m => m.id);
  const member = members.find(m => m.id === context.member) || members.find(m => m.enabled && m.pool_eligible) || members[0];
  const hits = context.cache === "HIT";
  let algorithm = "least_connections";
  try { algorithm = str("algorithm") || algorithm; } catch { }
  return {
    srv_id: hits ? "-" : member?.id || "-", srv_url: hits ? "-" : member?.url || "-", location: context.location || "main",
    vhost: (() => { try { return str("id") || "vhost"; } catch { return "vhost"; } })(), lb_algorithm: algorithm,
    hash_key: algorithm === "hash" || algorithm === "ip_hash" ? "/media/a.mp3" : "-", client_ip: "203.0.113.10", country: "PL",
    req_id: "7f3a9c1e2b4d", method: "GET", host: (() => { try { return lines(read("hosts")?.value || "")[0] || "example.com"; } catch { return "example.com"; } })(),
    path: "/media/a.mp3", cache_status: context.cache, backend_time: hits ? "-" : "12.40ms"
  };
}
// Checks a header value and renders it with example variables.
function headerValueCheck(value, direction, vars = headerExampleVars()) {
  const text = String(value ?? "");
  if (!text.includes("%[")) return { dynamic: false, rendered: text };
  let rendered = "", rest = text;
  while (rest.includes("%[")) {
    const start = rest.indexOf("%["), end = rest.indexOf("]", start);
    if (end < 0) return { error: t("hdrErrUnterminated") };
    const name = rest.slice(start + 2, end);
    if (!HEADER_VARIABLE_NAMES.has(name)) return { error: t("hdrErrUnknown").replace("{name}", name) };
    if (direction === "request" && HEADER_RESPONSE_ONLY.has(name)) return { error: t("hdrErrResponseOnly").replace("{name}", name) };
    rendered += rest.slice(0, start) + (vars[name] || "-"); rest = rest.slice(end + 1);
  }
  return { dynamic: true, rendered: rendered + rest };
}
// Applies header rules to an ordered header list [{name, value, source, dynamic}].
function headerApplyRules(list, rules, source, direction, vars, stage) {
  for (const rule of rules || []) {
    if (!rule?.name) continue;
    const check = rule.op === "remove" ? { dynamic: false } : headerValueCheck(rule.value, direction, vars);
    if (check.error) continue;
    if (stage === "static" && check.dynamic) continue;
    if (stage === "dynamic" && !check.dynamic) continue;
    const lower = rule.name.toLowerCase();
    if (rule.op === "remove") { for (const item of list) if (item.name.toLowerCase() === lower && !item.removed) item.removed = source; continue; }
    if (rule.op === "set") for (const item of list) if (item.name.toLowerCase() === lower && !item.removed) item.removed = source;
    list.push({ name: rule.name, value: check.rendered, source, dynamic: check.dynamic });
  }
}

function headersPreview(parent) {
  const box = el("div", undefined, "vh-wide hdr-preview"); parent.append(box);
  const controls = el("div", undefined, "hdr-preview-controls"); box.append(controls);
  const select = (key, onChange) => { const label = el("label", undefined, "hdr-preview-control"), input = document.createElement("select"); label.append(text("span", key), input); controls.append(label); input.addEventListener("change", () => { onChange(input.value); render(); }); return input; };
  const memberSelect = select("hdrExampleBackend", value => { headerExampleContext.member = value; });
  const locationSelect = select("hdrExampleLocation", value => { headerExampleContext.location = value; });
  const cacheSelect = select("hdrExampleCache", value => { headerExampleContext.cache = value; });
  for (const value of ["MISS", "HIT", "BYPASS"]) { const o = el("option", value); o.value = value; cacheSelect.append(o); }
  const columns = el("div", undefined, "hdr-preview-columns"); box.append(columns);
  const column = (key, hint) => { const col = el("section", undefined, "hdr-preview-col"); col.append(text("h4", key), text("p", hint, "fine")); const listNode = el("ul", undefined, "hdr-preview-list"); col.append(listNode); columns.append(col); return listNode; };
  const requestList = column("hdrPreviewRequest", "hdrPreviewRequestHint"), responseList = column("hdrPreviewResponse", "hdrPreviewResponseHint");
  box.append(text("p", "hdrPreviewHelp", "fine"));
  box.append(text("p", "policyHeaderPreviewHelp", "fine"));
  const fillSelect = (node, options, current) => { node.replaceChildren(...options.map(([value, label]) => { const o = el("option", label); o.value = value; return o; })); node.value = options.some(([v]) => v === current) ? current : options[0]?.[0] ?? ""; return node.value; };
  const readRoutes = () => { try { return JSON.parse(read("paths")?.value || "[]"); } catch { return []; } };
  const safe = fn => { try { return fn(); } catch { return undefined; } };
  const renderList = (node, items, empty) => {
    node.replaceChildren();
    if (!items.length) { node.append(el("li", t(empty), "fine")); return; }
    for (const item of items) {
      const li = el("li", undefined, `hdr-line${item.removed ? " is-removed" : ""}${item.system ? " is-system" : ""}`);
      const code = el("code"); code.append(el("b", item.name), document.createTextNode(item.value === undefined ? "" : `: ${item.value}`)); li.append(code);
      const tags = el("span", undefined, "hdr-tags");
      tags.append(el("span", t(`hdrSource_${item.source}`), `hdr-tag is-${item.source}`));
      if (item.dynamic) tags.append(el("span", t("hdrTagDynamic"), "hdr-tag is-dynamic"));
      if (item.removed) tags.append(el("span", `${t("hdrTagRemoved")} (${t(`hdrSource_${item.removed}`)})`, "hdr-tag is-removed"));
      li.append(tags); node.append(li);
    }
  };
  const render = () => {
    const members = safe(() => balancingMembers()) || [];
    headerExampleContext.member = fillSelect(memberSelect, members.filter(m => m.id).map(m => [m.id, m.id]), headerExampleContext.member);
    const routes = readRoutes();
    headerExampleContext.location = fillSelect(locationSelect, [["main", t("rtMainSource")], ...routes.filter(r => r.id && !r.internal).map(r => [r.id, r.id])], headerExampleContext.location);
    cacheSelect.value = headerExampleContext.cache;
    const vars = headerExampleVars(), route = routes.find(r => r.id === headerExampleContext.location);
    const global = envelope?.config?.headers || {}, vhost = safe(() => vhostHeadersControl?.read()) || {}, location = route?.headers || {};
    // Request: static rules (global → vhost → location), then forwarding, then rules with variables.
    const request = [], requestVars = headerExampleVars({ ...headerExampleContext, cache: "MISS" });
    if (headerExampleContext.cache === "HIT") request.push({ name: t("hdrPreviewHitNoRequest"), value: undefined, source: "system", system: true });
    else for (const stage of ["static", "dynamic"]) {
      if (stage === "dynamic" && safe(() => yes("forward-client-ip"))) request.push({ name: "X-Forwarded-For / X-Real-IP", value: t("hdrForwardingValue"), source: "system", system: true });
      headerApplyRules(request, global.request, "global", "request", requestVars, stage);
      headerApplyRules(request, vhost.request, "vhost", "request", requestVars, stage);
      headerApplyRules(request, location.request, "location", "request", requestVars, stage);
    }
    // Response: static rules, diagnostics and identity, then rules with variables.
    const response = [];
    headerApplyRules(response, global.response, "global", "response", vars, "static");
    headerApplyRules(response, vhost.response, "vhost", "response", vars, "static");
    headerApplyRules(response, location.response, "location", "response", vars, "static");
    if (safe(() => yes("timing-headers"))) response.push({ name: "Server-Timing", value: "proxy;dur=1.8, upstream;dur=12.4", source: "diagnostics" });
    if (safe(() => yes("backend-header")) && vars.srv_id !== "-") response.push({ name: "X-Rust-Proxy-Backend", value: `${vars.vhost}/${vars.srv_id}`, source: "diagnostics" });
    if (safe(() => yes("backend-timing-header")) && vars.backend_time !== "-") response.push({ name: "X-RustProxy-Backend-Time", value: vars.backend_time, source: "diagnostics" });
    const serverMode = safe(() => str("server-mode")) || "inherit";
    const globalServer = envelope?.config?.server_header || { mode: "custom", value: "RustProxy" };
    const effectiveServer = serverMode === "inherit" ? globalServer : { mode: serverMode, value: safe(() => str("server-value")) };
    if (effectiveServer.mode === "custom") response.push({ name: "Server", value: effectiveServer.value || "RustProxy", source: serverMode === "inherit" ? "global" : "vhost" });
    else if (effectiveServer.mode === "preserve") response.push({ name: "Server", value: t("hdrServerPreserved"), source: "system", system: true });
    const requestId = safe(() => yes("diag-inherit")) ? envelope?.config?.diagnostic_headers?.request_id : safe(() => yes("diag-request_id"));
    if (requestId) response.push({ name: "X-Request-ID", value: vars.req_id, source: "diagnostics" });
    headerApplyRules(response, global.response, "global", "response", vars, "dynamic");
    headerApplyRules(response, vhost.response, "vhost", "response", vars, "dynamic");
    headerApplyRules(response, location.response, "location", "response", vars, "dynamic");
    renderList(requestList, request, "hdrPreviewNoneRequest");
    renderList(responseList, response, "hdrPreviewNoneResponse");
  };
  let pending = 0;
  const refresh = () => { cancelAnimationFrame(pending); pending = requestAnimationFrame(() => { if (box.isConnected) render(); }); };
  return { refresh };
}

// One switch as a card that shows the header it produces.
function diagnosticCard(parent, { name, key, checked, header, example, help, extra }) {
  const card = el("div", undefined, "hdr-card"), head = el("div", undefined, "hdr-card-head"); card.append(head);
  const input = field(head, name, key, checked, "checkbox", { switch: true });
  const sample = el("code", undefined, "hdr-card-sample"); sample.append(el("b", header), document.createTextNode(`: ${example}`)); card.append(sample);
  if (help) card.append(text("p", help, "fine"));
  let body = null; if (extra) { body = el("div", undefined, "vh-grid hdr-card-extra"); card.append(body); extra(body); }
  const sync = () => { card.classList.toggle("is-on", input.checked); if (body) body.hidden = !input.checked; };
  input.addEventListener("change", sync); sync(); parent.append(card); return input;
}

// The preview follows every edit in the editor and the Headers tab button.
for (const type of ["input", "change", "click"]) container.addEventListener(type, () => { headersPreviewControl?.refresh(); presetsRefresh(); });
$("vhost-tabs").addEventListener("click", () => headersPreviewControl?.refresh());
