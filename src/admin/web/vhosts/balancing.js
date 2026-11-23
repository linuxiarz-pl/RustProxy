// Load-balancing editor (vhost and location) with a consistent-hash distribution
// simulator. The pure helpers at the top mirror src/balance/model.rs (rendezvous
// scoring and hash keys); keep them in step with tests/fixtures/balance_rendezvous_vectors.txt.
const lbSha256 = (() => {
  const K = new Uint32Array([
    0x428a2f98, 0x71374491, 0xb5c0fbcf, 0xe9b5dba5, 0x3956c25b, 0x59f111f1, 0x923f82a4, 0xab1c5ed5, 0xd807aa98, 0x12835b01, 0x243185be, 0x550c7dc3, 0x72be5d74, 0x80deb1fe, 0x9bdc06a7, 0xc19bf174,
    0xe49b69c1, 0xefbe4786, 0x0fc19dc6, 0x240ca1cc, 0x2de92c6f, 0x4a7484aa, 0x5cb0a9dc, 0x76f988da, 0x983e5152, 0xa831c66d, 0xb00327c8, 0xbf597fc7, 0xc6e00bf3, 0xd5a79147, 0x06ca6351, 0x14292967,
    0x27b70a85, 0x2e1b2138, 0x4d2c6dfc, 0x53380d13, 0x650a7354, 0x766a0abb, 0x81c2c92e, 0x92722c85, 0xa2bfe8a1, 0xa81a664b, 0xc24b8b70, 0xc76c51a3, 0xd192e819, 0xd6990624, 0xf40e3585, 0x106aa070,
    0x19a4c116, 0x1e376c08, 0x2748774c, 0x34b0bcb5, 0x391c0cb3, 0x4ed8aa4a, 0x5b9cca4f, 0x682e6ff3, 0x748f82ee, 0x78a5636f, 0x84c87814, 0x8cc70208, 0x90befffa, 0xa4506ceb, 0xbef9a3f7, 0xc67178f2]);
  return bytes => {
    const length = bytes.length, total = ((length + 9 + 63) >> 6) << 6, data = new Uint8Array(total);
    data.set(bytes); data[length] = 0x80;
    const view = new DataView(data.buffer); view.setUint32(total - 8, Math.floor(length / 0x20000000)); view.setUint32(total - 4, (length << 3) >>> 0);
    const h = new Uint32Array([0x6a09e667, 0xbb67ae85, 0x3c6ef372, 0xa54ff53a, 0x510e527f, 0x9b05688c, 0x1f83d9ab, 0x5be0cd19]), w = new Uint32Array(64);
    const rotr = (x, n) => (x >>> n) | (x << (32 - n));
    for (let offset = 0; offset < total; offset += 64) {
      for (let i = 0; i < 16; i++) w[i] = view.getUint32(offset + i * 4);
      for (let i = 16; i < 64; i++) {
        const s0 = rotr(w[i - 15], 7) ^ rotr(w[i - 15], 18) ^ (w[i - 15] >>> 3), s1 = rotr(w[i - 2], 17) ^ rotr(w[i - 2], 19) ^ (w[i - 2] >>> 10);
        w[i] = (w[i - 16] + s0 + w[i - 7] + s1) >>> 0;
      }
      let [a, b, c, d, e, f, g, hh] = h;
      for (let i = 0; i < 64; i++) {
        const t1 = (hh + (rotr(e, 6) ^ rotr(e, 11) ^ rotr(e, 25)) + ((e & f) ^ (~e & g)) + K[i] + w[i]) >>> 0;
        const t2 = ((rotr(a, 2) ^ rotr(a, 13) ^ rotr(a, 22)) + ((a & b) ^ (a & c) ^ (b & c))) >>> 0;
        hh = g; g = f; f = e; e = (d + t1) >>> 0; d = c; c = b; b = a; a = (t1 + t2) >>> 0;
      }
      h[0] += a; h[1] += b; h[2] += c; h[3] += d; h[4] += e; h[5] += f; h[6] += g; h[7] += hh;
    }
    const out = new Uint8Array(32), outView = new DataView(out.buffer); h.forEach((value, i) => outView.setUint32(i * 4, value)); return out;
  };
})();
const lbEncoder = new TextEncoder();
const LB_U64_SPAN = Number(2n ** 64n - 1n) + 2, LB_MIN_POSITIVE = 2.2250738585072014e-308;
// Same as rendezvous_score() in src/balance/model.rs: lowest score wins.
function lbScore(poolId, key, memberId, weight) {
  const digest = lbSha256(lbEncoder.encode(`${poolId}|${key}|${memberId}`));
  let n = 0n; for (let i = 0; i < 8; i++) n = (n << 8n) | BigInt(digest[i]);
  const unit = (Number(n) + 1) / LB_U64_SPAN;
  return -Math.log(Math.max(unit, LB_MIN_POSITIVE)) / Math.max(1, Number(weight) || 1);
}
function lbRank(poolId, key, members) {
  return members.map(member => ({ member, score: lbScore(poolId, key, member.id, member.weight) })).sort((a, b) => a.score - b.score).map(item => item.member);
}
function lbPathDepth(path, depth) {
  if (!depth) return path; let seen = 0;
  for (let i = 1; i < path.length; i++) if (path[i] === "/" && ++seen === depth) return path.slice(0, i);
  return path;
}
// Parses one simulator sample: "/path?query", "https://host/path?query" or "host/path".
function lbParseSample(line) {
  let rest = line.trim(), host = "";
  const scheme = rest.match(/^[a-z][a-z0-9+.-]*:\/\//i);
  if (scheme) { rest = rest.slice(scheme[0].length); const slash = rest.search(/[/?]/); host = slash < 0 ? rest : rest.slice(0, slash); rest = slash < 0 ? "/" : rest.slice(slash); }
  else if (!rest.startsWith("/")) { const slash = rest.search(/[/?]/); host = slash < 0 ? rest : rest.slice(0, slash); rest = slash < 0 ? "/" : rest.slice(slash); }
  if (rest.startsWith("?")) rest = `/${rest}`;
  const mark = rest.indexOf("?");
  const bracketed = host.match(/^\[([^\]]*)\]/);
  host = bracketed ? bracketed[1] : host.includes(":") && host.indexOf(":") === host.lastIndexOf(":") ? host.replace(/:\d*$/, "") : host;
  return { host: host.replace(/\.$/, "").toLowerCase(), path: mark < 0 ? rest : rest.slice(0, mark), query: mark < 0 ? null : rest.slice(mark + 1) };
}
// Mirrors HashSettings::key(); header/cookie/IP samples are the raw value itself.
function lbHashKey(settings, line) {
  const source = settings.source || "path", value = String(line).trim(); if (!value) return null;
  if (source === "ip") return value;
  let key;
  if (["header", "cookie"].includes(source)) key = value;
  else {
    const sample = lbParseSample(value), depth = Number(settings.path_depth) || 0;
    if (source === "host") return sample.host || null;
    if (source === "path") key = lbPathDepth(sample.path, depth);
    else if (source === "uri") key = lbPathDepth(sample.path, depth) + (sample.query !== null ? `?${sample.query}` : "");
    else if (source === "query") {
      if (sample.query === null) return null;
      const pair = sample.query.split("&").map(item => { const at = item.indexOf("="); return at < 0 ? [item, ""] : [item.slice(0, at), item.slice(at + 1)]; }).find(([name]) => name === settings.name);
      key = pair?.[1] || null;
    }
  }
  if (!key) return null;
  return settings.ignore_case ? key.toLowerCase() : key;
}
// Which members a request may use (mirrors candidates: enabled, not draining, backups
// only when no primary is left).
function lbEligible(members, explicit, down = new Set()) {
  const usable = members.filter(m => m.enabled && !m.drain && (explicit || m.pool_eligible) && !down.has(m.id));
  return usable.some(m => !m.backup) ? usable.filter(m => !m.backup) : usable;
}
function lbSimulate({ poolId, settings, members, explicit = false, samples, down = new Set() }) {
  const before = lbEligible(members, explicit), after = lbEligible(members, explicit, down);
  return samples.map(sample => {
    const key = lbHashKey(settings, sample);
    if (key === null) return { sample, key, member: null, previous: null };
    return { sample, key, previous: lbRank(poolId, key, before)[0]?.id || null, member: lbRank(poolId, key, after)[0]?.id || null };
  });
}
if (typeof window !== "undefined") window.rustProxyBalancingCore = { sha256: lbSha256, score: lbScore, rank: lbRank, hashKey: lbHashKey, simulate: lbSimulate, eligible: lbEligible };

const LB_ALGORITHMS = [["round_robin", "vhRoundRobin"], ["least_connections", "vhLeastConnections"], ["least_traffic", "vhLeastTraffic"], ["adaptive", "vhAdaptive"], ["random", "lbRandom"], ["hash", "lbHash"], ["ip_hash", "vhIpHash"]];
const LB_SOURCES = [["path", "lbSourcePath"], ["uri", "lbSourceUri"], ["host", "lbSourceHost"], ["header", "lbSourceHeader"], ["cookie", "lbSourceCookie"], ["query", "lbSourceQuery"], ["ip", "lbSourceIp"]];
const LB_FALLBACKS = [["round_robin", "vhRoundRobin"], ["least_connections", "vhLeastConnections"], ["random", "lbRandom"]];
const LB_PRESETS = [
  { key: "lbPresetFiles", algorithm: "hash", hash: { source: "path", ignore_case: true }, samples: "/media/intro.mp3\n/media/album/01.mp3\n/media/album/02.mp3\n/video/teaser.mp4\n/img/cover.jpg\n/media/album/03.mp3" },
  { key: "lbPresetCookie", algorithm: "hash", hash: { source: "cookie", name: "session" }, samples: "u-1001\nu-1002\nu-1003\nu-1004\nu-1005" },
  { key: "lbPresetTenant", algorithm: "hash", hash: { source: "header", name: "X-Tenant" }, samples: "acme\nglobex\ninitech\numbrella" },
  { key: "lbPresetQuery", algorithm: "hash", hash: { source: "query", name: "id" }, samples: "/api/items?id=1\n/api/items?id=2\n/api/items?id=3\n/api/items" },
  { key: "lbPresetIp", algorithm: "hash", hash: { source: "ip" }, samples: "203.0.113.10\n203.0.113.11\n198.51.100.7\n2001:db8::42" },
  { key: "lbPresetEven", algorithm: "least_connections", hash: {} }
];
// HAProxy-style one-liner describing the configuration (helps people migrating).
function lbHaproxyLine(algorithm, hash) {
  const map = { round_robin: "balance roundrobin", least_connections: "balance leastconn", random: "balance random(2)", ip_hash: "balance source\nhash-type consistent" };
  if (map[algorithm]) return map[algorithm];
  if (algorithm !== "hash") return "";
  const depth = Number(hash.path_depth) ? ` depth ${hash.path_depth}` : "";
  const lower = hash.ignore_case ? ",lower" : "";
  const source = { path: depth ? `balance uri path-only${depth}` : `balance hash path${lower}`, uri: `balance uri whole${depth}`, host: "balance hdr(host) use-domain-only", header: `balance hdr(${hash.name || "?"})`, cookie: `balance hash req.cook(${hash.name || "?"})`, query: `balance url_param ${hash.name || "?"}`, ip: "balance source" }[hash.source || "path"];
  return `${source}\nhash-type consistent${Number(hash.balance_factor) ? `\nhash-balance-factor ${hash.balance_factor}` : ""}`;
}

// Balancing editor. options: { names: input name prefix, value: {algorithm, hash, sticky},
// members(): [{id, weight, enabled, drain, backup, pool_eligible}], explicit(): bool,
// poolId(): string, stickyField: include a location affinity select, onChange() }.
function balancingEditor(parent, options) {
  const value = options.value || {}, hash = { ...(value.hash || {}) }, prefix = options.names;
  const box = el("div", undefined, "vh-wide lb-editor"); parent.append(box);
  const presets = el("div", undefined, "lb-presets"); presets.append(text("span", "lbPresets", "lb-presets-label")); box.append(presets);
  const grid = el("div", undefined, "vh-grid"); box.append(grid);
  const algorithm = field(grid, `${prefix}algorithm`, "vhAlgorithm", value.algorithm || "least_connections", "select", { values: LB_ALGORITHMS });
  const sticky = options.stickyField ? field(grid, `${prefix}sticky`, "lbLocationSticky", value.sticky || "off", "select", { values: [["off", "vhOff"], ["cookie", "vhCookie"], ["ip_hash", "vhIpHash"]] }) : null;
  const description = el("p", "", "fine vh-wide lb-description"); grid.append(description);
  const hashBox = el("div", undefined, "vh-wide vh-grid lb-hash"); grid.append(hashBox);
  const source = field(hashBox, `${prefix}hash-source`, "lbHashSource", hash.source || "path", "select", { values: LB_SOURCES });
  const name = field(hashBox, `${prefix}hash-name`, "lbHashName", hash.name || "", "text", { maxLength: 128 });
  const depth = field(hashBox, `${prefix}hash-depth`, "lbHashDepth", hash.path_depth ?? 0, "number", { min: 0, max: 32, step: 1 });
  const factor = field(hashBox, `${prefix}hash-factor`, "lbHashFactor", hash.balance_factor ?? 0, "number", { min: 0, max: 1000, step: 1 });
  const fallback = field(hashBox, `${prefix}hash-fallback`, "lbHashFallback", hash.fallback || "round_robin", "select", { values: LB_FALLBACKS });
  const ignoreCase = field(hashBox, `${prefix}hash-case`, "lbHashIgnoreCase", hash.ignore_case === true, "checkbox", { switch: true });
  const keyHelp = el("p", "", "fine vh-wide lb-key-help"); hashBox.append(keyHelp);
  const equivalent = el("div", undefined, "vh-wide lb-equivalent"); const equivalentCode = el("pre", ""); equivalent.append(text("span", "lbHaproxyEquivalent"), equivalentCode); grid.append(equivalent);

  const simulator = el("details", undefined, "vh-wide lb-simulator"); simulator.append(text("summary", "lbSimulator")); box.append(simulator);
  const simBody = el("div", undefined, "lb-sim-body"); simulator.append(simBody);
  const simInputs = el("div", undefined, "lb-sim-inputs"); simBody.append(simInputs);
  const sampleLabel = el("label", undefined, "vh-field lb-sim-samples"), sampleTitle = el("span", ""), samples = document.createElement("textarea");
  samples.rows = 7; samples.spellcheck = false; samples.maxLength = 20000; samples.value = options.samples || "/media/intro.mp3\n/media/album/01.mp3\n/media/album/02.mp3\n/img/cover.jpg";
  sampleLabel.append(sampleTitle, samples); simInputs.append(sampleLabel);
  const downBox = el("div", undefined, "lb-sim-down"); downBox.append(text("span", "lbSimulateDown")); const downList = el("div", undefined, "lb-sim-down-list"); downBox.append(downList); simInputs.append(downBox);
  const simOut = el("div", undefined, "lb-sim-out"); simBody.append(simOut);
  const down = new Set();

  const readHash = () => {
    const result = { source: source.value };
    if (["header", "cookie", "query"].includes(source.value)) result.name = name.value.trim();
    if (["path", "uri"].includes(source.value) && Number(depth.value) > 0) result.path_depth = Number(depth.value);
    if (ignoreCase.checked && source.value !== "ip" && source.value !== "host") result.ignore_case = true;
    if (Number(factor.value) > 0) result.balance_factor = Number(factor.value);
    if (fallback.value !== "round_robin") result.fallback = fallback.value;
    return result;
  };
  const members = () => (options.members() || []).filter(m => m.id);
  const renderDown = () => {
    const explicit = options.explicit?.() === true, list = members().filter(m => explicit || m.pool_eligible);
    for (const id of [...down]) if (!list.some(m => m.id === id)) down.delete(id);
    downList.replaceChildren(...list.map(member => {
      const label = el("label", undefined, "check lb-sim-member"), box = document.createElement("input"); box.type = "checkbox"; box.checked = down.has(member.id);
      box.addEventListener("change", () => { if (box.checked) down.add(member.id); else down.delete(member.id); simulate(); });
      box.setAttribute("aria-label", `${t("lbSimulateDown")}: ${member.id}`);
      label.append(box, el("span", member.id)); return label;
    }));
  };
  const simulate = () => {
    simOut.replaceChildren();
    const list = members(), explicit = options.explicit?.() === true, eligible = lbEligible(list, explicit);
    if (!eligible.length) { simOut.append(text("p", "lbSimNoMembers", "fine")); return; }
    if (algorithm.value !== "hash" && algorithm.value !== "ip_hash") {
      const total = eligible.reduce((sum, m) => sum + Math.max(1, Number(m.weight) || 1), 0);
      simOut.append(text("p", "lbSimLoadBased", "fine"));
      simOut.append(lbBars(eligible.map(m => [m.id, Math.max(1, Number(m.weight) || 1) / total])));
      return;
    }
    const settings = algorithm.value === "ip_hash" ? { source: "ip" } : readHash();
    const lines = samples.value.split("\n").map(line => line.trim()).filter(Boolean).slice(0, 500);
    const rows = lbSimulate({ poolId: options.poolId() || "vhost", settings, members: list, explicit, samples: lines, down });
    const counts = new Map(eligible.filter(m => !down.has(m.id)).map(m => [m.id, 0]));
    const table = el("table", undefined, "lb-sim-table"), head = el("tr");
    for (const key of ["lbSimRequest", "lbSimKey", "backend"]) head.append(text("th", key));
    table.append(head);
    let moved = 0, fallbackRows = 0;
    for (const row of rows) {
      const tr = el("tr"), keyCell = el("td"), target = el("td");
      tr.append(el("td", row.sample));
      if (row.key === null) { fallbackRows++; keyCell.append(text("em", "lbSimNoKey")); target.textContent = `${t("lbSimFallback")}: ${t(LB_FALLBACKS.find(([v]) => v === (settings.fallback || "round_robin"))?.[1] || "vhRoundRobin")}`; tr.classList.add("is-fallback"); }
      else {
        keyCell.append(el("code", row.key));
        target.append(el("strong", row.member || "-"));
        if (row.member) counts.set(row.member, (counts.get(row.member) || 0) + 1);
        if (row.previous && row.member !== row.previous) { moved++; tr.classList.add("is-moved"); target.append(el("span", ` ← ${row.previous}`, "lb-moved")); }
      }
      tr.append(keyCell, target); table.append(tr);
    }
    const hashed = rows.length - fallbackRows;
    simOut.append(lbBars([...counts].map(([id, count]) => [id, hashed ? count / hashed : 0, count])));
    const summary = el("p", "", "fine lb-sim-summary");
    summary.textContent = down.size ? t("lbSimMoved").replace("{moved}", String(moved)).replace("{total}", String(hashed)) : t("lbSimStable");
    simOut.append(summary, table);
  };
  const lbBars = entries => {
    const bars = el("div", undefined, "lb-bars");
    for (const [id, share, count] of entries) {
      const row = el("div", undefined, "lb-bar"), track = el("span", undefined, "lb-bar-track"), fill = el("span", undefined, "lb-bar-fill");
      fill.style.width = `${Math.round(share * 100)}%`; track.append(fill);
      row.append(el("span", id, "lb-bar-label"), track, el("span", `${Math.round(share * 100)}%${count !== undefined ? ` · ${count}` : ""}`, "lb-bar-value")); bars.append(row);
    }
    return bars;
  };
  const sync = () => {
    const isHash = algorithm.value === "hash", needsName = ["header", "cookie", "query"].includes(source.value);
    hashBox.hidden = !isHash;
    for (const [control, show] of [[name, needsName], [depth, ["path", "uri"].includes(source.value)], [ignoreCase, !["ip", "host"].includes(source.value)], [fallback, source.value !== "ip"]]) { control.closest("label").hidden = !show; control.disabled = !isHash || !show; }
    name.required = isHash && needsName;
    name.placeholder = { header: "X-Tenant", cookie: "session", query: "id" }[source.value] || "";
    description.textContent = t(`lbDescribe_${algorithm.value}`);
    keyHelp.textContent = t(`lbKeyHelp_${source.value}`);
    sampleTitle.textContent = t(algorithm.value === "hash" && ["header", "cookie", "ip"].includes(source.value) ? `lbSimSamples_${source.value}` : algorithm.value === "ip_hash" ? "lbSimSamples_ip" : "lbSimSamples");
    const line = lbHaproxyLine(algorithm.value, readHash()); equivalent.hidden = !line; equivalentCode.textContent = line;
    renderDown(); if (simulator.open) simulate();
  };
  for (const preset of LB_PRESETS) {
    presets.append(button(preset.key, () => {
      algorithm.value = preset.algorithm; source.value = preset.hash.source || "path"; name.value = preset.hash.name || ""; depth.value = 0; factor.value = 0; fallback.value = "round_robin"; ignoreCase.checked = preset.hash.ignore_case === true;
      if (preset.samples) samples.value = preset.samples;
      sync(); simulator.open = preset.algorithm === "hash"; if (simulator.open) simulate(); options.onChange?.();
    }, "quiet lb-preset"));
  }
  // The simulator is a scratch pad: its inputs never mark the vhost as changed.
  for (const type of ["input", "change"]) simulator.addEventListener(type, event => { event.stopPropagation(); if (event.target === samples) simulate(); });
  box.addEventListener("input", () => { sync(); options.onChange?.(); });
  box.addEventListener("change", () => { sync(); options.onChange?.(); });
  simulator.addEventListener("toggle", () => { if (simulator.open) { renderDown(); simulate(); } });
  sync();
  return {
    algorithm: () => algorithm.value,
    hash: () => algorithm.value === "hash" ? readHash() : undefined,
    sticky: () => sticky?.value || "off",
    refresh: sync,
    validate() { if (algorithm.value === "hash" && ["header", "cookie", "query"].includes(source.value) && !name.value.trim()) throw new Error(t("lbHashNameRequired")); }
  };
}
// Reads the vhost backend rows for the balancing editors and simulators.
function balancingMembers() {
  return [...form.querySelectorAll(".vh-member")].map(row => ({
    id: str("member-id", row), weight: Number(str("member-weight", row)) || 1,
    enabled: yes("member-enabled", row), drain: yes("member-drain", row), backup: yes("member-backup", row), pool_eligible: yes("member-pool", row)
  }));
}
