let activeVhostBackendPopup = null;
function closeVhostBackendPopup(returnFocus = false) {
  const current = activeVhostBackendPopup;
  if (!current) return;
  activeVhostBackendPopup = null;
  current.trigger.setAttribute("aria-expanded", "false");
  current.node.remove();
  if (returnFocus && current.trigger.isConnected) current.trigger.focus();
}
function positionVhostBackendPopup() {
  const current = activeVhostBackendPopup;
  if (!current) return;
  const rect = current.trigger.getBoundingClientRect(), edge = 12, gap = 6;
  const width = Math.min(430, Math.max(0, window.innerWidth - edge * 2));
  const height = Math.min(current.node.scrollHeight, 360, Math.max(100, window.innerHeight - edge * 2));
  const below = window.innerHeight - rect.bottom - edge - gap;
  const above = rect.top - edge - gap;
  const placeAbove = below < height && above > below;
  const desiredTop = placeAbove ? rect.top - height - gap : rect.bottom + gap;
  current.node.style.width = `${width}px`;
  current.node.style.left = `${Math.max(edge, Math.min(rect.left, window.innerWidth - width - edge))}px`;
  current.node.style.top = `${Math.max(edge, Math.min(desiredTop, window.innerHeight - height - edge))}px`;
}
function vhostPopupHeading(label) {
  const heading = el("h4", label);
  heading.id = "vhost-backend-popup-heading";
  const headingRow = el("div", undefined, "vhost-backend-popup-heading");
  const closeButton = el("button", "×", "vhost-backend-popup-close");
  closeButton.type = "button";
  closeButton.setAttribute("aria-label", t("close"));
  closeButton.addEventListener("click", () => closeVhostBackendPopup(true));
  headingRow.append(heading, closeButton);
  return { heading, headingRow };
}
function refreshVhostProtocolPopup(current, vhost, members) {
  const backend = (vhost.backends || []).find(item => item.id === current.backendId);
  if (!backend) { closeVhostBackendPopup(); return; }
  const member = members.get(backend.id);
  const observed = upstreamProtocolBadgeText(backend, member);
  if (!current.protocolView) {
    const { heading, headingRow } = vhostPopupHeading(observed.label);
    const info = el("p", "", "fine vhost-backend-popup-hint");
    const list = el("ul", undefined, "vhost-backend-popup-list");
    const row = el("li", undefined, "vhost-backend-popup-row");
    const columns = el("div", undefined, "vhost-backend-popup-columns");
    const counters = [];
    for (const protocol of ["H1", "H2"]) {
      const field = el("div", undefined, "vhost-backend-popup-field");
      const value = el("span", "0");
      field.append(el("span", protocol), value);
      columns.append(field); counters.push(value);
    }
    row.append(columns); list.append(row);
    current.node.append(headingRow, info, list);
    current.node.setAttribute("aria-labelledby", heading.id);
    current.protocolView = { heading, info, list, counters };
  }
  const view = current.protocolView;
  const explanation = t(observed.recent ? "vhBackendProtocolRecent" : "vhBackendProtocolUnobserved");
  if (view.heading.textContent !== observed.label) view.heading.textContent = observed.label;
  if (view.info.textContent !== explanation) view.info.textContent = explanation;
  view.list.hidden = !observed.recent;
  if (observed.recent) {
    const totals = [member.upstream_protocol_http1_total || 0, member.upstream_protocol_http2_total || 0];
    totals.forEach((total, index) => {
      const label = String(total);
      if (view.counters[index].textContent !== label) view.counters[index].textContent = label;
    });
  }
  positionVhostBackendPopup();
}
function refreshVhostBackendPopup(status = latestStatus) {
  const current = activeVhostBackendPopup;
  if (!current) return;
  const vhost = (envelope?.config.vhosts || []).find(item => item.id === current.id);
  if (!vhost || !current.trigger.isConnected) { closeVhostBackendPopup(); return; }
  const pool = (status?.backend_pools || []).find(item => item.id === vhost.id);
  const members = new Map((pool?.members || []).map(member => [member.id, member]));
  if (current.backendId !== null) {
    refreshVhostProtocolPopup(current, vhost, members);
    return;
  }
  const { heading, headingRow } = vhostPopupHeading(`${t("vhBackendPopupTitle")} · ${vhost.id}`);
  const list = el("ul", undefined, "vhost-backend-popup-list");
  for (const backend of vhost.backends || []) {
    const member = members.get(backend.id);
    const row = el("li", undefined, "vhost-backend-popup-row");
    row.append(el("strong", backend.id, "vhost-backend-popup-name"));
    let address = "-", scheme = "-";
    try {
      const url = new URL(backend.url);
      scheme = url.protocol.replace(":", "").toUpperCase();
      const port = url.port || (scheme === "HTTPS" ? "443" : scheme === "HTTP" ? "80" : "");
      address = `${url.hostname}${port ? `:${port}` : ""}`;
    } catch { }
    const upstream = upstreamProtocolBadgeText(backend, member);
    const protocol = `${scheme} · ${upstream.mode}${upstream.observed ? ` → ${upstream.observed}` : ""}`;
    const statusCode = Number(member?.last_status);
    const hasStatus = member && Number.isInteger(statusCode) && statusCode >= 100 && statusCode <= 599;
    const httpResponse = hasStatus ? `HTTP ${statusCode}` : t("vhBackendPopupNoResponse");
    const statusLabel = !member ? t("vhHealthUnknown") : t(({
      up: "vhUp", down: "vhDown", disabled: "vhDisabled", checking: "vhChecking", draining: "vhDraining"
    })[member.status] || "vhHealthUnknown");
    const columns = el("div", undefined, "vhost-backend-popup-columns");
    for (const [key, value] of [
      ["vhBackendPopupAddress", address], ["vhBackendPopupProtocol", protocol],
      ["vhBackendPopupLastHttp", httpResponse], ["status", statusLabel]
    ]) {
      const field = el("div", undefined, "vhost-backend-popup-field");
      field.append(text("span", key), el("span", value));
      if (key === "vhBackendPopupLastHttp" && hasStatus) field.classList.add(statusCode >= 500 ? "has-error" : statusCode < 400 ? "has-success" : "");
      columns.append(field);
    }
    row.append(columns); list.append(row);
  }
  if (!list.children.length) list.append(el("li", t("vhBackendPopupEmpty"), "fine"));
  const foot = el("p", t("vhBackendPopupHint"), "fine vhost-backend-popup-hint");
  const closeFocused = current.node.querySelector(".vhost-backend-popup-close") === document.activeElement;
  current.node.replaceChildren(headingRow, list, foot);
  current.node.setAttribute("aria-labelledby", heading.id);
  if (closeFocused) headingRow.querySelector(".vhost-backend-popup-close")?.focus({ preventScroll: true });
  positionVhostBackendPopup();
}
function toggleVhostBackendPopup(id, trigger, backendId = null) {
  if (activeVhostBackendPopup?.trigger === trigger) { closeVhostBackendPopup(); return; }
  closeVhostBackendPopup();
  const node = el("section", undefined, "vhost-backend-popup");
  node.id = "vhost-backend-popup";
  node.setAttribute("role", "dialog");
  node.setAttribute("aria-modal", "false");
  trigger.setAttribute("aria-expanded", "true");
  activeVhostBackendPopup = { id, trigger, node, backendId, protocolView: null };
  document.body.append(node);
  refreshVhostBackendPopup();
}
function enableVhostBackendPopup(trigger, vhost, backendId = null) {
  trigger.dataset.vhostBackendTrigger = vhost.id;
  trigger.setAttribute("aria-haspopup", "dialog");
  trigger.setAttribute("aria-expanded", "false");
  trigger.setAttribute("aria-controls", "vhost-backend-popup");
  if (backendId === null) trigger.setAttribute("aria-label", `${t("vhBackendPopupOpen")}: ${vhost.id}`);
  trigger.addEventListener("click", () => toggleVhostBackendPopup(vhost.id, trigger, backendId));
}
document.addEventListener("pointerdown", event => {
  const current = activeVhostBackendPopup;
  if (current && !current.node.contains(event.target) && !current.trigger.contains(event.target)) closeVhostBackendPopup();
});
document.addEventListener("keydown", event => {
  if (event.key === "Escape" && activeVhostBackendPopup) { event.preventDefault(); event.stopPropagation(); closeVhostBackendPopup(true); }
});
window.addEventListener("resize", positionVhostBackendPopup);
document.addEventListener("scroll", event => {
  if (activeVhostBackendPopup && !activeVhostBackendPopup.node.contains(event.target)) positionVhostBackendPopup();
}, true);

const poolColumns = ["vhost", "backend", "status", "active", "requests", "errors", "latency", "traffic", "rate", "statuses", "p95", "cache", "probe", "causes", "protocol", "generation", "generationRequests", "generationAge", "rotations", "lastFailure", "lastRecovery"];
const poolOptionalColumns = ["rate", "p95", "probe", "causes", "protocol"];
const vhostSortColumns = ["id", "hostname", "status", "listeners", "certificate", "backends"];
const defaultPoolColumns = () => poolColumns.filter(key => !poolOptionalColumns.includes(key));
const defaultPoolTablePrefs = () => ({ sort: "vhost", descending: false, columns: defaultPoolColumns(), responsiveCharts: false });
const defaultVhostListPrefs = () => ({ sort: "id", descending: false });
let poolTablePrefs = defaultPoolTablePrefs(), vhostListPrefs = defaultVhostListPrefs(), poolPreferenceSaveRunning = false, poolPreferenceSaveQueued = false;
function normalizePoolTablePrefs(preferences) {
  const selected = Array.isArray(preferences?.backend_table_columns) ? preferences.backend_table_columns.filter(key => poolColumns.includes(key)) : [];
  return {
    sort: poolColumns.includes(preferences?.backend_table_sort) ? preferences.backend_table_sort : "vhost",
    descending: preferences?.backend_table_descending === true,
    columns: selected.length ? selected : defaultPoolColumns(),
    responsiveCharts: preferences?.backend_table_responsive_charts === true,
  };
}
function normalizeVhostListPrefs(preferences) {
  return { sort: vhostSortColumns.includes(preferences?.vhost_list_sort) ? preferences.vhost_list_sort : "id", descending: preferences?.vhost_list_descending === true };
}
function syncVhostSortDirection() {
  const control = $("vhost-sort-direction"); if (!control) return;
  control.textContent = vhostListPrefs.descending ? "↓" : "↑";
  control.setAttribute("aria-label", t(vhostListPrefs.descending ? "backendSortDescending" : "backendSortAscending"));
}
function applyPreferences(preferences) {
  // Updating backend columns should never reconstruct the unrelated Vhost list.
  // Keep any newer local column change while an earlier write is in flight.
  const nextPool = poolPreferenceSaveQueued ? poolTablePrefs : normalizePoolTablePrefs(preferences);
  const nextVhost = normalizeVhostListPrefs(preferences);
  const poolChanged = JSON.stringify(nextPool) !== JSON.stringify(poolTablePrefs);
  const vhostChanged = JSON.stringify(nextVhost) !== JSON.stringify(vhostListPrefs);
  poolTablePrefs = nextPool; vhostListPrefs = nextVhost;
  const poolSort = $("pool-sort"); if (poolSort) poolSort.value = poolTablePrefs.sort;
  const vhostSort = $("vhost-sort"); if (vhostSort) vhostSort.value = vhostListPrefs.sort;
  if (poolChanged) { syncPoolColumns(); syncPoolSortDirection(); preserveScrollAnchor(applyPoolTableView); }
  if (vhostChanged) { syncVhostSortDirection(); preserveScrollAnchor(render); }
}
async function saveVhostListPrefs() {
  if (!authenticated) return;
  try {
    const saved = await window.rustProxyPreferences.update({ vhost_list_sort: vhostListPrefs.sort, vhost_list_descending: vhostListPrefs.descending });
    vhostListPrefs = normalizeVhostListPrefs(saved); const sort = $("vhost-sort"); if (sort) sort.value = vhostListPrefs.sort; syncVhostSortDirection();
  } catch (error) { if (error.status !== 401) toast(error.message, true); }
}
async function savePoolTablePrefs() {
  if (!authenticated) return;
  poolPreferenceSaveQueued = true;
  if (poolPreferenceSaveRunning) return;
  poolPreferenceSaveRunning = true;
  try {
    while (poolPreferenceSaveQueued && authenticated) {
      poolPreferenceSaveQueued = false;
      const saved = await window.rustProxyPreferences.update({
        backend_table_columns: poolColumns.filter(key => poolTablePrefs.columns.includes(key)),
        backend_table_sort: poolTablePrefs.sort,
        backend_table_descending: poolTablePrefs.descending,
        backend_table_responsive_charts: poolTablePrefs.responsiveCharts,
      });
      if (!authenticated) return;
      if (!poolPreferenceSaveQueued) poolTablePrefs = normalizePoolTablePrefs(saved);
    }
    syncPoolColumns(); syncPoolSortDirection(); applyBackendOverviewView();
  } catch (error) { if (error.status !== 401) toast(error.message, true); }
  finally { poolPreferenceSaveRunning = false; }
}
function syncPoolColumns() {
  const visible = new Set(poolTablePrefs.columns);
  document.querySelectorAll("[data-pool-column]").forEach(node => { node.hidden = !visible.has(node.dataset.poolColumn); });
  document.querySelectorAll("[data-pool-column-toggle]").forEach(input => { input.checked = visible.has(input.dataset.poolColumnToggle); });
  const responsive = $("bo-responsive-charts"); if (responsive) responsive.checked = poolTablePrefs.responsiveCharts;
  $("bo-rows")?.closest(".bo-table")?.classList.toggle("bo-responsive-charts", poolTablePrefs.responsiveCharts && ["requests", "latency", "traffic"].some(key => visible.has(key)));
}
function syncPoolSortDirection() {
  for (const id of ["pool-sort-direction", "bo-sort-direction"]) {
    const control = $(id); if (!control) continue;
    control.textContent = poolTablePrefs.descending ? "↓" : "↑";
    control.setAttribute("aria-label", t(poolTablePrefs.descending ? "backendSortDescending" : "backendSortAscending"));
  }
}

let overviewViewsPending = false;
const overviewViewsHidden = () => typeof currentPanel !== "undefined" && currentPanel !== "overview";
function flushOverviewViews() { if (!overviewViewsPending) return; overviewViewsPending = false; if (latestStatus) renderStatus(latestStatus); else applyPoolTableView(); }
function applyPoolTableView() {
  if (overviewViewsHidden()) { overviewViewsPending = true; return; }
  for (const id of ["pool-sort", "bo-sort"]) { const control = $(id); if (control && control.value !== poolTablePrefs.sort) control.value = poolTablePrefs.sort; }
  applyBackendOverviewView();
  const body = $("pool-rows"); if (!body) return;
  const query = ($("pool-search")?.value || "").trim().toLowerCase();
  const key = $("pool-sort")?.value || poolTablePrefs.sort;
  const rows = [...body.querySelectorAll("tr")];
  rows.sort((left, right) => {
    const a = left.poolSort?.[key] ?? "", b = right.poolSort?.[key] ?? "";
    const result = typeof a === "number" && typeof b === "number" ? a - b : compareText(a, b);
    return poolTablePrefs.descending ? -result : result;
  });
  // Retain rows that are already ordered correctly. A needless detach of a
  // focused/anchored table row can jump the page even when sorting is unchanged.
  let cursor = body.firstElementChild;
  for (const row of rows) {
    if (row === cursor) cursor = cursor.nextElementSibling;
    else body.insertBefore(row, cursor);
  }
  let visible = 0;
  for (const row of rows) { const match = !query || (row.poolSearchValue || "").includes(query); row.hidden = !match; if (match) visible++; }
  syncPoolColumns(); syncPoolSortDirection();
  const empty = $("pool-empty");
  if (empty) { empty.textContent = query && rows.length && !visible ? t("backendSearchEmpty") : t("vhHealthEmpty"); empty.hidden = visible > 0 || (!rows.length && !document.querySelector("#backend-diagnostics-card:not([hidden])")); }
}
function initPoolTableTools() {
  buildBackendOverviewTools();
  for (const id of ["pool-sort", "bo-sort"]) {
    const sort = $(id); if (!sort) continue;
    sort.value = poolTablePrefs.sort;
    sort.addEventListener("change", () => { poolTablePrefs.sort = sort.value; void savePoolTablePrefs(); applyPoolTableView(); });
  }
  for (const id of ["pool-sort-direction", "bo-sort-direction"]) $(id)?.addEventListener("click", () => { poolTablePrefs.descending = !poolTablePrefs.descending; void savePoolTablePrefs(); applyPoolTableView(); });
  $("pool-search")?.addEventListener("input", applyPoolTableView);
  $("bo-search")?.addEventListener("input", applyBackendOverviewView);
  $("bo-open")?.addEventListener("click", () => setPanel("vhosts"));
  $("bo-responsive-charts")?.addEventListener("change", event => {
    poolTablePrefs.responsiveCharts = event.currentTarget.checked;
    syncPoolColumns(); applyBackendOverviewView(); void savePoolTablePrefs();
  });
  document.querySelectorAll("[data-pool-column-toggle]").forEach(input => input.addEventListener("change", () => {
    const visible = new Set(poolTablePrefs.columns);
    if (input.checked) visible.add(input.dataset.poolColumnToggle); else visible.delete(input.dataset.poolColumnToggle);
    if (!visible.size) { input.checked = true; toast(t("backendColumnsRequired"), true); return; }
    poolTablePrefs.columns = poolColumns.filter(key => visible.has(key));
    preserveScrollAnchor(() => { syncPoolColumns(); applyBackendOverviewView(); });
    void savePoolTablePrefs();
  }));
  syncPoolColumns(); syncPoolSortDirection();
}
const BO_SORT_LABELS = { vhost: "vhVhost", backend: "backend", status: "status", active: "vhActive", requests: "vhRequests", errors: "vhErrors", latency: "vhLatency", traffic: "vhTraffic", rate: "backendColRate", statuses: "backendColStatuses", p95: "backendColP95", cache: "backendColCache", probe: "backendColProbe", causes: "backendColCauses", protocol: "backendColProtocol", generation: "vhClientGeneration", generationRequests: "vhGenerationRequests", generationAge: "vhGenerationAge", rotations: "vhClientRotations", lastFailure: "vhLastFailure", lastRecovery: "vhLastRecovery" };
const BO_DETAIL_COLUMNS = ["generation", "generationRequests", "generationAge", "rotations", "lastFailure", "lastRecovery"];
const BO_SAMPLES = 30;
const boOpen = new Set(), boSeries = new Map();
let boSnapshot = null;
let boItems = [], boFilter = "all", boHasProxy = true;
function buildBackendOverviewTools() {
  const sort = $("bo-sort"), options = $("bo-column-options");
  if (sort && !sort.options.length) for (const key of poolColumns) { const option = el("option", t(BO_SORT_LABELS[key])); option.value = key; option.dataset.i18n = BO_SORT_LABELS[key]; sort.append(option); }
  if (options && !options.querySelector("[data-pool-column-toggle]")) for (const key of poolColumns) {
    const label = el("label", undefined, "check"), input = el("input"), text = el("span", t(BO_SORT_LABELS[key]));
    input.type = "checkbox"; input.dataset.poolColumnToggle = key; text.dataset.i18n = BO_SORT_LABELS[key]; label.append(input, text); options.append(label);
  }
}
const BO_CAUSES = [["http_5xx_total", "5xx"], ["timeouts_total", "timeout"], ["connect_errors_total", "connect"], ["tls_errors_total", "TLS"], ["dns_errors_total", "DNS"], ["io_errors_total", "I/O"], ["queue_timeouts_total", "queue"], ["capacity_rejections_total", "limit"], ["retry_attempts_total", "retry"]];
function boMs(value) {
  if (!(value > 0)) return "-";
  if (value >= 10000) return ">5 s";
  return value >= 1000 ? `${Number((value / 1000).toFixed(1))} s` : `${Math.round(value)} ms`;
}
function boPercent(part, total) {
  if (!(total > 0) || !(part > 0)) return "0%";
  const pct = part / total * 100;
  return pct < 0.1 ? "<0.1%" : `${pct.toFixed(pct < 10 ? 1 : 0)}%`;
}
function backendRequestRate(key, requests, snapshot, now, seen) {
  seen.add(key);
  const previous = backendRequestHistory.get(key);
  if (previous?.snapshot === snapshot) return previous.rate;
  const continuous = rustProxyRateSampling.continuous(previous, now, rustProxyRateSampling.cadence("overview_seconds"));
  const rate = continuous && requests >= previous.requests && now > previous.at ? (requests - previous.requests) / ((now - previous.at) / 1000) : previous?.rate || 0;
  backendRequestHistory.set(key, { ...rustProxyRateSampling.stamp(now), requests, snapshot, rate: continuous ? rate : 0 });
  return continuous ? rate : 0;
}
function backendExtraMetrics(pool, member, status, snapshot, now, seen) {
  const vhost = status.vhost_metrics?.[pool.id] || {}, cacheTotals = status.vhost_cache_totals?.[pool.id] || null;
  const classes = Array.isArray(vhost.status_classes) ? vhost.status_classes.map(value => Math.max(0, Number(value) || 0)) : [0, 0, 0, 0, 0];
  const classTotal = classes.reduce((sum, value) => sum + value, 0);
  const hits = Number(cacheTotals?.hits) || 0, misses = Number(cacheTotals?.misses) || 0, bypasses = Number(cacheTotals?.bypasses) || 0, lookups = hits + misses + bypasses;
  const cacheBytes = Math.max(0, Number(cacheTotals?.saved_body_bytes) || 0), originBytes = Math.max(0, Number(member.bytes_out) || 0), outBytes = cacheBytes + originBytes;
  const p95 = Number(vhost.p95_latency_ms) || 0, p99 = Number(vhost.p99_latency_ms) || 0;
  const probeOff = member.health_mode === "off", probeLatency = Number(member.latency_ms) || 0, probeAt = Number(member.last_probe_ms) || 0;
  const causes = BO_CAUSES.map(([field, label]) => ({ label, value: Math.max(0, Number(member[field]) || 0) })).filter(cause => cause.value > 0).sort((a, b) => b.value - a.value);
  const causeTotal = causes.filter(cause => cause.label !== "retry").reduce((sum, cause) => sum + cause.value, 0);
  const h1 = Math.max(0, Number(member.upstream_protocol_http1_total) || 0), h2 = Math.max(0, Number(member.upstream_protocol_http2_total) || 0);
  const protocol = member.upstream_protocol_observed === "h1" || member.upstream_protocol_observed === "h2" ? member.upstream_protocol_observed.toUpperCase() : "";
  const rate = backendRequestRate(`${pool.id}\u0000${member.id}`, Math.max(0, Number(member.requests) || 0), snapshot, now, seen);
  const hitRatio = lookups ? hits / lookups : -1, errorShare = classTotal ? (classes[3] + classes[4]) / classTotal : -1;
  return {
    rate, classes, classTotal, hits, misses, bypasses, lookups, cacheBytes, originBytes, outBytes, p95, p99, probeOff, probeLatency, probeAt, lastProbeResult: member.last_result || "", causes, causeTotal, h1, h2, protocol,
    sort: { rate, statuses: errorShare, p95, cache: hitRatio, probe: probeOff ? -1 : probeLatency, causes: causeTotal, protocol: h1 + h2 ? h2 / (h1 + h2) : -1 },
    text: {
      rate: `${rate.toFixed(rate < 10 ? 1 : 0)}/s`,
      statuses: classTotal ? ["2xx", "3xx", "4xx", "5xx"].map((label, index) => `${label} ${boPercent(classes[index + 1], classTotal)}`).join(" · ") : "-",
      p95: p95 ? `${boMs(p95)} / ${boMs(p99)}` : "-",
      cache: lookups || cacheBytes ? `HIT ${boPercent(hits, lookups)} · ${bytes(cacheBytes)} / ${bytes(originBytes)}` : "-",
      probe: probeOff || !(probeLatency > 0) ? "-" : `${probeLatency.toFixed(1)} ms`,
      causes: causes.length ? causes.map(cause => `${cause.label} ${cause.value}`).join(" · ") : "-",
      protocol: protocol ? `${protocol}${h1 + h2 ? ` · H2 ${boPercent(h2, h1 + h2)}` : ""}` : "-",
    },
  };
}
function boSeriesOf(item) { return item.series || { latency: [], inRate: [], outRate: [], requests: [] }; }
function boAgo(ms) {
  const seconds = Math.max(0, Math.floor((Date.now() - Number(ms)) / 1000));
  const value = seconds < 60 ? `${seconds} s` : seconds < 3600 ? `${Math.floor(seconds / 60)} min` : seconds < 86400 ? `${Math.floor(seconds / 3600)} h` : `${Math.floor(seconds / 86400)} d`;
  return t("backendAgo").replace("{value}", value);
}
const BO_SVG = "http://www.w3.org/2000/svg";
function boSvg(width, kind) {
  const svg = document.createElementNS(BO_SVG, "svg");
  svg.setAttribute("viewBox", `0 0 ${width} 20`); svg.setAttribute("class", `bo-spark bo-spark-${kind}`); svg.setAttribute("aria-hidden", "true");
  if (poolTablePrefs.responsiveCharts) svg.setAttribute("preserveAspectRatio", "none");
  boBaseline(svg, width, kind === "latency" ? 10 : 19);
  return svg;
}
function boBaseline(svg, width, y) {
  const line = document.createElementNS(BO_SVG, "line");
  line.setAttribute("class", "bo-base"); line.setAttribute("x1", "0"); line.setAttribute("x2", String(width)); line.setAttribute("y1", String(y)); line.setAttribute("y2", String(y));
  svg.append(line);
}
function boPoints(values, width, min, max) {
  const flat = max - min < max * 0.05, step = width / Math.max(1, values.length - 1);
  return values.map((value, index) => `${(index * step).toFixed(1)},${(flat ? 10 : 17 - ((value - min) / (max - min)) * 14).toFixed(1)}`).join(" ");
}
function boSparkline(history, current) {
  const svg = boSvg(120, "latency"), samples = history.filter(value => value > 0);
  if (!(current > 0) || samples.length < 3) return svg;
  const line = document.createElementNS(BO_SVG, "polyline");
  line.setAttribute("points", boPoints(samples, 120, Math.min(...samples), Math.max(...samples)));
  svg.append(line); return svg;
}
function boBars(values) {
  const svg = boSvg(84, "bars"), max = Math.max(0, ...values);
  if (values.length < 3 || max <= 0) return svg;
  const width = 84 / values.length;
  values.forEach((value, index) => {
    const bar = document.createElementNS(BO_SVG, "rect"), height = value > 0 ? Math.max(1.5, value / max * 18) : 0;
    bar.setAttribute("x", (index * width + width * 0.15).toFixed(1)); bar.setAttribute("width", (width * 0.7).toFixed(1));
    bar.setAttribute("y", (20 - height).toFixed(1)); bar.setAttribute("height", height.toFixed(1)); svg.append(bar);
  });
  return svg;
}
function boTrafficChart(inSamples, outSamples) {
  const svg = boSvg(96, "traffic"), max = Math.max(0, ...inSamples, ...outSamples);
  if (inSamples.length < 3 || max <= 0) return svg;
  for (const [values, kind] of [[inSamples, "in"], [outSamples, "out"]]) {
    const line = document.createElementNS(BO_SVG, "polyline"), step = 96 / (values.length - 1);
    line.setAttribute("class", `bo-line-${kind}`);
    line.setAttribute("points", values.map((value, index) => `${(index * step).toFixed(1)},${(18 - (value / max) * 16).toFixed(1)}`).join(" "));
    svg.append(line);
  }
  return svg;
}
function renderBackendOverview(items, hasProxy, snapshot = null, apply = true) {
  boItems = items; boHasProxy = hasProxy !== false;
  const seen = new Set(), sample = snapshot === null || snapshot !== boSnapshot;
  boSnapshot = snapshot;
  const push = (list, value) => { list.push(value); if (list.length > BO_SAMPLES) list.shift(); };
  for (const item of items) {
    seen.add(item.key);
    const series = boSeries.get(item.key) || { latency: [], inRate: [], outRate: [], requests: [], lastRequests: null };
    if (sample) {
      push(series.latency, item.latency); push(series.inRate, item.trafficIn || 0); push(series.outRate, item.trafficOut || 0);
      push(series.requests, series.lastRequests === null ? 0 : Math.max(0, item.requests - series.lastRequests)); series.lastRequests = item.requests;
    }
    boSeries.set(item.key, series);
    item.series = series;
  }
  for (const key of boSeries.keys()) if (!seen.has(key)) boSeries.delete(key);
  for (const key of boOpen) if (!seen.has(key)) boOpen.delete(key);
  $("backend-overview-card")?.classList.toggle("is-no-proxy", !boHasProxy);
  if (apply) applyBackendOverviewView();
}
function boStack(parts) {
  const track = el("div", undefined, "bo-stack"), total = parts.reduce((sum, [value]) => sum + value, 0);
  if (total > 0) for (const [value, kind] of parts) if (value > 0) { const part = el("i", undefined, `is-${kind}`); part.style.flexGrow = String(value); part.style.minWidth = "2px"; track.append(part); }
  return track;
}
function boRing(ratio) {
  const svg = document.createElementNS(BO_SVG, "svg"), radius = 8, length = 2 * Math.PI * radius;
  svg.setAttribute("viewBox", "0 0 20 20"); svg.setAttribute("class", "bo-ring"); svg.setAttribute("aria-hidden", "true");
  for (const kind of ["track", "value"]) {
    const circle = document.createElementNS(BO_SVG, "circle");
    circle.setAttribute("cx", "10"); circle.setAttribute("cy", "10"); circle.setAttribute("r", String(radius)); circle.setAttribute("class", `bo-ring-${kind}`);
    if (kind === "value") { circle.setAttribute("stroke-dasharray", `${(Math.max(0, Math.min(1, ratio)) * length).toFixed(2)} ${length.toFixed(2)}`); circle.setAttribute("transform", "rotate(-90 10 10)"); }
    svg.append(circle);
  }
  return svg;
}
const BO_EXTRA_CELLS = {
  rate(cell, extra) { cell.className = "is-num"; cell.textContent = extra.text.rate; if (!(extra.rate > 0)) cell.classList.add("is-zero"); },
  statuses(cell, extra) {
    cell.className = "bo-statuses"; cell.title = `${t("backendVhostScope")}\n${["1xx", "2xx", "3xx", "4xx", "5xx"].map((label, index) => `${label}: ${extra.classes[index]}`).join("\n")}`;
    if (!extra.classTotal) { cell.append(el("span", "-", "is-zero")); return; }
    const top = el("div", undefined, "bo-meter-top"), issues = el("small");
    top.append(el("span", `2xx ${boPercent(extra.classes[1], extra.classTotal)}`));
    for (const [index, kind] of [[3, "warn"], [4, "bad"]]) if (extra.classes[index] > 0) issues.append(el("b", `${index + 1}xx ${boPercent(extra.classes[index], extra.classTotal)}`, `is-${kind}`));
    if (!issues.children.length) issues.textContent = "4xx/5xx 0%";
    top.append(issues); cell.append(top, boStack([[extra.classes[0] + extra.classes[1], "ok"], [extra.classes[2], "info"], [extra.classes[3], "warn"], [extra.classes[4], "bad"]]));
  },
  p95(cell, extra) {
    cell.className = "bo-pair"; cell.title = `${t("backendVhostScope")} · ${t("backendBucketBound")}`;
    if (!extra.p95) { cell.append(el("span", "-", "is-zero")); return; }
    cell.append(el("span", boMs(extra.p95)), el("small", `p99 ${boMs(extra.p99)}`));
  },
  probe(cell, extra) {
    cell.className = "bo-pair";
    if (extra.probeOff || !(extra.probeLatency > 0)) { cell.append(el("span", "-", "is-zero")); return; }
    cell.title = extra.lastProbeResult; cell.append(el("span", `${extra.probeLatency.toFixed(1)} ms`));
    if (extra.probeAt > 0) cell.append(el("small", boAgo(extra.probeAt)));
  },
  cache(cell, extra) {
    cell.className = "bo-cache";
    cell.title = `${t("backendVhostScope")}\nHIT ${extra.hits} · MISS ${extra.misses} · BYPASS ${extra.bypasses}\nCACHE ${bytes(extra.cacheBytes)} (${boPercent(extra.cacheBytes, extra.outBytes)}) · ORIGIN ${bytes(extra.originBytes)}`;
    if (!extra.lookups && !extra.cacheBytes) { cell.append(el("span", "-", "is-zero")); return; }
    const wrap = el("div", undefined, "bo-chartcell"), hit = el("div", undefined, "bo-cache-hit"), text = el("div", undefined, "bo-traffic-text");
    hit.append(boRing(extra.lookups ? extra.hits / extra.lookups : 0), el("span", extra.lookups ? boPercent(extra.hits, extra.lookups) : "-"));
    const line = (kind, label, value) => { const row = el("div", undefined, `bo-${kind}`); row.append(el("span", label), el("b", bytes(value), value > 0 ? "" : "is-zero")); return row; };
    text.append(line("hit", "CACHE", extra.cacheBytes), line("origin", "ORIGIN", extra.originBytes));
    wrap.append(hit, text); cell.append(wrap);
  },
  causes(cell, extra) {
    cell.className = "bo-causes"; cell.title = extra.text.causes;
    if (!extra.causes.length) { cell.append(el("span", "-", "is-zero")); return; }
    const wrap = el("div", undefined, "bo-causes-content");
    for (const cause of extra.causes.slice(0, 3)) { const chip = el("span", undefined, `bo-cause${cause.label === "retry" ? " is-soft" : ""}`); chip.append(cause.label, el("b", String(cause.value))); wrap.append(chip); }
    if (extra.causes.length > 3) wrap.append(el("small", `+${extra.causes.length - 3}`));
    cell.append(wrap);
  },
  protocol(cell, extra) {
    cell.className = "bo-pair"; cell.title = `H1 ${extra.h1} · H2 ${extra.h2}`;
    if (!extra.protocol) { cell.append(el("span", "-", "is-zero")); return; }
    cell.append(el("span", extra.protocol));
    if (extra.h1 + extra.h2) cell.append(el("small", `H2 ${boPercent(extra.h2, extra.h1 + extra.h2)}`));
  },
};
// Keep filter buttons and keyed table rows mounted between live samples.
// Replacing them every few seconds discards keyboard focus and browser scroll anchors.
const BO_FILTERS = [["all", "backendFilterAll"], ["up", "vhUp"], ["down", "vhDown"], ["other", "backendFilterOther"]];
function syncBackendOverviewFilters(filters, counts) {
  if (filters.getAttribute("aria-label") !== t("backendFilterLabel")) filters.setAttribute("aria-label", t("backendFilterLabel"));
  for (const [key, label] of BO_FILTERS) {
    let chip = [...filters.children].find(button => button.dataset.boFilter === key);
    if (!chip) {
      chip = el("button", undefined, `bo-chip is-${key}`);
      chip.type = "button"; chip.dataset.uiIconName = "none"; chip.dataset.boFilter = key;
      chip.append(el("span"), el("b"));
      chip.addEventListener("click", () => { boFilter = key; applyBackendOverviewView(); });
      filters.append(chip);
    }
    const pressed = String(boFilter === key);
    if (chip.getAttribute("aria-pressed") !== pressed) chip.setAttribute("aria-pressed", pressed);
    const title = chip.querySelector("span"), count = chip.querySelector("b");
    if (title.textContent !== t(label)) title.textContent = t(label);
    if (count.textContent !== String(counts[key])) count.textContent = String(counts[key]);
    count.classList.toggle("is-zero", !counts[key]);
  }
}
function syncBackendOverviewRows(body, rendered) {
  const rowKey = row => row.dataset.boRowKey !== undefined ? `row:${row.dataset.boRowKey}` : `detail:${row.dataset.boDetailKey}`;
  const existing = new Map([...body.children].map(row => [rowKey(row), row]));
  const rows = rendered.map(next => {
    const key = rowKey(next);
    const current = existing.get(key);
    if (!current || current.children.length !== next.children.length || current.dataset.boColumns !== next.dataset.boColumns) return next;
    if (current.className !== next.className) current.className = next.className;
    for (let index = 0; index < current.cells.length; index++) {
      const cell = current.cells[index], updated = next.cells[index];
      if (cell.className !== updated.className) cell.className = updated.className;
      if (cell.title !== updated.title) cell.title = updated.title;
      if (cell.colSpan !== updated.colSpan) cell.colSpan = updated.colSpan;
      if (updated.dataset.boColumn && cell.dataset.boColumn !== updated.dataset.boColumn) cell.dataset.boColumn = updated.dataset.boColumn;
      if (updated.dataset.boColumn === "toggle") {
        // The expansion control itself must survive refreshes, not just regain focus.
        const button = cell.querySelector("button"), nextButton = updated.querySelector("button");
        if (button && nextButton) {
          if (button.getAttribute("aria-expanded") !== nextButton.getAttribute("aria-expanded")) button.setAttribute("aria-expanded", nextButton.getAttribute("aria-expanded"));
        } else cell.replaceChildren(...updated.childNodes);
      } else if (cell.innerHTML !== updated.innerHTML) {
        cell.replaceChildren(...updated.childNodes);
      }
    }
    return current;
  });
  // Do not detach rows already in the correct position: moving a focused row
  // needlessly also breaks the scroll anchor on some browsers.
  let cursor = body.firstElementChild;
  for (const row of rows) {
    if (row === cursor) cursor = cursor.nextElementSibling;
    else body.insertBefore(row, cursor);
  }
  while (cursor) { const next = cursor.nextElementSibling; cursor.remove(); cursor = next; }
}
function applyBackendOverviewView() {
  if (overviewViewsHidden()) { overviewViewsPending = true; return; }
  const body = $("bo-rows"); if (!body) return;
  const visibleColumns = new Set(poolTablePrefs.columns);
  const query = ($("bo-search")?.value || "").trim().toLowerCase();
  const focusKey = document.activeElement?.dataset?.boKey, hadFocus = Boolean(focusKey) && body.contains(document.activeElement);
  const counts = { all: boItems.length, up: 0, down: 0, other: 0 };
  for (const item of boItems) counts[item.group]++;
  const summary = $("bo-summary"); if (summary) summary.textContent = boItems.length ? t("backendSummary").replace("{up}", counts.up).replace("{total}", boItems.length) : "";
  const filters = $("bo-filters");
  if (filters) syncBackendOverviewFilters(filters, counts);
  const key = poolTablePrefs.sort;
  const list = boItems.filter(item => (boFilter === "all" || item.group === boFilter) && (!query || item.search.includes(query)));
  list.sort((left, right) => {
    const a = left.sort[key] ?? "", b = right.sort[key] ?? "";
    const result = typeof a === "number" && typeof b === "number" ? a - b : compareText(a, b);
    return poolTablePrefs.descending ? -result : result;
  });
  const showIdentity = visibleColumns.has("vhost") || visibleColumns.has("backend"), showEvent = visibleColumns.has("lastFailure") || visibleColumns.has("lastRecovery");
  const detailColumns = BO_DETAIL_COLUMNS.filter(column => visibleColumns.has(column)), expandable = detailColumns.length > 0;
  const columns = [
    expandable && ["toggle", ""], showIdentity && ["identity", `${visibleColumns.has("vhost") ? t("vhVhost") : ""}${visibleColumns.has("vhost") && visibleColumns.has("backend") ? " / " : ""}${visibleColumns.has("backend") ? t("backend") : ""}`],
    visibleColumns.has("status") && ["status", t("status")], visibleColumns.has("active") && ["active", t("vhActive"), true], visibleColumns.has("requests") && ["requests", t("vhRequests"), true],
    visibleColumns.has("rate") && ["rate", t("backendColRate"), true], visibleColumns.has("errors") && ["errors", t("vhErrors")], visibleColumns.has("statuses") && ["statuses", t("backendColStatuses")], visibleColumns.has("latency") && ["latency", t("vhLatency")],
    visibleColumns.has("p95") && ["p95", t("backendColP95"), true], visibleColumns.has("probe") && ["probe", t("backendColProbe"), true], visibleColumns.has("cache") && ["cache", t("backendColCache")], visibleColumns.has("traffic") && ["traffic", t("vhTraffic"), true],
    visibleColumns.has("causes") && ["causes", t("backendColCauses")], visibleColumns.has("protocol") && ["protocol", t("backendColProtocol")], showEvent && ["event", t("backendLastEvent")],
  ].filter(Boolean);
  const head = $("bo-head");
  if (head && (head.children.length !== columns.length || columns.some(([id, label], index) => head.children[index].dataset.boColumn !== id || head.children[index].textContent !== label))) {
    head.replaceChildren(...columns.map(([id, label, numeric]) => { const th = el("th", label, numeric ? "is-num" : ""); th.dataset.boColumn = id; if (id === "toggle") th.setAttribute("aria-label", t("backendDetailsToggle")); return th; }));
  }
  const columnSignature = columns.map(([id]) => id).join("|");
  const rows = [];
  for (const item of list) {
    const row = el("tr", undefined, `bo-row is-${item.tone}${item.disabled ? " is-disabled" : ""}`), open = expandable && boOpen.has(item.key);
    row.dataset.boRowKey = item.key; row.dataset.boColumns = columnSignature;
    for (const [id] of columns) {
      const cell = el("td"); cell.dataset.boColumn = id;
      if (id === "toggle") {
        const button = el("button", undefined, "bo-expand"); button.type = "button"; button.dataset.uiIconName = "none"; button.dataset.boKey = item.key;
        button.setAttribute("aria-expanded", String(open)); button.setAttribute("aria-label", t("backendDetailsToggle")); button.title = t("backendDetailsToggle"); button.dataset.i18nAria = "backendDetailsToggle"; button.dataset.i18nTitle = "backendDetailsToggle";
        button.addEventListener("click", () => { if (boOpen.has(item.key)) boOpen.delete(item.key); else boOpen.add(item.key); applyBackendOverviewView(); });
        cell.append(button);
      } else if (id === "identity") {
        cell.className = "bo-identity"; const name = el("div", visibleColumns.has("vhost") ? item.vhost : item.backend, "bo-name"); name.title = item.vhost; cell.append(name);
        if (visibleColumns.has("vhost") && visibleColumns.has("backend")) { const identityTitle = `${t("vhVhost")}: ${item.vhost}\n${t("backend")}: ${item.backend}`; name.title = identityTitle; cell.title = identityTitle; cell.dataset.backendName = item.backend; }
        if (visibleColumns.has("vhost") && visibleColumns.has("backend")) { const sub = el("div", item.backend, "bo-sub"); sub.title = item.backend; cell.append(sub); }
      } else if (id === "status") {
        const badge = el("span", item.label, `bo-badge is-${item.tone}`); badge.title = item.title; badge.prepend(el("i")); cell.append(badge);
      } else if (id === "active") { cell.className = "is-num"; cell.textContent = item.activeText; }
      else if (id === "requests") {
        cell.className = "bo-requests"; const wrap = el("div", undefined, "bo-chartcell");
        wrap.append(boBars(boSeriesOf(item).requests), el("span", String(item.requests))); wrap.title = t("backendRequestsTrend"); cell.append(wrap);
      }
      else if (id === "errors") {
        const pct = item.requests ? item.errors / item.requests * 100 : 0, top = el("div", undefined, "bo-meter-top"), track = el("div", undefined, "bo-meter"), fill = el("i");
        top.append(el("span", String(item.errors), item.errors ? "" : "is-zero"), el("small", item.errors ? (pct < 0.1 ? "<0.1%" : `${pct.toFixed(pct < 10 ? 1 : 0)}%`) : "0%"));
        fill.style.width = `${item.errors ? Math.min(100, Math.max(4, pct)) : 0}%`; if (pct >= 5) fill.className = "is-high"; track.append(fill); cell.className = "bo-errors"; cell.append(top, track);
      } else if (id === "latency") {
        cell.className = "bo-latency"; const wrap = el("div", undefined, "bo-latency-content");
        wrap.append(el("span", item.latency > 0 ? `${item.latency.toFixed(1)} ms` : "-", item.latency > 0 ? "" : "is-zero"), boSparkline(boSeriesOf(item).latency, item.latency)); cell.append(wrap);
      } else if (id === "traffic") {
        cell.className = "bo-traffic"; const wrap = el("div", undefined, "bo-chartcell"), text = el("div", undefined, "bo-traffic-text"); wrap.title = `${rateBytes(item.traffic)}/s`;
        const line = (kind, label, value) => { const row = el("div", undefined, `bo-${kind}`); row.append(el("span", label), el("b", `${rateBytes(value)}/s`, value > 0 ? "" : "is-zero")); return row; };
        text.append(line("in", "IN", item.trafficIn || 0), line("out", "OUT", item.trafficOut || 0));
        wrap.append(boTrafficChart(boSeriesOf(item).inRate, boSeriesOf(item).outRate), text); cell.append(wrap);
      }
      else if (id in BO_EXTRA_CELLS) BO_EXTRA_CELLS[id](cell, item.extra);
      else if (id === "event") {
        cell.className = "bo-event";
        if (item.lastFailureMs && item.lastFailureMs >= item.lastRecoveryMs) { const line = el("span", item.lastFailureClass || t("backendEventFailed"), "is-failed"); line.title = item.lastFailureDetail || ""; cell.append(line, el("small", boAgo(item.lastFailureMs))); }
        else if (item.lastRecoveryMs) cell.append(el("span", t("backendEventRecovered"), "is-recovered"), el("small", boAgo(item.lastRecoveryMs)));
        else cell.append(el("span", t("backendEventNone"), "is-zero"));
      }
      row.append(cell);
    }
    rows.push(row);
    if (open) {
      const detail = el("tr", undefined, "bo-detail-row"), cell = el("td"), grid = el("div", undefined, "bo-detail-grid"); cell.colSpan = Math.max(1, columns.length);
      detail.dataset.boDetailKey = item.key; detail.dataset.boColumns = columnSignature;
      const values = { generation: item.generation, generationRequests: item.generationRequests, generationAge: item.generationAgeText, rotations: item.rotations, lastFailure: item.lastFailureText, lastRecovery: item.lastRecoveryText };
      for (const column of detailColumns) { const entry = el("div", undefined, "bo-detail-item"), value = el("b", String(values[column] ?? "-")); if (column === "lastFailure" && item.lastFailureMs) { value.className = "is-failed"; value.title = item.lastFailureDetail || ""; } else if (column === "lastRecovery" && item.lastRecoveryMs) value.className = "is-recovered"; entry.append(el("span", t(BO_SORT_LABELS[column])), value); grid.append(entry); }
      cell.append(grid); detail.append(cell); rows.push(detail);
    }
  }
  const scroller = body.closest(".table-scroll"), scrollTop = scroller?.scrollTop ?? 0, scrollLeft = scroller?.scrollLeft ?? 0;
  syncBackendOverviewRows(body, rows);
  // Sorting or filtering can change the table height; preserve the user's
  // scroll position, but avoid forced layout for an untouched scroll offset.
  if (scroller && (scrollTop || scrollLeft)) { if (scroller.scrollTop !== scrollTop) scroller.scrollTop = scrollTop; if (scroller.scrollLeft !== scrollLeft) scroller.scrollLeft = scrollLeft; }
  if (hadFocus && document.activeElement?.dataset?.boKey !== focusKey) [...body.querySelectorAll(".bo-expand")].find(button => button.dataset.boKey === focusKey)?.focus({ preventScroll: true });
  const empty = $("bo-empty");
  if (empty) { empty.textContent = boItems.length ? t("backendSearchEmpty") : t("vhHealthEmpty"); empty.hidden = list.length > 0 || !boHasProxy; }
  const toggleAll = document.querySelectorAll("#bo-column-options [data-pool-column-toggle]"); toggleAll.forEach(input => { input.checked = visibleColumns.has(input.dataset.poolColumnToggle); });
}
async function toggleVhostEnabled(vhost) {
  if (!envelope || busy) return;
  const next = structuredClone(envelope.config), target = (next.vhosts || []).find(item => item.id === vhost.id);
  if (!target) return;
  target.enabled = vhost.enabled === false;
  if (await saveSection("vhosts", next.vhosts || [])) render();
}

const VHOST_PROTOCOL_FRESH_MS = 5 * 60 * 1000;
function upstreamProtocolBadgeText(backend, member, now = Date.now()) {
  const mode = { http1: "H1", auto: "AUTO", http2: "H2 compatible", h2: "H2 only" }[backend.protocol || "http1"] || "H1";
  const seen = Number(member?.upstream_protocol_last_seen_ms);
  const recent = member && (member.upstream_protocol_observed === "h1" || member.upstream_protocol_observed === "h2") &&
    Number.isFinite(seen) && seen > 0 && now >= seen && now - seen <= VHOST_PROTOCOL_FRESH_MS;
  const observed = recent ? member.upstream_protocol_observed.toUpperCase() : null;
  return { label: `${backend.id} · ${mode} → ${observed || "?"}`, recent, mode, observed };
}
function renderUpstreamProtocolBadges(status) {
  const members = new Map((status.backend_pools || []).flatMap(pool => (pool.members || []).map(member =>
    [`${pool.id}\u0000${member.id}`, member])));
  const now = Date.now();
  document.querySelectorAll("[data-upstream-protocol-vhost]").forEach(node => {
    const vhost = node.dataset.upstreamProtocolVhost, id = node.dataset.upstreamProtocolBackend;
    const backend = (envelope?.config.vhosts || []).find(host => host.id === vhost)?.backends?.find(item => item.id === id);
    if (!backend) return;
    const member = members.get(`${vhost}\u0000${id}`);
    const observed = upstreamProtocolBadgeText(backend, member, now);
    if (node.textContent !== observed.label) node.textContent = observed.label;
    node.dataset.observed = String(!!observed.recent);
  });
}
function render() {
  closeVhostBackendPopup();
  if (!envelope) return;
  if (!initialized) load(defaults(), [], false);
  const config = envelope.config;
  const configuredHasProxySource = (config.vhosts || []).some(vhost =>
    vhostRequiresProxy(vhost)
  );
  const diagnosticsCard = $("backend-diagnostics-card");
  diagnosticsCard?.classList.toggle("is-no-proxy", !configuredHasProxySource);
  $("backend-overview-card")?.classList.toggle("is-no-proxy", !configuredHasProxySource);
  const query = ($("vhost-search")?.value || "").trim().toLowerCase();
  const visibleVhosts = (config.vhosts || []).filter(v => {
    if (!query) return true;
    const haystack = [
      v.id,
      ...(v.frontend?.hosts || []),
      ...(v.backends || []).flatMap(backend => [backend.id, backend.url]),
      v.source?.web_service_id,
      ...(v.routes || []).map(route => route.source?.web_service_id),
    ].filter(Boolean).join(" ").toLowerCase();
    return haystack.includes(query);
  });
  const sortValue = v => ({
    id: String(v.id || "").toLowerCase(),
    hostname: String(v.frontend?.hosts?.[0] || "").toLowerCase(),
    status: v.enabled === false ? 1 : 0,
    listeners: (v.frontend?.listener_ids || []).join(" ").toLowerCase(),
    certificate: String(v.certificate_id || "").toLowerCase(),
    backends: Number(v.backends?.length || 0),
  }[vhostListPrefs.sort]);
  visibleVhosts.sort((left, right) => {
    const a = sortValue(left), b = sortValue(right); const result = typeof a === "number" && typeof b === "number" ? a - b : compareText(a, b);
    return vhostListPrefs.descending ? -result : result;
  });
  const cards = visibleVhosts.map(v => {
    const box = el("article", undefined, "vhost-card"); box.dataset.vhostCard = v.id;
    const head = el("div", undefined, "vhost-card-head"), identity = el("div", undefined, "vhost-card-identity");
    const title = el("div", undefined, "vhost-title-line"); title.append(el("strong", v.id, "entity-title"));
    const state = el("span", t(v.enabled === false ? "vhDisabled" : "vhEnabled"), `pill ${v.enabled === false ? "" : "live"}`); title.append(state);
    if (v.source?.type === "web_server") title.append(el("span", `${t("webServer")}: ${v.source.web_service_id}`, "pill"));
    identity.append(title, el("div", (v.frontend?.hosts || []).join(", ") || "-", "vhost-hosts")); head.append(identity);
    const actions = el("div", undefined, "entity-actions");
    const configuredHosts = (v.frontend?.hosts || []).filter(Boolean);
    const browseHost = configuredHosts.find(host => !host.startsWith("*")) || configuredHosts.find(host => host.startsWith("*."))?.slice(2) || null;
    const configuredEndpoints = (v.frontend?.listener_ids || []).map(id => config.listeners?.endpoints?.find(endpoint => endpoint.id === id)).filter(Boolean);
    const browseTls = configuredEndpoints.some(endpoint => endpoint.binding?.tls === true);
    const openButton = button("vhOpenBrowser", () => { if (browseHost) window.open(`${browseTls ? "https" : "http"}://${browseHost}/`, "_blank", "noopener,noreferrer"); });
    openButton.disabled = !browseHost || v.enabled === false;
    const quickToggle = button(v.enabled === false ? "vhQuickEnable" : "vhQuickDisable", () => toggleVhostEnabled(v), `quiet vhost-quick-toggle ${v.enabled === false ? "is-enable" : "is-disable"}`);
    quickToggle.setAttribute("aria-pressed", String(v.enabled !== false));
    actions.append(quickToggle, openButton, button("edit", () => { window.rustProxyDrafts.prepare(); load(structuredClone(v)); }), button("copyEntry", () => { window.rustProxyDrafts.prepare(); const copy = structuredClone(v); copy.id = ""; copy.frontend = { ...(copy.frontend || {}), hosts: [] }; copy.certificate_id = null; copy.allow_certificate_mismatch = false; copy.www_redirect_target = null; load(copy); }), button("remove", async () => {
      if (busy || !(await appConfirm(t("vhDelete"), { danger: true }))) return;
      const next = structuredClone(envelope.config); next.vhosts = (next.vhosts || []).filter(item => item.id !== v.id);
      if (await saveSection("vhosts", next.vhosts || [])) { if (editing === v.id) load(); render(); }
    }), button("liveLogs", () => window.rustProxyLogs.open(v.id)), button("vhPurgeCache", () => purge(v.id))); head.append(actions); box.append(head);

    const details = el("div", undefined, "vhost-detail-strip");
    const selectedEndpoints = (v.frontend?.listener_ids || []).map(id =>
      config.listeners?.endpoints?.find(e => e.id === id) || { id }
    );
    const listeners = selectedEndpoints.map(endpoint => {
      const addresses = [endpoint.binding?.address, ...(endpoint.additional_addresses || [])].filter(Boolean).join(", ");
      return `${endpoint.name || endpoint.id} · ${addresses || t("listenerMissing")}`;
    });
    const supportsH2 = selectedEndpoints.some(endpoint => endpoint.binding?.http2);
    const supportsH3 = selectedEndpoints.some(endpoint => endpoint.binding?.http3);
    const protocols = [
      "HTTP/1.1",
      v.http2_enabled !== false && supportsH2 ? "H2" : null,
      v.http3_enabled !== false && supportsH3 ? "H3" : null,
    ].filter(Boolean).join(" + ");
    const tlsPolicy = v.tls_policy ? [v.tls_policy.tls12 ? "TLS 1.2" : null, v.tls_policy.tls13 ? "TLS 1.3" : null].filter(Boolean).join(" + ") : t("inherit");
    const detailItems = [
      ["vhListeners", listeners.join(" | ") || "-"],
      ["vhProtocols", protocols],
      ["tlsPolicy", tlsPolicy],
      ["vhCertificate", v.certificate_id || t("vhCertificateDefault")],
      ["vhAclProfile", v.acl_profile_id ? ((config.acl_profiles || []).find(profile => profile.id === v.acl_profile_id)?.name || v.acl_profile_id) : t("vhAclProfileNone")],
      ["cache", v.cache?.enabled === true ? t("enabled") : v.cache?.enabled === false ? t("notEnabled") : t("inherit")],
      ["vhBackendPool", v.source?.type === "web_server"
        ? ((v.routes || []).some(locationRequiresProxy) && (v.backends || []).length
          ? `${t("webServer")} + ${(v.backends || []).length}`
          : t("webServer"))
        : `${(v.backends || []).length}`],
    ];
    for (const [key, value] of detailItems) {
      const isBackend = key === "vhBackendPool";
      const item = el(isBackend ? "button" : "div", undefined, `vhost-detail${isBackend ? " vhost-backend-trigger" : ""}`);
      if (isBackend) { item.type = "button"; enableVhostBackendPopup(item, v); }
      item.append(text("span", key, "small-label"), el("b", value)); details.append(item);
    }
    box.append(details);
    const live = el("div", undefined, "vhost-live-grid");
    const metric = (key, suffix) => {
      const isHealth = key === "status";
      const item = el(isHealth ? "button" : "div", undefined, `vhost-live-metric${isHealth ? " vhost-backend-trigger" : ""}`);
      if (isHealth) { item.type = "button"; enableVhostBackendPopup(item, v); }
      item.append(text("span", key), el("strong", "-"));
      item.querySelector("strong").dataset[suffix] = v.id; live.append(item);
    };
    metric("status", "vhostHealth"); metric("vhRequests", "vhostRequests"); metric("vhActive", "vhostActive"); metric("vhErrors", "vhostErrors"); metric("vhLatency", "vhostLatency"); metric("vhTraffic", "vhostTraffic");
    box.append(live);
    const chart = el("div", undefined, "vhost-chart"); const chartHead = el("div", undefined, "vhost-chart-head"); chartHead.append(text("span", "vhLifetimeChart", "small-label")); const chartValue = el("span", "-", "fine"); chartValue.dataset.chartValueFor = v.id; chartHead.append(chartValue); chart.append(chartHead);
    const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg"); svg.setAttribute("viewBox", "0 0 320 54"); svg.setAttribute("preserveAspectRatio", "none"); svg.dataset.chartFor = v.id; svg.setAttribute("aria-label", t("vhLifetimeChart")); const polyline = document.createElementNS("http://www.w3.org/2000/svg", "polyline"); polyline.setAttribute("class", "vhost-chart-line"); svg.append(polyline); chart.append(svg); box.append(chart);
    const hasProxySource = vhostRequiresProxy(v);
    if (hasProxySource) {
      const health = el("p", t("vhHealthEmpty"), "vh-health-summary"); health.dataset.healthFor = v.id; box.append(health);
    }
    const policy = el("div", undefined, "vhost-policy-pills");
    if (v.authentication?.provider) {
      const providers = { basic: "authBasic", tinyauth: "authTinyauth", authelia: "authAuthelia", authentik: "authAuthentik", pocket_id: "authPocketId", custom: "authCustomOidc" };
      const provider = providers[v.authentication.provider];
      const method = v.authentication.method;
      if (provider) policy.append(el("small", method === "basic" ? t(provider) : `${t(provider)} · ${method === "oidc" ? "OIDC" : t("authForwardAuth")}`, "pill"));
    } else {
      if (v.basic_auth?.enabled) policy.append(el("small", t("authBasic"), "pill"));
      if (v.tinyauth?.enabled) policy.append(el("small", "Tinyauth", "pill"));
      if (v.authelia?.enabled) policy.append(el("small", "Authelia", "pill"));
      if (v.authentik?.enabled) policy.append(el("small", "authentik", "pill"));
      if (v.oidc?.enabled) policy.append(el("small", "OIDC", "pill"));
    }
    if (v.rate_limit?.enabled) policy.append(el("small", t("vhRateEnabled"), "pill"));
    if (v.acl_profile_id) policy.append(el("small", `${t("vhAclProfile")}: ${v.acl_profile_id}`, "pill"));
    if (v.force_ssl) policy.append(el("small", t("vhForceSsl"), "pill"));
    if (v.www_redirect) {
      const destination = v.www_redirect_target || (v.frontend?.hosts || []).find(host => !host.startsWith("*")) || "";
      policy.append(el("small", `WWW 308 \u2192 ${destination}`, "pill"));
    }
    if (v.forward_client_ip === false) policy.append(el("small", t("vhClientIpHidden"), "pill"));
    if (v.websockets) {
      const transports = ["H1"];
      if (v.websocket_rfc8441) transports.push("H2/RFC8441");
      if (v.websocket_rfc9220) transports.push("H3/RFC9220");
      policy.append(el("small", `WebSocket · ${transports.join("+")}`, "pill"));
      if (v.websocket_legacy_support) policy.append(el("small", t("vhWebsocketLegacyBadge"), "pill"));
    }
    if (hasProxySource) {
      for (const backend of v.backends || []) {
        const badge = el("button", undefined, "vhost-backend-protocol-badge");
        badge.type = "button";
        badge.dataset.upstreamProtocolVhost = v.id;
        badge.dataset.upstreamProtocolBackend = backend.id;
        badge.textContent = upstreamProtocolBadgeText(backend, null).label;
        enableVhostBackendPopup(badge, v, backend.id);
        policy.append(badge);
      }
    }
    if (policy.children.length) box.append(policy);
    return box;
  });
  $("vhost-list").replaceChildren(...(cards.length ? cards : [text("p", query ? "vhSearchEmpty" : "vhEmpty", "fine")]));
  $("vhost-editing").textContent = t(editing ? "vhEditLabel" : "vhNewLabel");
  if (latestStatus) renderStatus(latestStatus);
}
function backendTrafficRate(poolId, member, snapshot, now, seen) {
  const key = `${poolId}\u0000${member.id}`; seen.add(key);
  const bytesIn = Math.max(0, Number(member.bytes_in) || 0), bytesOut = Math.max(0, Number(member.bytes_out) || 0), total = bytesIn + bytesOut;
  const reported = Math.max(0, Number(member.traffic_bytes_per_second) || 0);
  const previous = backendTrafficHistory.get(key);
  if (previous?.snapshot === snapshot) return previous.rate;
  const continuous = rustProxyRateSampling.continuous(previous, now, rustProxyRateSampling.cadence("overview_seconds"));
  const sampled = continuous && total >= previous.total, seconds = sampled ? (now - previous.at) / 1000 : 0;
  const observed = sampled ? (total - previous.total) / seconds : 0;
  let inRate = sampled && bytesIn >= previous.bytesIn ? (bytesIn - previous.bytesIn) / seconds : 0;
  let outRate = sampled && bytesOut >= previous.bytesOut ? (bytesOut - previous.bytesOut) / seconds : 0;
  const rate = reported > 0 ? reported : observed;
  if (rate > 0 && inRate + outRate === 0) { inRate = rate * (total > 0 ? bytesIn / total : 0.5); outRate = rate - inRate; }
  else if (reported > 0 && inRate + outRate > 0) { const scale = reported / (inRate + outRate); inRate *= scale; outRate *= scale; }
  backendTrafficHistory.set(key, { ...rustProxyRateSampling.stamp(now), total, bytesIn, bytesOut, snapshot, rate, inRate, outRate });
  return rate;
}
function backendTrafficSplit(poolId, member) {
  const history = backendTrafficHistory.get(`${poolId}\u0000${member.id}`);
  return { inRate: history?.inRate || 0, outRate: history?.outRate || 0 };
}
function vhostTrafficRate(id, metrics, snapshot, now, seen) {
  seen.add(id);
  const total = Math.max(0, Number(metrics?.bytes_in) || 0) + Math.max(0, Number(metrics?.bytes_out) || 0);
  const previous = vhostTrafficHistory.get(id);
  if (previous?.snapshot === snapshot) return previous.rate;
  const continuous = rustProxyRateSampling.continuous(previous, now, rustProxyRateSampling.cadence("overview_seconds"));
  const rate = continuous && total >= previous.total ? (total - previous.total) / ((now - previous.at) / 1000) : 0;
  vhostTrafficHistory.set(id, { ...rustProxyRateSampling.stamp(now), total, snapshot, rate });
  return rate;
}
function renderStatus(status) {
  renderUpstreamProtocolBadges(status);
  refreshVhostBackendPopup(status);
  form.querySelectorAll(".vh-member").forEach(row => row.syncLocalRisk?.());
  const rows = [], summaries = new Map(), aggregate = new Map(), overviewItems = [], buildPoolRows = !overviewViewsHidden();
  const trafficSnapshot = status, trafficNow = performance.now(), seenTraffic = new Set(), seenVhostTraffic = new Set(), seenRequests = new Set();
  const statusKeys = { up: "vhUp", down: "vhDown", checking: "vhChecking", draining: "vhDraining", disabled: "vhDisabled" };
  const configuredVhosts = new Map((envelope?.config.vhosts || []).map(vhost => [vhost.id, vhost]));
  for (const pool of status.backend_pools || []) {
    const members = pool.members || [], vhostDisabled = configuredVhosts.get(pool.id)?.enabled === false;
    let up = 0, active = 0, requests = 0, errors = 0, traffic = 0, weightedLatency = 0, latencyWeight = 0;
    for (const member of members) {
      const memberTraffic = backendTrafficRate(pool.id, member, trafficSnapshot, trafficNow, seenTraffic);
      const extra = backendExtraMetrics(pool, member, status, trafficSnapshot, trafficNow, seenRequests);
      const label = vhostDisabled ? t("vhDisabled") : (member.health_mode === "off" && member.status === "up" ? t("vhHealthDisabled") : t(statusKeys[member.status] || "vhHealthUnknown"));
      const activeLimit = Number(member.max_concurrent_requests) > 0 ? `${member.active ?? 0}/${member.max_concurrent_requests}` : `${member.active ?? 0}/∞`;
      const lastFailure = Number(member.last_failure_at_ms) > 0 ? `${member.last_failure_class || "-"} · ${formatTime(member.last_failure_at_ms)}` : "-";
      const lastRecovery = Number(member.last_recovered_ms) > 0 ? formatTime(member.last_recovered_ms) : "-";
      const healthDetail = `${t("vhActiveHealth")}: ${member.last_result || "-"} · ${t("vhPassiveFailures")}: ${member.passive_failures ?? 0} (${member.last_passive_result || "-"})`;
      const generationAgeRaw = member.upstream_client_generation_age_seconds;
      const generationAge = Math.max(0, Number(generationAgeRaw));
      const generationAgeText = generationAgeRaw == null || !Number.isFinite(generationAge) ? "-" : generationAge >= 3600 ? `${Math.floor(generationAge / 3600)}h ${Math.floor((generationAge % 3600) / 60)}m` : generationAge >= 60 ? `${Math.floor(generationAge / 60)}m ${Math.floor(generationAge % 60)}s` : `${Math.floor(generationAge)}s`;
      const row = el("tr"); if (vhostDisabled) row.classList.add("pool-vhost-disabled"); const poolDomain = status.backend_pool_domains?.[pool.id]; const poolLabel = poolDomain ? `${pool.id} (${poolDomain})` : pool.id; const cells = [poolLabel, `${member.id}${member.backup ? " / " + t("vhBackup") : ""}`, label, activeLimit, member.requests, member.errors,
        member.ewma_latency_ms > 0 ? `${member.ewma_latency_ms.toFixed(1)} ms` : "-", `${rateBytes(memberTraffic)}/s`, extra.text.rate, extra.text.statuses, extra.text.p95, extra.text.cache, extra.text.probe, extra.text.causes, extra.text.protocol, member.upstream_client_generation ?? "-", member.upstream_client_generation_requests ?? "-", generationAgeText, member.upstream_client_rotations_total ?? "-", lastFailure, lastRecovery];
      const sortValues = { vhost: poolLabel.toLowerCase(), backend: String(member.id || "").toLowerCase(), status: label.toLowerCase(), active: Number(member.active) || 0, requests: Number(member.requests) || 0, errors: Number(member.errors) || 0, latency: Number(member.ewma_latency_ms) || 0, traffic: memberTraffic, ...extra.sort, generation: Number(member.upstream_client_generation) || 0, generationRequests: Number(member.upstream_client_generation_requests) || 0, generationAge: Number.isFinite(generationAge) ? generationAge : -1, rotations: Number(member.upstream_client_rotations_total) || 0, lastFailure: Number(member.last_failure_at_ms) || 0, lastRecovery: Number(member.last_recovered_ms) || 0 };
      row.dataset.poolKey = JSON.stringify([pool.id, member.id]);
      row.poolSort = sortValues; row.poolSearchValue = [poolLabel, member.id, label, member.status, member.last_failure_class, member.last_failure_detail].filter(Boolean).join(" ").toLowerCase();
      if (buildPoolRows) cells.forEach((value, index) => { const cell = el("td", String(value ?? "-")); const column = poolColumns[index]; cell.dataset.poolColumn = column; cell.title = column === "status" ? (vhostDisabled ? t("vhDisabled") : `${label} · ${healthDetail}`) : column === "lastFailure" ? (member.last_failure_detail || lastFailure) : String(value ?? "-"); if (column === "status" && !vhostDisabled) cell.className = member.status === "down" ? "status-error" : member.status === "up" ? "status-good" : ""; if (column === "lastFailure" && member.last_failure_at_ms) cell.classList.add("backend-last-failure"); row.append(cell); }); if (buildPoolRows) rows.push(row);
      const tone = vhostDisabled ? "muted" : member.health_mode === "off" && member.status === "up" ? "muted" : member.status === "up" ? "up" : member.status === "down" ? "down" : member.status === "checking" || member.status === "draining" ? "warn" : "muted";
      overviewItems.push({
        key: `${pool.id}\u0000${member.id}`, vhost: poolLabel, backend: `${member.id}${member.backup ? " / " + t("vhBackup") : ""}`, disabled: vhostDisabled, tone, group: tone === "up" ? "up" : tone === "down" ? "down" : "other",
        label, title: vhostDisabled ? t("vhDisabled") : `${label} · ${healthDetail}`, activeText: activeLimit, requests: Number(member.requests) || 0, errors: Number(member.errors) || 0, latency: Number(member.ewma_latency_ms) || 0, traffic: memberTraffic, ...(({ inRate, outRate }) => ({ trafficIn: inRate, trafficOut: outRate }))(backendTrafficSplit(pool.id, member)),
        generation: member.upstream_client_generation ?? "-", generationRequests: member.upstream_client_generation_requests ?? "-", generationAgeText, rotations: member.upstream_client_rotations_total ?? "-",
        lastFailureMs: Number(member.last_failure_at_ms) || 0, lastFailureClass: member.last_failure_class || "", lastFailureDetail: member.last_failure_detail || "", lastFailureText: lastFailure, lastRecoveryMs: Number(member.last_recovered_ms) || 0, lastRecoveryText: lastRecovery,
        extra, sort: sortValues, search: row.poolSearchValue,
      });
      if (!vhostDisabled && member.status === "up") up++; active += Number(member.active) || 0; requests += Number(member.requests) || 0; errors += Number(member.errors) || 0; traffic += memberTraffic;
      const latency = Number(member.ewma_latency_ms || member.latency_ms) || 0; if (latency > 0) { const weight = Math.max(1, Number(member.requests) || 1); weightedLatency += latency * weight; latencyWeight += weight; }
    }
    const summary = vhostDisabled ? t("vhDisabled") : members.map(member => `${member.id}: ${pool.health_mode === "off" && member.status === "up" ? t("vhHealthDisabled") : t(statusKeys[member.status] || "vhHealthUnknown")} / ${Number(member.latency_ms ?? member.ewma_latency_ms) > 0 ? `${Number(member.latency_ms ?? member.ewma_latency_ms).toFixed(1)} ms` : "-"} / ${member.active ?? 0} ${t("vhActive")}`).join(" | ");
    summaries.set(pool.id, summary || t("vhHealthEmpty"));
    aggregate.set(pool.id, {
      disabled: vhostDisabled,
      healthMode: pool.health_mode,
      up,
      total: members.length,
      active,
      requests,
      errors,
      traffic,
      latency: latencyWeight ? weightedLatency / latencyWeight : 0,
    });
  }
  for (const key of backendTrafficHistory.keys()) if (!seenTraffic.has(key)) backendTrafficHistory.delete(key);
  for (const key of backendRequestHistory.keys()) if (!seenRequests.has(key)) backendRequestHistory.delete(key);
  for (const [id, vhost] of configuredVhosts) {
    const existing = aggregate.get(id) || {};
    const metrics = status.vhost_metrics?.[id];
    const hasProxySource = vhostRequiresProxy(vhost);
    const disabled = vhost.enabled === false;
    aggregate.set(id, {
      ...existing,
      disabled,
      staticOnly: !hasProxySource,
      healthMode: existing.healthMode,
      up: existing.up ?? 0,
      total: existing.total ?? 0,
      active: metrics ? Number(metrics.active) || 0 : existing.active ?? 0,
      requests: metrics ? Number(metrics.requests) || 0 : existing.requests ?? 0,
      errors: metrics ? Number(metrics.errors) || 0 : existing.errors ?? 0,
      traffic: metrics ? vhostTrafficRate(id, metrics, trafficSnapshot, trafficNow, seenVhostTraffic) : existing.traffic ?? 0,
      latency: metrics ? Number(metrics.ewma_latency_ms) || 0 : existing.latency ?? 0,
      measured: Boolean(metrics) || Boolean(existing.measured),
    });
  }
  for (const key of vhostTrafficHistory.keys()) if (!seenVhostTraffic.has(key)) vhostTrafficHistory.delete(key);
  const hasConfiguredProxySource = [...configuredVhosts.values()].some(vhost =>
    vhostRequiresProxy(vhost)
  );
  if (buildPoolRows) {
    const body = $("pool-rows"), existing = new Map([...body.rows].map(row => [row.dataset.poolKey, row]));
    const refreshed = rows.map(next => {
      const current = existing.get(next.dataset.poolKey);
      if (!current || current.cells.length !== next.cells.length) return next;
      current.className = next.className;
      current.poolSort = next.poolSort; current.poolSearchValue = next.poolSearchValue;
      for (let index = 0; index < current.cells.length; index++) {
        const cell = current.cells[index], changed = next.cells[index];
        if (cell.textContent !== changed.textContent) cell.textContent = changed.textContent;
        if (cell.title !== changed.title) cell.title = changed.title;
        if (cell.className !== changed.className) cell.className = changed.className;
      }
      return current;
    });
    let cursor = body.firstElementChild;
    for (const row of refreshed) {
      if (row === cursor) cursor = cursor.nextElementSibling;
      else body.insertBefore(row, cursor);
    }
    while (cursor) { const next = cursor.nextElementSibling; cursor.remove(); cursor = next; }
  } else overviewViewsPending = true;
  renderBackendOverview(overviewItems, hasConfiguredProxySource, status, false);
  const backendDiagnosticsCard = $("backend-diagnostics-card");
  backendDiagnosticsCard?.classList.toggle("is-no-proxy", !hasConfiguredProxySource);
  applyPoolTableView();
  document.querySelectorAll("[data-health-for]").forEach(node => node.textContent = summaries.get(node.dataset.healthFor) || t("vhHealthEmpty"));
  const fill = (attr, format) => document.querySelectorAll(`[data-${attr.replace(/[A-Z]/g, m => `-${m.toLowerCase()}`)}]`).forEach(node => { const data = aggregate.get(node.dataset[attr]); node.textContent = data ? format(data) : "-"; });
  fill("vhostHealth", d => d.disabled ? t("vhDisabled") : d.staticOnly ? t("vhUp") : d.healthMode === "off" ? t("vhHealthDisabled") : `${d.up}/${d.total} ${t("vhUp")}`);
  fill("vhostRequests", d => fmt(d.requests)); fill("vhostActive", d => fmt(d.active)); fill("vhostErrors", d => fmt(d.errors));
  fill("vhostLatency", d => d.latency > 0 ? `${fmt(d.latency, 1)} ms` : "-"); fill("vhostTraffic", d => `${rateBytes(d.traffic)}/s`);
  const now = performance.now();
  for (const [id, data] of aggregate) {
    if (!data.measured) continue;
    const history = chartHistory.get(id) || { last: null, points: [], bucketSize: 1, pendingSum: 0, pendingCount: 0 };
    const sample = rustProxyRateSampling.difference(history.last, [data.requests], now, rustProxyRateSampling.cadence("overview_seconds"));
    if (sample.rapid) continue;
    const pausedRate = history.last !== null && sample.deltas === null;
    history.last = sample.next;
    const rate = sample.deltas ? sample.deltas[0] / sample.seconds : 0;
    if (!pausedRate) {
      history.pendingSum += rate; history.pendingCount += 1;
      if (history.pendingCount >= history.bucketSize) { history.points.push(history.pendingSum / history.pendingCount); history.pendingSum = 0; history.pendingCount = 0; }
    }
    if (history.points.length >= 120) { const compacted = []; for (let i = 0; i < history.points.length; i += 2) compacted.push((history.points[i] + history.points[i + 1]) / 2); history.points = compacted; history.bucketSize *= 2; }
    chartHistory.set(id, history);
    const displayPoints = history.pendingCount ? [...history.points, history.pendingSum / history.pendingCount] : history.points;
    const plot = window.rustProxyChartScale.liveRate(displayPoints);
    const svg = document.querySelector(`[data-chart-for="${CSS.escape(id)}"]`);
    svg?.querySelector("polyline")?.setAttribute("points", plot.points);
    window.rustProxyChartScale.axes(svg, plot.scale, "rate", displayPoints.length,
      { top: 6 / 54, bottom: 50 / 54, clipped: plot.clipped });
    const scaleHint = `${t("vhChartAdaptiveScale")}: 0–${plot.scale.toFixed(1)} ${t("vhReqPerSecond")}${plot.clipped ? ` · ${t("vhChartClippedPeak")}` : ""}`;
    svg?.setAttribute("aria-label", `${t("vhLifetimeChart")} · ${scaleHint}`);
    const label = document.querySelector(`[data-chart-value-for="${CSS.escape(id)}"]`);
    if (label) {
      label.textContent = `${pausedRate ? "-" : rate.toFixed(1)} ${t("vhReqPerSecond")} · ${t("vhPeak")} ${plot.peak.toFixed(1)}`;
      label.title = scaleHint;
    }
  }
  const editingVhost = editing ? configuredVhosts.get(editing) : null;
  const editingHasProxy = editingVhost && vhostRequiresProxy(editingVhost);
  $("vhost-health-live").hidden = !!editingVhost && !editingHasProxy;
  $("vhost-health-live").textContent = editing ? (editingHasProxy ? (summaries.get(editing) || t("vhHealthEmpty")) : "") : t("vhNewHealthHint");
  // The live line is shown inside the Backend health tab, not between the title and the tabs.
  const liveTab = $("vhost-health-live-tab"); if (liveTab) { liveTab.hidden = $("vhost-health-live").hidden; liveTab.textContent = $("vhost-health-live").textContent; }
}
form.addEventListener("input", changed); form.addEventListener("change", changed);
form.addEventListener("submit", async event => {
  event.preventDefault(); if (!envelope || busy || uploading) return;
  const invalid = [...form.elements].find(input => input.willValidate && !input.checkValidity()); if (invalid) {
    const healthPanel = invalid.closest(".vh-backend-health-panel");
    if (healthPanel) backendHealthEditorControl?.reveal([...form.querySelector(".vh-members").children].find(row => row.memberHealthPanel === healthPanel));
    activateTab(invalid.closest(".vh-group")?.dataset.tab || "details");
    for (let parent = invalid.parentElement; parent && parent !== form; parent = parent.parentElement) if (parent.tagName === "DETAILS") parent.open = true;
    invalid.reportValidity(); return;
  }
  if (revision !== envelope.revision) { toast(t("stale"), true); return; }
  try {
    const epoch = draftEpoch; uploading = true;
    try { await basicEditor.prepare(); } finally { uploading = false; }
    if (epoch !== draftEpoch || revision !== envelope.revision || !dialog.open) throw new Error(t("stale"));
    const value = collect(), next = structuredClone(envelope.config); next.vhosts ||= [];
    const debugIssues = debugOriginIssues(value.backends); if (debugIssues.length && !(await appConfirm(`${t("vhDebugOriginMismatch")}\n\n${debugIssues.map(member => member.id).join(", ")}`, { danger: true }))) return;
    const oldVhost = (envelope.config.vhosts || []).find(v => v.id === editing);
    const certificateScope = item => JSON.stringify({
      certificate: item?.certificate_id || null,
      hosts: [...(item?.frontend?.hosts || [])].map(v => v.toLowerCase().replace(/\.$/, "")).sort(),
      wwwRedirect: item?.www_redirect === true,
      wwwTarget: item?.www_redirect_target || null
    });
    if (value.certificate_id && !value.allow_certificate_mismatch) {
      const certificate = [...(envelope?.config.tls?.certificates || []), ...stagedCertificates].find(item => item.id === value.certificate_id);
      const inventory = certificateInventory.get(value.certificate_id)?.covered_hosts || [], coverage = inventory.length ? inventory : (certificate?.covered_hosts || []);
      const uncovered = coverage.length ? (value.frontend?.hosts || []).filter(host => !coverage.some(pattern => window.rustProxyAutoCertificate.covers(pattern, host))) : [];
      if (uncovered.length) {
        if (!(await appConfirm(t("vhCertificateUncoveredPrompt").replace("{certificate}", value.certificate_id).replace("{hosts}", uncovered.join(", ")), { danger: true }))) { activateTab("ssl"); return; }
        value.allow_certificate_mismatch = true;
      }
    }
    if (value.allow_certificate_mismatch && (!oldVhost?.allow_certificate_mismatch || certificateScope(value) !== certificateScope(oldVhost)) && !(await appConfirm(t("vhCertificateMismatchConfirm"), { danger: true }))) return;
    if (next.vhosts.some(v => v.id === value.id && v.id !== editing)) throw new Error(t("vhConflict"));
    if (editing && value.id !== editing && !(await appConfirm(t("vhIdRenameConfirm").replace("{old}", editing).replace("{new}", value.id), { danger: true }))) return;
    const addsCertificate = stagedCertificates.some(c => c.id === value.certificate_id);
    if (addsCertificate) { next.tls ||= {}; next.tls.certificates ||= []; for (const cert of stagedCertificates.filter(c => c.id === value.certificate_id)) if (!next.tls.certificates.some(c => c.id === cert.id)) next.tls.certificates.push(cert); }
    const index = next.vhosts.findIndex(v => v.id === editing); if (index < 0) next.vhosts.push(value); else next.vhosts[index] = value;
    const saved = addsCertificate ? await save(next) : await saveSection("vhosts", next.vhosts || []);
    if (saved) { load(value, [], false); dialog.close(); render(); }
  } catch (error) { toast(error.message, true); }
});
$("vhost-new").addEventListener("click", () => { window.rustProxyDrafts.prepare(); load(); });
$("vhost-search").addEventListener("input", render);
$("vhost-sort")?.addEventListener("change", event => { vhostListPrefs.sort = event.target.value; void saveVhostListPrefs(); render(); });
$("vhost-sort-direction")?.addEventListener("click", () => { vhostListPrefs.descending = !vhostListPrefs.descending; syncVhostSortDirection(); void saveVhostListPrefs(); render(); });
$("vhost-reset").addEventListener("click", async () => {
  if (!(await allowDiscard())) return;
  const saved = editing ? (envelope?.config.vhosts || []).find(item => item.id === editing) : null;
  load(saved ? structuredClone(saved) : defaults());
});
$("pool-open").addEventListener("click", () => setPanel("vhosts"));
initPoolTableTools();
$("location-help-close")?.addEventListener("click", () => $("location-help-dialog")?.close());
window.rustProxyDrafts.register("vhost", { labelKey: "vhosts", isOpen: () => dialog.open, isDirty: () => dirty, suspend: suspendDraft, restore: restoreDraft, close: () => { dirty = false; if (dialog.open) dialog.close(); } });
window.rustProxyVhosts = { render, renderStatus, applyPreferences, flushOverviewViews, reset() { closeVhostBackendPopup(); dialog.close(); draftEpoch++; stagedCertificates = []; uploading = false; editing = null; revision = null; dirty = false; initialized = false; backendHealthEditorControl = null; poolTablePrefs = defaultPoolTablePrefs(); vhostListPrefs = defaultVhostListPrefs(); poolPreferenceSaveRunning = false; poolPreferenceSaveQueued = false; chartHistory.clear(); backendTrafficHistory.clear(); backendRequestHistory.clear(); vhostTrafficHistory.clear(); container.replaceChildren(); $("vhost-search").value = ""; if ($("pool-search")) $("pool-search").value = ""; $("vhost-list").replaceChildren(); $("pool-rows").replaceChildren(); const sort = $("pool-sort"); if (sort) sort.value = poolTablePrefs.sort; const vhostSort = $("vhost-sort"); if (vhostSort) vhostSort.value = vhostListPrefs.sort; syncVhostSortDirection(); applyPoolTableView(); } };
if (envelope) render(); if (latestStatus) renderStatus(latestStatus);
