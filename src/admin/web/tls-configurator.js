window.rustProxyTlsConfigurator = (() => {
  "use strict";
  const FALLBACK = [
    "TLS13_AES_256_GCM_SHA384", "TLS13_AES_128_GCM_SHA256", "TLS13_CHACHA20_POLY1305_SHA256",
    "TLS_ECDHE_ECDSA_WITH_AES_256_GCM_SHA384", "TLS_ECDHE_ECDSA_WITH_AES_128_GCM_SHA256", "TLS_ECDHE_ECDSA_WITH_CHACHA20_POLY1305_SHA256",
    "TLS_ECDHE_RSA_WITH_AES_256_GCM_SHA384", "TLS_ECDHE_RSA_WITH_AES_128_GCM_SHA256", "TLS_ECDHE_RSA_WITH_CHACHA20_POLY1305_SHA256",
  ];
  // Indicative, first-handshake capabilities. Legacy CBC-only clients cannot be
  // served by rustls even when they support TLS 1.2 (as on mf.gov.pl).
  const CLIENTS = [
    { id: "modern", tls13: true, tls12: () => true },
    { id: "safari_new", tls13: true, tls12: () => true },
    { id: "safari_old", tls13: false, tls12: suite => suite.gcm && suite.auth === "RSA", groups: ["secp256r1"] },
    { id: "safari_legacy", impossible: true },
    { id: "android_7", tls13: false, tls12: () => true },
    { id: "android_44", tls13: false, tls12: suite => suite.gcm && suite.auth === "RSA", groups: ["secp256r1"] },
    { id: "java_11", tls13: true, tls12: () => true },
    { id: "java_8", tls13: false, tls12: suite => suite.gcm },
    { id: "openssl_111", tls13: true, tls12: () => true },
    { id: "openssl_102", tls13: false, tls12: suite => suite.gcm },
    { id: "chrome_xp", tls13: false, tls12: suite => suite.gcm && suite.auth === "RSA", groups: ["secp256r1"] },
    { id: "firefox_xp", tls13: false, tls12: suite => suite.gcm && suite.auth === "RSA", groups: ["secp256r1"] },
    { id: "ie11_win10", tls13: false, tls12: suite => suite.gcm && suite.auth === "RSA", groups: ["secp256r1"] },
    { id: "ie11_win7", impossible: true },
    { id: "legacy", impossible: true },
  ];
  const CLASSIC = ["secp384r1", "X25519", "secp256r1"];
  // ChaCha20-Poly1305 also uses a 256-bit symmetric key. Keep it in both
  // 256-bit profiles to preserve compatible clients without losing cipher points.
  const ONLY_256_BIT = names => names.filter(name => /AES_256_GCM|CHACHA20_POLY1305/.test(name));
  const PRESETS = {
    modern: { tls12: false, tls13: true, suites: [] },
    compatibility: { tls12: true, tls13: true, suites: [], groups: CLASSIC, pqc: false, early: false },
    // Security enables all modern AEAD suites and classical groups, including
    // AES-128-GCM for compatibility. Only replay-prone 0-RTT is disabled.
    recommended: { tls12: true, tls13: true, suites: [], groups: CLASSIC, pqc: true, early: false },
    // Matches the user's potential 100/100/100 setup: hybrid PQC, P-384,
    // all supported 256-bit AEAD suites and no 0-RTT. P-384 limits older clients.
    maximum: { tls12: true, tls13: true, suites: ONLY_256_BIT, groups: ["secp384r1"], pqc: true, early: false },
    // Literal 256-bit cipher selection; independent of the SSL Labs score goal.
    strong: { tls12: true, tls13: true, suites: ONLY_256_BIT, groups: CLASSIC, pqc: true, early: false },
    ecdsa: { tls12: true, tls13: true, suites: names => names.filter(name => name.startsWith("TLS13_") || name.includes("_ECDSA_")) },
    rsa: { tls12: true, tls13: true, suites: names => names.filter(name => name.startsWith("TLS13_") || name.includes("_RSA_")) },
  };
  function presetSettings(id, names) {
    const preset = PRESETS[id];
    if (!preset) return null;
    return {
      tls12: preset.tls12, tls13: preset.tls13,
      suites: (typeof preset.suites === "function" ? preset.suites(names) : names).slice(),
      groups: preset.groups ? preset.groups.slice() : null,
      pqc: preset.pqc, early: preset.early,
    };
  }
  function meta(name) {
    const tls13 = name.startsWith("TLS13_");
    const auth = tls13 ? "*" : name.includes("_ECDSA_") ? "ECDSA" : name.includes("_RSA_") ? "RSA" : "*";
    const cipher = name.includes("CHACHA20") ? "ChaCha20-Poly1305" : name.includes("AES_256_GCM") ? "AES-256-GCM" : name.includes("AES_128_GCM") ? "AES-128-GCM" : name;
    const bits = cipher === "AES-128-GCM" ? 128 : 256;
    return { name, tls13, auth, cipher, bits, gcm: cipher.includes("GCM"), hash: (name.match(/SHA(\d+)$/) || [])[1] ? `SHA-${name.match(/SHA(\d+)$/)[1]}` : "" };
  }
  function certCapsForP384(key) {
    // Unknown keys do not rule out 100%; the preview remains explicitly potential.
    return key == null || key === "ECDSA P-384" || /^RSA\s+(?:4096|[5-9]\d{3}|\d{5,})$/.test(key);
  }
  function effectiveHsts(globalHsts, localHsts, override = false) {
    return (override || localHsts?.enabled === true) ? (localHsts || { enabled: false }) : (globalHsts || { enabled: false });
  }
  function estimateGrade({ suites, tls12: allow12, tls13: allow13, pqc: usePqc, p384 = true, keyExchangeGroups = null, certificateKey = null, hsts: policy }) {
    // Local estimate, not the authoritative SSL Labs grade: live scans can
    // return A even without HSTS, although published guidelines may cap A-.
    // Keep an HSTS warning but reserve A+ for >= 6 months (15,768,000 s).
    // TLS 1.3 remains a prerequisite for A/A+ in this simplified model.
    const maxAge = Number(policy?.max_age_seconds);
    const validHsts = policy?.enabled === true && Number.isFinite(maxAge) && maxAge > 0 && maxAge <= 63072000;
    const longHsts = validHsts && maxAge >= 15768000;
    const tls13 = allow13 && suites.some(name => meta(name).tls13), tls12 = allow12 && suites.some(name => !meta(name).tls13);
    const active = suites.filter(name => (meta(name).tls13 ? allow13 : allow12)).map(meta);
    const weakest = active.length ? Math.min(...active.map(info => info.bits)) : 0;
    const strongest = active.length ? Math.max(...active.map(info => info.bits)) : 0;
    const cipherPercent = bits => bits >= 256 ? 100 : bits >= 128 ? 80 : 0;
    const groups = keyExchangeGroups || CLASSIC.filter(name => name !== "secp384r1" || p384);
    // 100% key exchange can be observed with hybrid PQC and RSA 2048,
    // even when other classical groups are offered (cf. SSL Labs mf.gov.pl).
    // This is a potential score, not a reconstruction of actual handshakes.
    const onlyP384 = groups.length === 1 && groups[0] === "secp384r1";
    const strongExchange = (tls13 && usePqc) || (onlyP384 && certCapsForP384(certificateKey));
    const certCaps = certificateKey === "ECDSA P-384" || /^RSA\s+(?:4096|[5-9]\d{3}|\d{5,})$/.test(certificateKey || "") ? 100
      : certificateKey === "ECDSA P-256" || /^RSA\s+(?:1024|2048|3072)$/.test(certificateKey || "") ? 90 : null;
    const score = {
      protocol: tls13 || tls12 ? 100 : 0,
      exchange: groups.length && (tls13 || tls12) ? (strongExchange ? 100 : 90) : 0,
      cipher: active.length ? (cipherPercent(weakest) + cipherPercent(strongest)) / 2 : 0
    };
    const letter = !tls13 && !tls12 ? "-" : !tls13 ? "A-" : longHsts ? "A+" : "A";
    const preloadEligible = !policy?.preload || (validHsts && policy.include_subdomains === true && maxAge >= 31536000);
    return { letter, score, hsts: validHsts, longHsts, preloadEligible, tls13, tls12, groups, onlyP384, certCaps };
  }
  function summarizeCertificateKeys(certs) {
    const counts = new Map();
    for (const cert of certs || []) {
      if (!cert?.key_algorithm) continue;
      counts.set(cert.key_algorithm, [...(counts.get(cert.key_algorithm) || []), cert.id]);
    }
    return [...counts].sort(([a], [b]) => a.localeCompare(b));
  }
  function simulateClient(clientId, suites, { tls12 = true, tls13 = true, groups = CLASSIC, certificates = [] } = {}) {
    const client = CLIENTS.find(item => item.id === clientId);
    if (!client || client.impossible) return "impossible";
    if (client.groups && !client.groups.some(group => groups.includes(group))) return "group";
    const metas = suites.map(meta);
    if (client.tls13 && tls13 && metas.some(item => item.tls13)) return "ok";
    if (!tls12) return "fail";
    const matching = metas.filter(info => !info.tls13 && client.tls12(info));
    const matchesCertificate = info => info.auth === "*" || !certificates.length || certificates.some(cert => String(cert.key_algorithm || "").startsWith(info.auth));
    if (matching.some(matchesCertificate)) return "ok";
    return matching.length ? "certificate" : "fail";
  }
  function build({ textarea, box12, box13, pqc, p384 = null, classicGroups = {}, early = null, after, global = null, hsts = null, certificates = null, active = () => true, onChange = () => { }, quic = true }) {
    const root = el("div", undefined, "tls-configurator");
    after.after(root);
    const presets = el("div", undefined, "tls-config-presets");
    const i18n = (node, key) => { node.dataset.i18n = key; return node; };
    const presetButtons = Object.keys(PRESETS).map(id => { const key = `tlsPreset${id[0].toUpperCase()}${id.slice(1)}`, button = i18n(el("button", t(key), "outline"), key); button.type = "button"; button.dataset.preset = id; button.title = t(`${key}Help`); button.dataset.i18nTitle = `${key}Help`; return button; });
    const custom = i18n(el("span", t("tlsPresetCustom"), "pill tls-config-custom"), "tlsPresetCustom");
    presets.append(i18n(el("span", t("tlsPresets"), "small-label"), "tlsPresets"), ...presetButtons, custom);
    const layout = el("div", undefined, "tls-config-layout");
    const tableWrap = el("div", undefined, "tls-config-suites"), side = el("div", undefined, "tls-config-side");
    layout.append(tableWrap, side);
    function helpInfo(key, message = t(key)) {
      const details = el("details", undefined, "metric-info tls-config-help");
      const summary = el("summary", "i");
      summary.dataset.i18nAria = "tlsMoreInfo";
      summary.setAttribute("aria-label", t("tlsMoreInfo"));
      const content = el("div", undefined, "metric-info-popover");
      const paragraph = el("p", message, "fine");
      if (message === t(key)) paragraph.dataset.i18n = key;
      content.append(paragraph); details.append(summary, content);
      return details;
    }
    presets.append(helpInfo("tlsConfiguratorHelp"));
    root.append(presets, layout);
    const supported = () => { const list = latestStatus?.tls?.cipher_suites; return Array.isArray(list) && list.length ? list : FALLBACK; };
    const limits = () => global?.() || null;
    const available = () => { const limit = limits(), names = supported(); return limit?.cipher_suites?.length ? names.filter(name => limit.cipher_suites.includes(name)) : names; };
    const versionAllowed = version => { const limit = limits(); return !limit || (version ? limit.tls13 !== false : limit.tls12 !== false); };
    const storeAll = () => !limits()?.cipher_suites?.length;
    const selected = () => String(textarea.value || "").split(/[\n,]+/).map(value => value.trim()).filter(Boolean);
    const controls = { secp384r1: p384, ...classicGroups };
    const selectedGroups = () => CLASSIC.filter(name => controls[name]?.checked !== false);
    const allowedGroups = () => {
      const limit = limits();
      return limit?.key_exchange_groups?.length ? limit.key_exchange_groups : CLASSIC.filter(name => name !== "secp384r1" || limit?.secp384r1 !== false);
    };
    const effective = () => { const names = available(), chosen = selected(); return (chosen.length ? chosen : names).filter(name => names.includes(name)); };
    const write = suites => {
      const names = available(), all = storeAll() && names.every(name => suites.includes(name));
      const value = all ? "" : names.filter(name => suites.includes(name)).join("\n");
      if (value === textarea.value) return;
      textarea.value = value;
      textarea.dispatchEvent(new Event("input", { bubbles: true }));
      onChange();
    };
    function suiteTable() {
      const names = available(), chosen = new Set(effective());
      const table = el("table", undefined, "tls-config-table");
      const head = el("thead"), headRow = el("tr");
      for (const key of ["", "tlsSuite", "tlsSuiteAuth", "tlsSuiteCipher", "tlsSuiteBits", "tlsSuiteRating"]) headRow.append(el("th", key ? t(key) : ""));
      head.append(headRow); table.append(head);
      const body = el("tbody");
      for (const [label, version, enabled] of [["TLS 1.3", true, box13.checked], ["TLS 1.2", false, box12.checked]]) {
        const group = el("tr", undefined, "tls-config-group"), toggleCell = el("td"), cell = el("td"); cell.colSpan = 5;
        const toggle = el("input", undefined, "switch"); toggle.type = "checkbox"; toggle.checked = enabled; toggle.dataset.version = version ? "13" : "12";
        toggle.disabled = !active() || (!enabled && !versionAllowed(version));
        toggle.setAttribute("aria-label", label);
        toggleCell.append(toggle);
        cell.append(el("strong", label), el("span", enabled ? t("tlsVersionOn") : t("tlsVersionOff"), `pill tls-config-state ${enabled ? "live" : ""}`.trim()));
        group.append(toggleCell, cell); body.append(group);
        for (const name of names.filter(item => meta(item).tls13 === version)) {
          const info = meta(name), row = el("tr"), check = el("input", undefined, "switch"); check.type = "checkbox"; check.checked = chosen.has(name); check.disabled = !enabled || !active(); check.dataset.suite = name;
          check.setAttribute("aria-label", name);
          const first = el("td"); first.append(check);
          const nameCell = el("td"); nameCell.append(el("code", name));
          const rating = info.bits === 256 ? ["tlsRatingStrong", "live"] : ["tlsRatingRecommended", ""];
          const ratingCell = el("td"); ratingCell.append(el("span", t(rating[0]), `pill ${rating[1]}`.trim()));
          row.classList.toggle("is-off", !enabled || !check.checked);
          row.append(first, nameCell, el("td", info.auth === "*" ? t("tlsSuiteAnyCert") : info.auth), el("td", info.cipher), el("td", String(info.bits)), ratingCell);
          body.append(row);
        }
      }
      table.append(body);
      table.addEventListener("change", event => {
        if (event.target.matches("input[data-version]")) {
          const box = event.target.dataset.version === "13" ? box13 : box12;
          box.checked = event.target.checked;
          if (!box13.checked) pqc.checked = false;
          box.dispatchEvent(new Event("change", { bubbles: true }));
          onChange();
          return;
        }
        if (!event.target.matches("input[data-suite]")) return;
        const checked = [...table.querySelectorAll("input[data-suite]:checked")].map(input => input.dataset.suite);
        const off = [...table.querySelectorAll("input[data-suite]:disabled")].filter(input => input.checked).map(input => input.dataset.suite);
        write([...new Set([...checked, ...off])]);
        render();
      });
      return table;
    }
    function grade(suites) {
      const policy = hsts?.() ?? {
        enabled: $("global-hsts-enabled")?.checked === true,
        max_age_seconds: $("global-hsts-age")?.value ?? 31536000,
        include_subdomains: $("global-hsts-sub")?.checked === true,
        preload: $("global-hsts-preload")?.checked === true,
      };
      const certs = certificates?.();
      const key = Array.isArray(certs) && certs.length === 1 ? certs[0]?.key_algorithm : null;
      return estimateGrade({ suites, tls12: box12.checked, tls13: box13.checked, pqc: pqc.checked, p384: p384?.checked !== false, keyExchangeGroups: selectedGroups(), certificateKey: key, hsts: policy });
    }
    function clientState(client, suites) {
      return simulateClient(client.id, suites, {
        tls12: box12.checked, tls13: box13.checked, groups: selectedGroups(), certificates: certificates?.() || [],
      });
    }
    function summary(expandedCertAlgorithms) {
      const suites = effective(), result = grade(suites);
      const card = el("div", undefined, "tls-config-grade");
      card.append(el("strong", result.letter, `tls-config-letter ${result.letter === "-" ? "is-bad" : ""}`.trim()));
      const bars = el("div", undefined, "tls-config-bars");
      for (const [key, value] of [["tlsScoreProtocol", result.score.protocol], ["tlsScoreKeyExchange", result.score.exchange], ["tlsScoreCipher", result.score.cipher]]) {
        const bar = el("div", undefined, "tls-config-bar"); const meter = el("i", undefined, "pr-meter"), fill = el("b"); fill.style.width = `${value}%`; meter.append(fill);
        bar.append(el("span", t(key)), meter, el("b", String(value))); bars.append(bar);
      }
      card.append(bars);
      const checks = el("ul", undefined, "tls-config-checks");
      const item = (ok, key) => { const li = el("li", t(key), ok ? "is-ok" : "is-warn"); li.prepend(el("span", ok ? "✓" : "!", "tls-config-mark")); checks.append(li); };
      item(true, "tlsCheckForwardSecrecy"); item(true, "tlsCheckAead"); item(true, "tlsCheckNoLegacy");
      item(result.tls13, result.tls13 ? "tlsCheckTls13" : "tlsCheckNoTls13");
      item(pqc.checked, pqc.checked ? "tlsCheckPqc" : "tlsCheckNoPqc");
      item(p384?.checked !== false, p384?.checked !== false ? "tlsCheckP384" : "tlsCheckNoP384");
      item(result.groups.length > 0, result.groups.length ? "tlsCheckKxSelected" : "tlsKxOneRequired");
      if (result.onlyP384) item(false, "tlsCheckP384OnlyCompatibility");
      if (!result.preloadEligible) item(false, "tlsCheckPreloadRequirements");
      if (result.onlyP384 && !pqc.checked && result.certCaps === 90) item(false, "tlsCheckCertificateCapsKx");
      if (result.onlyP384 && result.certCaps === null) item(false, "tlsCheckCertificateUnknown");
      item(result.longHsts, result.longHsts ? "tlsCheckHstsLong" : result.hsts ? "tlsCheckHstsShort" : "tlsCheckNoHsts");
      const compat = el("div", undefined, "tls-config-compat");
      compat.append(el("span", t("tlsCompatibility"), "small-label"));
      const list = el("ul");
      for (const client of CLIENTS) {
        const state = clientState(client, suites), li = el("li", undefined, `is-${state}`);
        li.append(el("span", { ok: "✓", group: "!", certificate: "!", fail: "✕", impossible: "✕" }[state], "tls-config-mark"), el("span", t(`tlsClient_${client.id}`)));
        if (state !== "ok") li.append(el("small", t(`tlsClientState_${state}`), "fine"));
        list.append(li);
      }
      compat.append(list);
      const quicNote = quic && box13.checked && !suites.includes("TLS13_AES_128_GCM_SHA256") ? i18n(el("p", t("tlsQuicAes128Note"), "fine tls-config-cert-warning"), "tlsQuicAes128Note") : null;
      return [card, certificateKeys(expandedCertAlgorithms), compat, checks, quicNote, helpInfo("tlsGradeNote")].filter(Boolean);
    }
    function certificateKeys(expandedCertAlgorithms) {
      const certs = (certificates ? certificates() : [...(typeof certificateInventory !== "undefined" ? certificateInventory.values() : [])]).filter(cert => cert?.key_algorithm);
      if (!certs.length) return null;
      const groups = new Map(summarizeCertificateKeys(certs));
      const p384Certs = groups.get("ECDSA P-384") || [];
      const box = el("section", undefined, "tls-config-certs");
      const heading = el("div", undefined, "tls-config-certs-heading");
      const headingText = i18n(el("strong", t("tlsCertificateKeys")), "tlsCertificateKeys");
      const total = el("span", String(certs.length), "pill tls-config-cert-total");
      const tip = t("tlsCertificateKeysHelp") + (p384Certs.length ? ` ${t("tlsCertificateP384").replace("{certificates}", p384Certs.join(", "))}` : "");
      heading.append(headingText, total, helpInfo("tlsCertificateKeysHelp", tip));
      box.append(heading);
      const list = el("div", undefined, "tls-config-cert-list");
      for (const [algorithm, ids] of groups) {
        const row = el("details", undefined, "tls-config-cert-row");
        row.dataset.algorithm = algorithm;
        row.open = expandedCertAlgorithms.has(algorithm);
        const summary = el("summary", undefined, "tls-config-cert-row-heading");
        const primary = el("span", undefined, "tls-config-cert-primary");
        primary.append(el("strong", algorithm), el("span", String(ids.length), "tls-config-cert-count"));
        const meter = el("span", undefined, "tls-config-cert-meter"); meter.setAttribute("aria-hidden", "true");
        const fill = el("i"); fill.style.width = `${100 * ids.length / certs.length}%`; meter.append(fill);
        summary.append(primary, meter);
        const items = el("div", undefined, "tls-config-cert-ids");
        items.append(i18n(el("span", t("tlsCertificateList"), "small-label"), "tlsCertificateList"));
        for (const id of ids) items.append(el("code", id));
        row.append(summary, items); list.append(row);
      }
      box.append(list);
      const ecdsa = [...groups.keys()].some(name => name.startsWith("ECDSA")), rsa = [...groups.keys()].some(name => name.startsWith("RSA"));
      const tls12 = effective().filter(name => !meta(name).tls13);
      if (box12.checked && ecdsa && !tls12.some(name => meta(name).auth === "ECDSA")) box.append(i18n(el("p", t("tlsCertificateNoEcdsaSuites"), "fine tls-config-cert-warning"), "tlsCertificateNoEcdsaSuites"));
      if (box12.checked && rsa && !tls12.some(name => meta(name).auth === "RSA")) box.append(i18n(el("p", t("tlsCertificateNoRsaSuites"), "fine tls-config-cert-warning"), "tlsCertificateNoRsaSuites"));
      return box;
    }
    function syncPresetState() {
      const chosen = selected(), names = available();
      let match = "";
      for (const [id, preset] of Object.entries(PRESETS)) {
        const resolved = presetSettings(id, names);
        const suites = typeof preset.suites === "function" || !storeAll() ? resolved.suites : [];
        const sameSuites = suites.length ? suites.length === chosen.length && suites.every(name => chosen.includes(name)) : !chosen.length;
        const sameGroups = !resolved.groups || (resolved.groups.length === selectedGroups().length && resolved.groups.every(name => selectedGroups().includes(name)));
        const sameExtras = (resolved.pqc === undefined || pqc.checked === resolved.pqc) &&
          (!early || resolved.early === undefined || early.checked === resolved.early);
        if (sameSuites && sameGroups && sameExtras && resolved.tls12 === box12.checked && resolved.tls13 === box13.checked) match = id;
      }
      for (const button of presetButtons) {
        const on = button.dataset.preset === match, preset = PRESETS[button.dataset.preset];
        button.classList.toggle("primary", on); button.classList.toggle("outline", !on); button.setAttribute("aria-pressed", String(on));
        const resolved = presetSettings(button.dataset.preset, names), subset = resolved.suites;
        const missingSuites = typeof preset.suites === "function" &&
          ((preset.tls13 && !subset.some(name => name.startsWith("TLS13_"))) || (preset.tls12 && !subset.some(name => !name.startsWith("TLS13_"))));
        button.disabled = !active() || missingSuites || (preset.tls12 && !versionAllowed(false)) || (preset.tls13 && !versionAllowed(true)) || !!preset.groups?.some(group => !allowedGroups().includes(group)) || (preset.pqc === true && !!limits() && limits().post_quantum !== true);
      }
      custom.hidden = !!match;
    }
    function render() {
      // Periodic TLS refreshes must not collapse expanded certificate ID lists.
      const expandedCertAlgorithms = new Set([...side.querySelectorAll(".tls-config-cert-row[open]")].map(row => row.dataset.algorithm));
      tableWrap.replaceChildren(suiteTable());
      side.replaceChildren(...summary(expandedCertAlgorithms));
      syncPresetState();
    }
    for (const button of presetButtons) button.addEventListener("click", () => {
      const preset = PRESETS[button.dataset.preset], resolved = presetSettings(button.dataset.preset, available());
      box12.checked = resolved.tls12; box13.checked = resolved.tls13;
      if (!resolved.tls13) pqc.checked = false;
      if (resolved.pqc !== undefined) pqc.checked = resolved.pqc;
      if (resolved.early !== undefined && early) early.checked = resolved.early;
      if (resolved.groups) for (const name of CLASSIC) if (controls[name]) controls[name].checked = resolved.groups.includes(name);
      const suites = typeof preset.suites === "function" || !storeAll() ? resolved.suites : [];
      textarea.value = suites.length ? suites.join("\n") : "";
      textarea.dispatchEvent(new Event("input", { bubbles: true }));
      onChange();
      render();
    });
    for (const box of [box12, box13, pqc, early, ...Object.values(controls)].filter(Boolean)) box.addEventListener("change", render);
    render();
    return { root, refresh: render };
  }
  function attach() {
    const textarea = $("tls-policy-ciphers"), box12 = $("tls-policy-12"), box13 = $("tls-policy-13"), pqc = $("tls-policy-pqc"), p384 = $("tls-policy-p384");
    if (!textarea || textarea.dataset.tlsConfigurator) return null;
    textarea.dataset.tlsConfigurator = "1";
    for (const id of ["tls-policy-effective", "tls-policy-available"]) { const node = $(id); if (node) node.hidden = true; }
    const versionSwitches = box12.closest(".tls-version-switches"); if (versionSwitches) versionSwitches.hidden = true;
    const holder = textarea.closest("label"); if (holder) holder.hidden = true; else textarea.hidden = true;
    for (const id of ["global-hsts-enabled", "global-hsts-age", "global-hsts-sub", "global-hsts-preload"]) {
      $(id)?.addEventListener("input", () => instance?.refresh());
      $(id)?.addEventListener("change", () => instance?.refresh());
    }
    return build({ textarea, box12, box13, pqc, p384, early: $("tls-policy-early"), classicGroups: { X25519: $("tls-policy-x25519"), secp256r1: $("tls-policy-p256") },
      certificates: () => typeof certificateInventory !== "undefined" ? [...certificateInventory.values()] : [],
      after: holder || textarea });
  }
  function mount(options) {
    for (const input of [options.textarea, options.box12, options.box13]) { const label = input.closest("label"); if (label) label.hidden = true; else input.hidden = true; }
    return build({ quic: false, ...options, after: options.textarea.closest("label") || options.textarea });
  }
  let instance = null;
  return { refresh() { if (!instance) instance = attach(); else instance.refresh(); }, mount, meta, effectiveHsts, estimateGrade, simulateClient, summarizeCertificateKeys, presetSettings };
})();
