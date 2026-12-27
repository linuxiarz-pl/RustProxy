"use strict";
window.rustProxyCacheRules = (() => {
  const MAX_RULES = 128;
  const STAGES = ["request", "response", "deliver"];
  const STAGE_KEYS = { request: "cacheRuleStageRequest", response: "cacheRuleStageResponse", deliver: "cacheRuleStageDeliver" };
  const FIELDS = {
    host: { ops: ["equals", "suffix", "prefix", "regex", "glob"], stages: STAGES },
    url: { ops: ["prefix", "regex", "glob", "equals", "contains"], stages: STAGES },
    path: { ops: ["prefix", "equals", "glob", "regex", "suffix", "contains"], stages: STAGES },
    extension: { ops: ["equals"], stages: STAGES },
    method: { ops: ["equals"], stages: STAGES },
    query: { ops: ["exists", "equals", "prefix", "regex"], name: true, stages: STAGES },
    header: { ops: ["exists", "equals", "contains", "prefix", "regex"], name: true, stages: STAGES },
    cookie: { ops: ["exists", "equals", "regex"], name: true, stages: STAGES },
    client_ip: { ops: ["cidr"], stages: STAGES },
    status: { ops: ["equals"], stages: ["response", "deliver"] },
    content_type: { ops: ["prefix", "equals", "regex"], stages: ["response", "deliver"] },
    response_header: { ops: ["exists", "equals", "contains", "regex"], name: true, stages: ["response", "deliver"] },
  };
  const ACTIONS = {
    request: ["pass", "cookie_pass", "lookup", "strip_cookies", "remove_named_cookies", "strip_query", "hash_header", "hash_cookie", "set_request_header", "remove_request_header"],
    response: ["ttl", "grace", "no_store", "allow_store", "ignore_cache_control", "strip_set_cookie", "store_compression", "set_backend_header", "remove_backend_header"],
    deliver: ["set_header", "default_header", "remove_header"],
  };
  const ASPECTS = { pass: "request_routing", cookie_pass: "request_routing", lookup: "request_routing", strip_cookies: "request_cookies", remove_named_cookies: "request_cookies", strip_query: "request_query", ttl: "ttl", grace: "grace", no_store: "store", allow_store: "store", store_compression: "store_compression" };
  const tk = (prefix, value) => t(`${prefix}${String(value).split("_").map(part => part[0].toUpperCase() + part.slice(1)).join("")}`);
  const fieldLabel = field => tk("cacheRuleField", field);
  const opLabel = op => tk("cacheRuleOp", op);
  const actionLabel = type => tk("cacheRuleAction", type);
  const splitList = value => String(value || "").split(/[\n,]+/).map(item => item.trim()).filter(Boolean);
  const durationUnits = [["s", 1], ["m", 60], ["h", 3600], ["d", 86400]];
  function slug(value, taken) {
    let base = String(value || "").toLowerCase().normalize("NFKD").replace(/[̀-ͯ]/g, "").replace(/ł/g, "l").replace(/[^a-z0-9_-]+/g, "-").replace(/^-+|-+$/g, "").slice(0, 56) || "rule";
    let candidate = base, n = 2;
    while (taken.has(candidate)) candidate = `${base}-${n++}`;
    return candidate;
  }
  function blankRule(taken, stage = "request") {
    const id = slug(t("cacheRuleNewName"), taken);
    return { id, name: t("cacheRuleNewName"), enabled: true, stage, match: "all", conditions: [], actions: [{ type: ACTIONS[stage][0] }], stop: false, vhosts: [] };
  }
  function normalize(rule) {
    return { ...structuredClone(rule), id: rule.id, name: rule.name || "", enabled: rule.enabled !== false, stage: rule.stage || "request", match: rule.match || "all", conditions: (rule.conditions || []).map(c => ({ ...structuredClone(c), values: [...(c.values || [])] })), actions: structuredClone(rule.actions || []), stop: !!rule.stop, hash_stage: !!rule.hash_stage, vhosts: [...(rule.vhosts || [])] };
  }
  function clean(rule, global) {
    const out = { ...structuredClone(rule), id: rule.id, name: rule.name, enabled: rule.enabled, stage: rule.stage, match: rule.match, conditions: rule.conditions.map(c => { const item = { ...structuredClone(c), field: c.field, operator: c.operator, values: c.operator === "exists" ? [] : [...c.values] }; if (FIELDS[c.field]?.name) item.name = c.name || ""; if (c.negate) item.negate = true; return item; }), actions: structuredClone(rule.actions), stop: rule.stop };
    delete out.hash_stage;
    delete out.vhosts;
    if (rule.hash_stage) out.hash_stage = true;
    if (global && rule.vhosts.length) out.vhosts = [...rule.vhosts];
    return out;
  }
  const flowMarker = rule => Array.isArray(rule.vcl_flow?.branches) && rule.vcl_flow.branches.length > 0;
  function flowFailure(rule) { return new Error(t("cacheRulesFlowInvalid").replace("{rule}", rule?.name || rule?.id || "VCL")); }
  function validateFlow(rules) {
    const groups = new Map();
    rules.forEach((rule, position) => {
      const flow = rule.vcl_flow;
      if (!flow) return;
      if (flow.version !== 1 || typeof flow.group !== "string" || !/^[A-Za-z0-9_-]{1,64}$/.test(flow.group) ||
          !Number.isInteger(flow.index) || flow.index < 0 || flow.index >= MAX_RULES || !Number.isInteger(flow.count) || flow.count < 1 || flow.count > MAX_RULES ||
          !Array.isArray(flow.guards || []) || (flow.guards || []).length > 16 ||
          !Array.isArray(flow.branches || []) || (flow.branches || []).length > 16) throw flowFailure(rule);
      if (!groups.has(flow.group)) groups.set(flow.group, []);
      groups.get(flow.group).push({ rule, position });
    });
    for (const members of groups.values()) {
      const first = members[0], count = first.rule.vcl_flow.count;
      if (members.length !== count) throw flowFailure(first.rule);
      let conditionCount = 0;
      const activeEntries = new Set(), lastBranches = new Map();
      members.forEach(({ rule, position }, index) => {
        const flow = rule.vcl_flow, guards = flow.guards || [];
        if (position !== first.position + index || flow.index !== index || flow.count !== count ||
            rule.enabled !== first.rule.enabled || JSON.stringify(rule.vhosts) !== JSON.stringify(first.rule.vhosts) ||
            rule.conditions.length || rule.match !== "all") throw flowFailure(rule);
        if (flowMarker(rule) && (rule.actions.length || rule.stop)) throw flowFailure(rule);
        guards.forEach((guard, depth) => {
          if (!guard || !Number.isInteger(guard.entry) || !Number.isInteger(guard.branch)) throw flowFailure(rule);
          const entry = members[guard.entry]?.rule;
          const ancestors = entry?.vcl_flow?.guards || [];
          if (guard.entry < 0 || guard.entry >= index || !activeEntries.has(guard.entry) || guard.branch < 0 || !entry || !flowMarker(entry) ||
              guard.branch >= entry.vcl_flow.branches.length || rule.stage !== entry.stage || rule.hash_stage !== entry.hash_stage ||
              ancestors.length !== depth || ancestors.some((ancestor, i) => ancestor.entry !== guards[i].entry || ancestor.branch !== guards[i].branch) ||
              guard.branch < (lastBranches.get(guard.entry) ?? 0)) throw flowFailure(rule);
          lastBranches.set(guard.entry, guard.branch);
        });
        for (const entry of activeEntries) if (!guards.some(guard => guard.entry === entry)) activeEntries.delete(entry);
        if (flowMarker(rule)) activeEntries.add(index);
        (flow.branches || []).forEach((branch, branchIndex, branches) => {
          if (!branch || !Array.isArray(branch.any) || !branch.any.length || branch.any.length > 128 ||
              branch.any.some(clause => !Array.isArray(clause) || clause.length > 16)) throw flowFailure(rule);
          if (branch.any.some(clause => !clause.length) && (branch.any.length !== 1 || branchIndex !== branches.length - 1)) throw flowFailure(rule);
          conditionCount += branch.any.reduce((sum, clause) => sum + clause.length, 0);
          if (conditionCount > 2048) throw flowFailure(rule);
        });
      });
    }
  }
  function newFlowGroup(taken) {
    let group;
    do { group = `vcl-${Array.from(crypto.getRandomValues(new Uint8Array(16)), byte => byte.toString(16).padStart(2, "0")).join("")}`; } while (taken.has(group));
    taken.add(group); return group;
  }
  const esc = value => String(value).replace(/\\/g, "\\\\").replace(/"/g, '\\"');
  const reEsc = value => String(value).replace(/[.*+?^${}()|[\]\\]/g, "\\$&");
  const globRe = value => String(value).split("*").map(reEsc).join(".*");
  function vclVar(field, name, stage) {
    const resp = stage === "deliver" ? "resp" : "beresp";
    return { host: "req.http.host", url: "req.url", path: "req.url", extension: "req.url", method: "req.method", query: "req.url", header: `req.http.${name}`, cookie: "req.http.Cookie", client_ip: "client.ip", status: `${resp}.status`, content_type: `${resp}.http.Content-Type`, response_header: `${resp}.http.${name}` }[field];
  }
  function vclCondition(c, stage) {
    const variable = vclVar(c.field, c.name, stage), values = c.values || [];
    const one = value => {
      if (c.field === "status") { const m = String(value).match(/^(\d)xx$/i); if (m) return `(${variable} >= ${m[1]}00 && ${variable} <= ${m[1]}99)`; const r = String(value).split("-"); if (r.length === 2) return `(${variable} >= ${r[0]} && ${variable} <= ${r[1]})`; return `${variable} == ${value}`; }
      if (c.field === "client_ip") return `client.ip ~ ${c.ruleAcl || "rule_acl"} /* ${value} */`;
      if (c.field === "extension") return `req.url ~ "\\.${reEsc(value)}(\\?|$)"`;
      if (c.field === "query") return c.operator === "exists" ? `req.url ~ "[?&]${reEsc(c.name)}="` : `req.url ~ "[?&]${reEsc(c.name)}=${c.operator === "regex" ? value : reEsc(value)}${c.operator === "equals" ? "(&|$)" : ""}"`;
      if (c.field === "cookie") return c.operator === "exists" ? `req.http.Cookie ~ "(^|;\\s*)${reEsc(c.name)}="` : `req.http.Cookie ~ "(^|;\\s*)${reEsc(c.name)}=${c.operator === "regex" ? value : `${reEsc(value)}(;|$)`}"`;
      if (c.field === "path" && c.operator === "equals") return `req.url ~ "^${reEsc(value)}(\\?|$)"`;
      switch (c.operator) {
        case "equals": return `${variable} == "${esc(value)}"`;
        case "prefix": return `${variable} ~ "^${esc(reEsc(value))}"`;
        case "suffix": return `${variable} ~ "${esc(reEsc(value))}$"`;
        case "contains": return `${variable} ~ "${esc(reEsc(value))}"`;
        case "glob": return `${variable} ~ "^${esc(globRe(value))}$"`;
        case "regex": return `${variable} ~ "${esc(value)}"`;
        default: return variable;
      }
    };
    let expr = c.operator === "exists" && !["query", "cookie"].includes(c.field) ? variable : values.length > 1 ? `(${values.map(one).join(" || ")})` : one(values[0] ?? "");
    if (c.negate) expr = `!(${expr})`;
    return expr;
  }
  function vclActions(rule) {
    return rule.actions.map(a => {
      switch (a.type) {
        case "pass": return "return (pass);";
        case "cookie_pass": return "return (cookie_pass);";
        case "lookup": return rule.hash_stage ? "return (lookup);" : "return (hash);";
        case "strip_cookies": return a.keep?.length ? `# keep only cookies: ${a.keep.join(", ")}\nset req.http.Cookie = regsuball(req.http.Cookie, "(^|;\\s*)(?!(${a.keep.map(reEsc).join("|")})=)[^;=]+=[^;]*", "");` : "unset req.http.Cookie;";
        case "remove_named_cookies": return `remove_req_cookies(${(a.names || []).map(name => `"${esc(name)}"`).join(", ")});`;
        case "strip_query": return a.keep_only ? `# keep only query parameters: ${(a.params || []).join(", ")}` : (a.params?.length ? `set req.url = regsuball(req.url, "([?&])(${a.params.map(p => globRe(p).replace(/\.\*/g, "[^=&]*")).join("|")})=[^&]*", "\\1");` : `set req.url = regsub(req.url, "\\?.*$", "");`);
        case "hash_header": return `hash_data(req.http.${a.name});`;
        case "hash_cookie": return `hash_data(regsub(req.http.Cookie, "^.*(?:^|;\\s*)${reEsc(a.name)}=([^;]*).*$", "\\1"));`;
        case "set_request_header": return `set req.http.${a.name} = "${esc(a.value ?? "")}";`;
        case "remove_request_header": return `unset req.http.${a.name};`;
        case "ttl": return `set beresp.ttl = ${a.seconds ?? 0}s;`;
        case "grace": return `set beresp.grace = ${a.seconds ?? 0}s;`;
        case "no_store": return "set beresp.uncacheable = true;";
        case "allow_store": return "set beresp.uncacheable = false;";
        case "ignore_cache_control": return "unset beresp.http.Cache-Control;";
        case "strip_set_cookie": return "unset beresp.http.Set-Cookie;";
        case "store_compression": return ({ gzip: "set beresp.do_gzip = true;", br: "set beresp.do_brotli = true;", identity: "set beresp.do_gunzip = true;", off: "set beresp.do_gzip = false;" })[a.encoding] || `# store ${a.encoding} (RustProxy extension)`;
        case "set_backend_header": return `set beresp.http.${a.name} = "${esc(a.value ?? "")}";`;
        case "remove_backend_header": return `unset beresp.http.${a.name};`;
        case "set_header": return `set resp.http.${a.name} = "${esc(a.value ?? "")}";`;
        case "remove_header": return `unset resp.http.${a.name};`;
        case "default_header": return `if (!resp.http.${a.name}) { set resp.http.${a.name} = "${esc(a.value ?? "")}"; }`;
        default: return `# ${a.type}`;
      }
    });
  }
  function ruleVcl(rule) {
    const lines = vclActions(rule).flatMap(line => line.split("\n"));
    if (rule.stop && !lines.some(line => /^return\s*\(/.test(line)))
      lines.push(`return (${rule.stage === "request" ? (rule.hash_stage ? "lookup" : "hash") : "deliver"});`);
    const conditions = rule.conditions.map(c => vclCondition(c, rule.stage));
    const joined = conditions.join(rule.match === "any" ? " ||\n    " : " &&\n    ");
    const body = lines.map(line => `    ${line}`).join("\n");
    const head = `# ${rule.name || rule.id}${rule.enabled === false ? " (disabled)" : ""}${rule.vhosts?.length ? ` / vhosts: ${rule.vhosts.join(", ")}` : ""}`;
    const limits = [];
    if (rule.enabled === false) limits.push("This rule is DISABLED in RustProxy; the preview is not executable equivalently.");
    if (rule.vhosts?.length) limits.push("Vhost targeting is stored in RustProxy config, not represented by VCL.");
    if (rule.conditions.some(c => ["client_ip", "extension", "query", "cookie"].includes(c.field)))
      limits.push("One or more graphical conditions have no guaranteed VCL import round-trip.");
    if (rule.actions.some(a => ["hash_cookie", "strip_query", "strip_cookies", "default_header", "ignore_cache_control"].includes(a.type)))
      limits.push("One or more graphical actions are only approximated in this VCL display.");
    if (rule.actions.some(a => a.type === "store_compression" && ["br", "zstd"].includes(a.encoding)))
      limits.push("Brotli/Zstandard storage is a RustProxy extension; stock Varnish only has do_gzip/do_gunzip.");
    if (rule.actions.some(a => a.type === "remove_named_cookies"))
      limits.push("remove_req_cookies() is a RustProxy extension, not standard Varnish VCL.");
    if (rule.actions.some(a => a.type === "cookie_pass"))
      limits.push("return(cookie_pass) is a RustProxy extension (Cookie guard); stock Varnish only knows return(pass).");
    const notes = limits.map(limit => `# PREVIEW LIMITATION: ${limit}`).join("\n");
    const description = notes ? `${head}\n${notes}` : head;
    return conditions.length ? `${description}\nif (${joined}) {\n${body}\n}` : `${description}\n${body.replace(/^ {4}/gm, "")}`;
  }
  function exportVcl(rules) {
    if (rules.some(rule => rule.vcl_flow)) throw new Error(t("cacheRulesFlowExportJson"));
    const subs = { request: "vcl_recv", response: "vcl_backend_response", deliver: "vcl_deliver" };
    const blocks = [
      "vcl 4.1;",
      "# RustProxy DISPLAY PREVIEW, not a lossless VCL backup or a deployable Varnish config.",
      "# Source of truth: saved graphical rules. Import supports only the documented subset.",
      "# Some rules (client IP, cookie allowlists, hash_cookie, disabled rules and other actions)",
      "# have no matching VCL importer syntax. Check Rules -> Cache & VCL guide."
    ];
    const indent = text => text.replace(/^/gm, "    ");
    for (const stage of STAGES) {
      const items = rules.filter(rule => rule.stage === stage);
      const main = items.filter(rule => !rule.hash_stage).map(rule => ({ ...rule, actions: rule.actions.filter(a => !a.type.startsWith("hash_")) })).filter(rule => rule.actions.length || rule.stop);
      const hash = items.map(rule => ({ ...rule, actions: rule.hash_stage ? rule.actions : rule.actions.filter(a => a.type.startsWith("hash_")) })).filter(rule => (rule.actions.length || (rule.stop && rule.hash_stage)) && stage === "request");
      if (main.length) blocks.push(`\nsub ${subs[stage]} {\n${main.map(rule => indent(ruleVcl(rule))).join("\n\n")}\n}`);
      if (hash.length) blocks.push(`\nsub vcl_hash {\n${hash.map(rule => indent(ruleVcl(rule))).join("\n\n")}\n}`);
    }
    return blocks.join("\n");
  }
  function summary(rule) {
    const actions = rule.actions.map(a => {
      if (a.type === "ttl" || a.type === "grace") return `${actionLabel(a.type)} ${fmtDuration(a.seconds)}`;
      if (a.type === "store_compression") return `${actionLabel(a.type)}: ${t(`cacheStoreEncoding${(a.encoding || "gzip")[0].toUpperCase()}${(a.encoding || "gzip").slice(1)}`)}`;
      if (a.type === "strip_query") return `${actionLabel(a.type)}${a.params?.length ? `: ${a.params.join(", ")}` : ""}`;
      if (a.type === "remove_named_cookies") return `${actionLabel(a.type)}: ${(a.names || []).join(", ")}`;
      if (a.type === "set_header" || a.type === "default_header" || a.type === "set_backend_header" || a.type === "set_request_header") return `${actionLabel(a.type)}: ${a.name || "-"}${a.value ? ` = ${a.value}` : ""}`;
      if (a.type === "remove_header" || a.type === "remove_backend_header" || a.type === "remove_request_header" || a.type === "hash_header" || a.type === "hash_cookie") return `${actionLabel(a.type)}: ${a.name || "-"}`;
      return actionLabel(a.type);
    });
    return actions.join(" / ");
  }
  function fmtDuration(seconds) {
    seconds = Number(seconds) || 0;
    for (const [unit, size] of [...durationUnits].reverse()) if (seconds >= size && seconds % size === 0) return `${seconds / size}${unit}`;
    return `${seconds}s`;
  }
  const templatePass = (label, conditions, match = "all") => ({
    name: t(label), stage: "request", match, conditions,
    actions: [{ type: "pass" }], stop: true,
  });
  const templateCookieGuard = (label, conditions, match = "all") => ({
    ...templatePass(label, conditions, match), actions: [{ type: "cookie_pass" }],
  });
  const templatePath = (value) => ({ field: "path", operator: "regex", values: [value] });
  const templateResponse = (label, conditions, actions, enabled = false) => ({
    name: t(label), stage: "response", match: "all", conditions, actions, enabled,
  });
  const templateDeliver = (label, conditions, actions, enabled = true) => ({
    name: t(label), stage: "deliver", match: "all", conditions, actions, enabled,
  });
  const protectedPaths = "^/(?:admin|auth|login|logout|user|users|account|profile|settings|dashboard|cart|checkout|orders|billing|payment)(?:/|[?]|$)";
  const TEMPLATES = {
    wordpress: () => [
      { name: t("cacheRuleTplWordpress"), stage: "request", match: "all", conditions: [{ field: "path", operator: "regex", values: ["^/(wp-admin|wp-login\\.php|xmlrpc\\.php|wp-json)"] }], actions: [{ type: "pass" }] },
      { name: t("cacheRuleTplWordpressCookies"), stage: "request", match: "all", conditions: [{ field: "header", name: "cookie", operator: "regex", values: ["wordpress_logged_in_|comment_author_|woocommerce_items_in_cart|wp-postpass_"] }], actions: [{ type: "cookie_pass" }] },
    ],
    static: () => [
      { name: t("cacheRuleTplStaticCookies"), stage: "request", match: "all", conditions: [{ field: "extension", operator: "equals", values: ["css", "js", "mjs", "png", "jpg", "jpeg", "gif", "webp", "avif", "svg", "ico", "woff", "woff2"] }], actions: [{ type: "strip_cookies", keep: [] }] },
      { name: t("cacheRuleTplStaticTtl"), stage: "response", match: "all", conditions: [{ field: "extension", operator: "equals", values: ["css", "js", "mjs", "png", "jpg", "jpeg", "gif", "webp", "avif", "svg", "ico", "woff", "woff2"] }, { field: "status", operator: "equals", values: ["200"] }], actions: [{ type: "ttl", seconds: 2592000 }, { type: "strip_set_cookie" }] },
    ],
    // No TTL on purpose: the origin's Cache-Control stays in charge.
    staticsetcookie: () => [templateResponse("cacheRuleTplStaticsetcookie", [
      { field: "extension", operator: "equals", values: ["css", "js", "mjs", "png", "jpg", "jpeg", "gif", "webp", "avif", "svg", "ico", "woff", "woff2"] },
      { field: "status", operator: "equals", values: ["200"] },
      { field: "response_header", name: "Cache-Control", operator: "regex", values: ["(?i)(?:^|,)[ \\t]*public[ \\t]*(?:,|$)"] },
      { field: "response_header", name: "Cache-Control", operator: "regex", values: ["(?i)(?:^|,)[ \\t]*(?:private|no-store|no-cache|must-understand)[ \\t]*(?:[=,]|$)"], negate: true },
      { field: "content_type", operator: "regex", values: ["(?i)^[ \\t]*(?:text/html|application/xhtml)"], negate: true },
    ], [{ type: "strip_set_cookie" }])],
    cdn: () => {
      const technical = "(?:__cf_bm|cf_clearance|_cfuvid|__cfruid|__cfseq|_abck|ak_bmsc|bm_sz|bm_sv)";
      return [
        { name: t("cacheRuleTplCdnMethods"), stage: "request", match: "all", conditions: [{ field: "method", operator: "equals", values: ["GET", "HEAD"], negate: true }], actions: [{ type: "pass" }], stop: true },
        { name: t("cacheRuleTplCdnPrivate"), stage: "request", match: "all", conditions: [{ field: "path", operator: "regex", values: ["^/(admin|api|auth|login|logout|panel|konto|dashboard)(/|$)"] }], actions: [{ type: "pass" }], stop: true },
        { name: t("cacheRuleTplCdnAuth"), stage: "request", match: "all", conditions: [{ field: "header", name: "Authorization", operator: "exists" }], actions: [{ type: "pass" }], stop: true },
        { name: t("cacheRuleTplCdnStrip"), stage: "request", match: "all", conditions: [{ field: "header", name: "Cookie", operator: "regex", values: [`^${technical}=[^;]*(?:;[ \\t]*${technical}=[^;]*)*$`] }], actions: [{ type: "strip_cookies", keep: [] }] },
        { name: t("cacheRuleTplCdnRemaining"), stage: "request", match: "all", conditions: [{ field: "header", name: "Cookie", operator: "exists" }], actions: [{ type: "cookie_pass" }], stop: true },
      ];
    },
    publiccookies: () => [{
      name: t("cacheRuleTplPubliccookies"), enabled: false, stage: "request", match: "all",
      conditions: [
        { field: "method", operator: "equals", values: ["GET", "HEAD"] },
        { field: "header", name: "Cookie", operator: "exists" },
        { field: "header", name: "Authorization", operator: "exists", negate: true },
        { field: "path", operator: "regex", values: ["^/(admin|api|auth|login|logout|account|profile|user|settings|dashboard|cart|checkout|panel|konto|wp-admin|wp-login[.]php)(/|[?]|$)"], negate: true },
      ],
      actions: [{ type: "remove_named_cookies", names: ["REPLACE_WITH_VERIFIED_PARENT_COOKIE_NAME"] }], stop: false,
    }],
    // First-party names set on the site's own domain by Google tags and read by their scripts in the
    // browser. Server-side tagging cookies (FPID, FPLC, FPAU, FPGCL*) are left out: a server reads them.
    analytics: () => [
      { name: t("cacheRuleTplAnalyticsCookies"), stage: "request", match: "all", conditions: [
        { field: "method", operator: "equals", values: ["GET", "HEAD"] },
        { field: "header", name: "Cookie", operator: "exists" },
      ], actions: [{ type: "remove_named_cookies", names: ["_ga", "_ga_*", "_gid", "_gat", "_gat_*", "_gac_*", "_dc_gtm_*", "__utm*", "AMP_TOKEN", "_gcl_*", "__gads", "__gpi", "__gpi_optout", "__eoi", "__gsas", "GED_PLAYLIST_ACTIVITY", "TESTCOOKIESENABLED", "FCCDCF", "FCNEC"] }] },
      { name: t("cacheRuleTplAnalyticsQuery"), stage: "request", match: "all", conditions: [
        { field: "method", operator: "equals", values: ["GET", "HEAD"] },
      ], actions: [{ type: "strip_query", params: ["utm_*", "gclid", "gclsrc", "dclid", "gbraid", "wbraid", "gad_*", "srsltid", "_gl", "_ga"] }] },
    ],
    tracking: () => [{ name: t("cacheRuleTplTracking"), stage: "request", match: "all", conditions: [], actions: [{ type: "strip_query", params: ["utm_*", "fbclid", "gclid", "msclkid", "mc_cid", "mc_eid", "_ga"] }] }],
    api: () => [{ name: t("cacheRuleTplApi"), stage: "request", match: "all", conditions: [{ field: "path", operator: "prefix", values: ["/api/"] }], actions: [{ type: "pass" }] }],
    language: () => [{ name: t("cacheRuleTplLanguage"), stage: "request", match: "all", conditions: [], actions: [{ type: "hash_cookie", name: "lang" }] }],
    headers: () => [{ name: t("cacheRuleTplHeaders"), stage: "deliver", match: "all", conditions: [], actions: [{ type: "remove_header", name: "X-Powered-By" }] }],
    browser: () => [{ name: t("cacheRuleTplBrowser"), stage: "deliver", match: "all", conditions: [{ field: "extension", operator: "equals", values: ["css", "js", "mjs", "png", "jpg", "jpeg", "gif", "webp", "avif", "svg", "ico", "woff", "woff2"] }, { field: "status", operator: "equals", values: ["200"] }], actions: [{ type: "set_header", name: "Cache-Control", value: "public, max-age=2592000" }] }],
    nobrowser: () => [{ name: t("cacheRuleTplNoBrowser"), stage: "deliver", match: "any", conditions: [{ field: "content_type", operator: "prefix", values: ["text/html"] }, { field: "path", operator: "prefix", values: ["/admin", "/account"] }], actions: [{ type: "set_header", name: "Cache-Control", value: "no-store" }] }],
    security: () => [{ name: t("cacheRuleTplSecurity"), stage: "deliver", match: "all", conditions: [], actions: [{ type: "default_header", name: "X-Content-Type-Options", value: "nosniff" }, { type: "default_header", name: "Referrer-Policy", value: "strict-origin-when-cross-origin" }] }],
    safemethods: () => [templatePass("cacheRuleTplSafemethods", [{ field: "method", operator: "equals", values: ["GET", "HEAD"], negate: true }])],
    authbypass: () => [templatePass("cacheRuleTplAuthbypass", [{ field: "header", name: "Authorization", operator: "exists" }])],
    cookiepass: () => [templateCookieGuard("cacheRuleTplCookiepass", [{ field: "header", name: "Cookie", operator: "exists" }])],
    sessioncookies: () => [templateCookieGuard("cacheRuleTplSessioncookies", [{ field: "header", name: "Cookie", operator: "regex", values: ["(?:^|;[ \\t]*)(?:session|sessionid|PHPSESSID|laravel_session|connect[.]sid|sid)="] }])],
    privateroutes: () => [
      templatePass("cacheRuleTplPrivateroutesPass", [templatePath(protectedPaths)]),
      templateResponse("cacheRuleTplPrivateroutesStore", [templatePath(protectedPaths)], [{ type: "no_store" }], true),
      templateDeliver("cacheRuleTplPrivateroutesBrowser", [templatePath(protectedPaths)], [{ type: "set_header", name: "Cache-Control", value: "private, no-store" }]),
    ],
    preview: () => [templatePass("cacheRuleTplPreview", [
      templatePath("^/(?:preview|draft)(?:/|[?]|$)"),
      { field: "query", name: "preview", operator: "exists" },
      { field: "query", name: "draft", operator: "exists" },
    ], "any")],
    checkout: () => [templatePass("cacheRuleTplCheckout", [templatePath("^/(?:cart|checkout|payment|billing|orders?)(?:/|[?]|$)")])],
    webhooks: () => [templatePass("cacheRuleTplWebhooks", [templatePath("^/(?:webhooks?|callbacks?|hooks)(?:/|[?]|$)")])],
    healthchecks: () => [templatePass("cacheRuleTplHealthchecks", [templatePath("^/(?:health|healthz|readyz|livez|metrics|status)(?:/|[?]|$)")])],
    graphql: () => [templatePass("cacheRuleTplGraphql", [templatePath("^/graphql(?:/|[?]|$)")])],
    streaming: () => [templatePass("cacheRuleTplStreaming", [
      { field: "header", name: "Accept", operator: "contains", values: ["text/event-stream"] },
      { field: "header", name: "Upgrade", operator: "exists" },
    ], "any")],
    signedurls: () => [templatePass("cacheRuleTplSignedurls", [
      ...["token", "access_token", "signature", "sig", "auth_token"].map(name => ({ field: "query", name, operator: "exists" })),
    ], "any")],
    woocommerce: () => [
      templatePass("cacheRuleTplWoocommerce", [templatePath("^/(?:cart|checkout|my-account)(?:/|[?]|$)")]),
      templateCookieGuard("cacheRuleTplWoocommerceCookies", [
        { field: "header", name: "Cookie", operator: "regex", values: ["(?:^|;[ \\t]*)(?:wordpress_logged_in_[^=;]*|woocommerce_items_in_cart|wp_woocommerce_session_[^=;]*|woocommerce_cart_hash)="] },
      ]),
    ],
    django: () => [templateCookieGuard("cacheRuleTplDjango", [{ field: "cookie", name: "sessionid", operator: "exists" }])],
    laravel: () => [templateCookieGuard("cacheRuleTplLaravel", [{ field: "header", name: "Cookie", operator: "regex", values: ["(?:^|;[ \\t]*)(?:laravel_session|PHPSESSID)="] }])],
    authjs: () => [templateCookieGuard("cacheRuleTplAuthjs", [{ field: "header", name: "Cookie", operator: "regex", values: ["(?:^|;[ \\t]*)(?:__Secure-)?(?:next-auth[.]session-token|authjs[.]session-token)="] }])],
    aspnet: () => [templateCookieGuard("cacheRuleTplAspnet", [{ field: "header", name: "Cookie", operator: "regex", values: ["(?:^|;[ \\t]*)(?:[.]AspNetCore[.]Cookies|ASP[.]NET_SessionId)="] }])],
    drupal: () => [templateCookieGuard("cacheRuleTplDrupal", [{ field: "header", name: "Cookie", operator: "regex", values: ["(?:^|;[ \\t]*)(?:S?SESS[a-fA-F0-9]+)="] }])],
    publicjson: () => [templateResponse("cacheRuleTplPublicjson", [
      { field: "path", operator: "prefix", values: ["/api/public/"] },
      { field: "status", operator: "equals", values: ["200"] },
      { field: "content_type", operator: "prefix", values: ["application/json"] },
    ], [{ type: "ttl", seconds: 60 }, { type: "grace", seconds: 30 }])],
    publicpages: () => [templateResponse("cacheRuleTplPublicpages", [
      templatePath("^/(?:blog|news|articles|catalog|products)(?:/|[?]|$)"),
      { field: "status", operator: "equals", values: ["200"] },
      { field: "content_type", operator: "prefix", values: ["text/html"] },
    ], [{ type: "ttl", seconds: 300 }, { type: "grace", seconds: 60 }])],
    feeds: () => [templateResponse("cacheRuleTplFeeds", [
      templatePath("^/(?:feed|rss|rss[.]xml|atom[.]xml)(?:/|[?]|$)"),
      { field: "status", operator: "equals", values: ["200"] },
    ], [{ type: "ttl", seconds: 600 }])],
    sitemap: () => [templateResponse("cacheRuleTplSitemap", [
      templatePath("^/(?:sitemap(?:_index)?[.]xml|sitemap/)") ,
      { field: "status", operator: "equals", values: ["200"] },
    ], [{ type: "ttl", seconds: 3600 }])],
    hashedassets: () => [templateResponse("cacheRuleTplHashedassets", [
      templatePath("^/(?:assets|static|build)/[^?]*[.-][a-zA-Z0-9_-]{8,}[.](?:js|mjs|css|png|webp|avif|svg|woff2?)(?:[?]|$)"),
      { field: "status", operator: "equals", values: ["200"] },
    ], [{ type: "ttl", seconds: 31536000 }])],
    imagecache: () => [templateResponse("cacheRuleTplImagecache", [
      { field: "extension", operator: "equals", values: ["png", "jpg", "jpeg", "webp", "avif", "gif", "svg"] },
      { field: "status", operator: "equals", values: ["200"] },
    ], [{ type: "ttl", seconds: 86400 }])],
    fontcache: () => [templateResponse("cacheRuleTplFontcache", [
      { field: "extension", operator: "equals", values: ["woff", "woff2", "ttf", "otf"] },
      { field: "status", operator: "equals", values: ["200"] },
    ], [{ type: "ttl", seconds: 2592000 }])],
    searchttl: () => [templateResponse("cacheRuleTplSearchttl", [
      { field: "path", operator: "prefix", values: ["/search"] },
      { field: "status", operator: "equals", values: ["200"] },
    ], [{ type: "ttl", seconds: 15 }])],
    nocachehtml: () => [
      templateResponse("cacheRuleTplNocachehtmlResponse", [{ field: "content_type", operator: "prefix", values: ["text/html"] }], [{ type: "no_store" }], true),
      templateDeliver("cacheRuleTplNocachehtmlDeliver", [{ field: "content_type", operator: "prefix", values: ["text/html"] }], [{ type: "set_header", name: "Cache-Control", value: "no-store" }]),
    ],
    privateapi: () => [
      templatePass("cacheRuleTplPrivateapiPass", [{ field: "path", operator: "prefix", values: ["/api/private/"] }]),
      templateResponse("cacheRuleTplPrivateapiStore", [{ field: "path", operator: "prefix", values: ["/api/private/"] }], [{ type: "no_store" }], true),
      templateDeliver("cacheRuleTplPrivateapiBrowser", [{ field: "path", operator: "prefix", values: ["/api/private/"] }], [{ type: "set_header", name: "Cache-Control", value: "private, no-store" }]),
    ],
    privatedownloads: () => [
      { ...templatePass("cacheRuleTplPrivatedownloadsPass", [{ field: "path", operator: "prefix", values: ["/private-downloads/"] }]), enabled: false },
      templateDeliver("cacheRuleTplPrivatedownloadsBrowser", [{ field: "path", operator: "prefix", values: ["/private-downloads/"] }], [{ type: "set_header", name: "Cache-Control", value: "private, no-store" }], false),
    ],
    stagingnoindex: () => [templateDeliver("cacheRuleTplStagingnoindex", [], [{ type: "default_header", name: "X-Robots-Tag", value: "noindex, nofollow" }], false)],
    frameguard: () => [templateDeliver("cacheRuleTplFrameguard", [], [{ type: "default_header", name: "X-Frame-Options", value: "SAMEORIGIN" }], false)],
  };
  const TEMPLATE_GROUPS = [
    { id: "privacy", keys: ["safemethods", "authbypass", "cookiepass", "sessioncookies", "privateroutes", "preview", "checkout", "webhooks", "healthchecks", "graphql", "streaming", "signedurls", "nocachehtml", "privateapi", "privatedownloads"] },
    { id: "frameworks", keys: ["wordpress", "woocommerce", "django", "laravel", "authjs", "aspnet", "drupal"] },
    { id: "cookies", keys: ["analytics", "cdn", "publiccookies"] },
    { id: "public", keys: ["publicjson", "publicpages", "feeds", "sitemap", "hashedassets", "imagecache", "fontcache", "searchttl", "static", "staticsetcookie", "tracking"] },
    { id: "variants", keys: ["language"] },
    { id: "delivery", keys: ["headers", "browser", "nobrowser", "security", "stagingnoindex", "frameguard"] },
    { id: "other", keys: ["api"] },
  ];
  const templateName = key => t(key === "nobrowser" ? "cacheRuleTplNoBrowser" : `cacheRuleTpl${key[0].toUpperCase()}${key.slice(1)}`);
  const templateHelp = key => t(`cacheRuleTplHelp${key[0].toUpperCase()}${key.slice(1)}`);
  const templateAvailable = (key, scope) => scope === "vhost" || key !== "publiccookies";
  function applicableGlobals(vhostId) {
    return (envelope?.config?.cache?.rules || []).filter(rule => rule.enabled !== false && (!rule.vhosts?.length || rule.vhosts.includes(vhostId)));
  }
  function cookieOnlyPass(rule) {
    if (rule.stage !== "request" || !rule.actions.some(a => a.type === "pass")) return false;
    const isCookie = c => !c.negate && (c.field === "cookie" || (c.field === "header" && String(c.name || "").trim().toLowerCase() === "cookie"));
    const cookies = rule.conditions.filter(isCookie);
    if (!cookies.length) return false;
    if (rule.match === "any") return rule.conditions.every(isCookie);
    return rule.conditions.every(c => isCookie(c) || (c.field === "method" && !c.negate));
  }
  function aspects(rule) { return new Set(rule.actions.map(a => ASPECTS[a.type]).filter(Boolean)); }
  function conflictsFor(vhostRules, globals) {
    const notes = [];
    for (const local of vhostRules.filter(rule => rule.enabled !== false)) {
      const mine = aspects(local);
      if (!mine.size) continue;
      for (const global of globals) {
        if (global.stage !== local.stage) continue;
        const shared = [...aspects(normalize(global))].filter(aspect => mine.has(aspect));
        if (shared.length) notes.push(t("cacheRulesOverrideNotice").replace("{vhost}", local.name || local.id).replace("{global}", global.name || global.id).replace("{aspects}", shared.map(aspect => ({ request_cookies: actionLabel("strip_cookies"), request_query: actionLabel("strip_query") })[aspect] || t(`cacheRuleAspect${aspect[0].toUpperCase()}${aspect.slice(1)}`)).join(", ")));
      }
    }
    return notes;
  }
  function globalOverrideNotes(rule) {
    const vhosts = envelope?.config?.vhosts || [], mine = aspects(rule), overriddenBy = [], skippedBy = [];
    for (const vhost of vhosts) {
      if (rule.vhosts?.length && !rule.vhosts.includes(vhost.id)) continue;
      if (vhost.cache?.ignore_global_rules) { skippedBy.push(vhost.id); continue; }
      if ((vhost.cache?.rules || []).some(local => local.enabled !== false && local.stage === rule.stage && [...aspects(normalize(local))].some(aspect => mine.has(aspect)))) overriddenBy.push(vhost.id);
    }
    const notes = [];
    if (overriddenBy.length) notes.push(t("cacheRulesOverriddenIn").replace("{vhosts}", overriddenBy.join(", ")));
    if (skippedBy.length) notes.push(t("cacheRulesIgnoredIn").replace("{vhosts}", skippedBy.join(", ")));
    return notes;
  }
  let targets = null, targetsLoading = null;
  function loadTargets() {
    if (targets || targetsLoading || typeof authenticated === "undefined" || !authenticated) return targetsLoading;
    targetsLoading = api("/api/cache/rules/targets")
      .then(data => { targets = Array.isArray(data.targets) ? data.targets : []; document.dispatchEvent(new Event("rustproxy-cache-targets")); })
      .catch(() => { })
      .finally(() => { targetsLoading = null; });
    return targetsLoading;
  }
  function targetList() {
    return targets || (envelope?.config?.vhosts || []).map(vhost => ({ id: vhost.id, hosts: vhost.frontend?.hosts || [], docker: false }));
  }
  const targetTitle = target => target.docker ? `${target.hosts?.[0] || target.id} (Docker)` : target.id;
  let hits = {}, hitsRequest = null, hitsFetchedAt = 0;
  const HITS_REFRESH_MS = 15_000;
  function loadHits() {
    if (!authenticated) return Promise.resolve();
    if (hitsRequest) return hitsRequest;
    if (Date.now() - hitsFetchedAt < HITS_REFRESH_MS) return Promise.resolve();
    hitsRequest = api("/api/cache/rules/stats")
      .then(data => { hits = data.hits || {}; })
      .catch(() => { hits = {}; })
      .finally(() => { hitsFetchedAt = Date.now(); hitsRequest = null; });
    return hitsRequest;
  }
  function select(values, current, label) {
    const node = el("select"); for (const [value, text] of values) { const option = el("option", text); option.value = value; node.append(option); } node.value = current; if (label) node.setAttribute("aria-label", label); return node;
  }
  function textInput(value, placeholder = "", cls = "") { const node = el("input", undefined, cls); node.type = "text"; node.value = value ?? ""; node.placeholder = placeholder; node.spellcheck = false; return node; }
  function durationInput(seconds, onChange) {
    const wrap = el("span", undefined, "cache-rule-duration"), number = el("input"); number.type = "number"; number.min = 0; number.step = 1;
    let unit = "s"; for (const [name, size] of [...durationUnits].reverse()) if ((seconds || 0) >= size && (seconds || 0) % size === 0) { unit = name; break; }
    number.value = Math.round((seconds || 0) / Object.fromEntries(durationUnits)[unit]);
    const units = select(durationUnits.map(([name]) => [name, t(`cacheRuleUnit${name.toUpperCase()}`)]), unit, t("cacheRuleDurationUnit"));
    const emit = () => onChange(Math.max(0, Math.round(Number(number.value) || 0) * Object.fromEntries(durationUnits)[units.value]));
    number.addEventListener("input", emit); units.addEventListener("change", emit);
    wrap.append(number, units); return wrap;
  }
  function create(options = {}) {
    const scope = options.scope === "vhost" ? "vhost" : "global", vhostId = options.vhostId || "";
    let rules = (options.rules || []).map(normalize), open = new Set(), ignoreGlobal = !!options.ignoreGlobal;
    const root = el("div", undefined, `cache-rules cache-rules-${scope}`);
    const changed = () => { root.dispatchEvent(new Event("input", { bubbles: true })); options.onChange?.(); };
    const toolbar = el("div", undefined, "cache-rules-toolbar");
    if (scope === "vhost") {
      const helpLinks = el("div", undefined, "cache-rules-vhost-links");
      const docs = el("a", t("cacheRulesDocs"), "docs-link");
      docs.href = "/docs#doc=docs%2FCACHE.md&section=cache-rules-vcl-style";
      docs.target = "_blank";
      docs.rel = "noopener noreferrer";
      const guide = el("button", t("cacheGuideOpen"), "outline cache-guide-trigger");
      guide.type = "button";
      helpLinks.append(guide, docs);
      root.append(helpLinks);
    }
    const templates = el("select");
    const placeholder = el("option", t("cacheRulesTemplates")); placeholder.value = "";
    templates.append(placeholder);
    for (const group of TEMPLATE_GROUPS) {
      const visible = group.keys.filter(key => templateAvailable(key, scope));
      if (!visible.length) continue;
      const optgroup = document.createElement("optgroup");
      optgroup.label = t(`cacheRuleTplGroup${group.id[0].toUpperCase()}${group.id.slice(1)}`);
      for (const key of visible) {
        const option = el("option", templateName(key));
        option.value = key;
        option.title = templateHelp(key);
        optgroup.append(option);
      }
      templates.append(optgroup);
    }
    templates.setAttribute("aria-label", t("cacheRulesTemplates"));
    templates.classList.add("cache-rules-templates");
    const browseButton = el("button", t("cacheRuleCatalogBrowse"), "outline");
    browseButton.type = "button"; browseButton.setAttribute("aria-expanded", "false");
    const importButton = el("button", t("cacheRulesImportVcl"), "outline"); importButton.type = "button";
    const exportButton = el("button", t("cacheRulesExportVcl"), "outline"); exportButton.type = "button";
    const addButton = el("button", t("cacheRulesAdd"), "primary"); addButton.type = "button";
    toolbar.append(templates, browseButton, importButton, exportButton, addButton);
    const ignoreWrap = el("label", undefined, "check cache-rules-ignore"), ignoreBox = el("input", undefined, "switch"); ignoreBox.type = "checkbox"; ignoreBox.checked = ignoreGlobal; if (options.ignoreId !== "") ignoreBox.id = options.ignoreId || "vh-cache-ignore-global-rules";
    ignoreWrap.append(ignoreBox, el("span", t("cacheRulesIgnoreGlobal")));
    const notices = el("div", undefined, "cache-rules-notices");
    const catalog = el("section", undefined, "cache-rule-catalog"); catalog.hidden = true;
    const catalogHeading = el("h4", t("cacheRuleCatalogTitle"));
    const catalogNote = el("p", t("cacheRuleCatalogHelp"), "fine");
    const catalogSearch = el("input", undefined, "cache-rule-catalog-search");
    catalogSearch.type = "search";
    catalogSearch.placeholder = t("cacheRuleCatalogSearch");
    catalogSearch.setAttribute("aria-label", t("cacheRuleCatalogSearch"));
    const catalogGroups = el("div", undefined, "cache-rule-catalog-groups");
    catalog.append(catalogHeading, catalogNote, catalogSearch, catalogGroups);
    const list = el("div", undefined, "cache-rules-list");
    const empty = el("p", t(scope === "vhost" ? "cacheRulesEmptyVhost" : "cacheRulesEmpty"), "fine cache-rules-empty");
    const importBox = el("div", undefined, "cache-rules-import"); importBox.hidden = true;
    const importText = document.createElement("textarea"); importText.rows = 10; importText.spellcheck = false; importText.placeholder = "sub vcl_recv {\n    if (req.url ~ \"^/admin\") {\n        return (pass);\n    }\n}";
    const importRun = el("button", t("cacheRulesImportRun"), "primary"); importRun.type = "button";
    const importApply = el("button", t("cacheRulesImportApplyPartial"), "outline"); importApply.type = "button"; importApply.hidden = true;
    const importCancel = el("button", t("cancel"), "outline"); importCancel.type = "button";
    const importResult = el("div", undefined, "cache-rules-import-result");
    const importActions = el("div", undefined, "form-actions"); importActions.append(importRun, importApply, importCancel);
    let pendingImport = null, importGeneration = 0;
    const resetImportPreview = () => {
      importGeneration++;
      pendingImport = null;
      importApply.hidden = true;
      importResult.replaceChildren();
      importRun.disabled = false;
    };
    importText.addEventListener("input", resetImportPreview);
    importBox.append(el("p", t("cacheRulesImportHelp"), "fine"), importText, importActions, importResult);
    const exportBox = el("details", undefined, "cache-rules-export"); const exportSummary = el("summary", t("cacheRulesVclPreview")); const exportPre = el("pre", "", "metrics-example mono cache-rules-vcl");
    exportBox.append(exportSummary, exportPre);
    const tester = buildTester();
    root.append(toolbar);
    if (scope === "vhost") root.append(ignoreWrap);
    root.append(notices, catalog, importBox, list, empty, exportBox, tester.node);
    for (const isolated of [tester.node, importBox, catalog]) for (const type of ["input", "change"]) isolated.addEventListener(type, event => event.stopPropagation());
    root.addEventListener("keydown", event => { if (event.key === "Enter" && event.target.matches?.("input:not([type=checkbox])")) event.preventDefault(); });
    function taken() { return new Set(rules.map(rule => rule.id)); }
    function unit(index) {
      const group = rules[index]?.vcl_flow?.group;
      if (!group) return { start: index, length: 1, members: [rules[index]] };
      const start = rules.findIndex(rule => rule.vcl_flow?.group === group);
      const members = rules.filter(rule => rule.vcl_flow?.group === group);
      return { start, length: members.length, members };
    }
    function safelyEditFlow(action) {
      try { validateFlow(rules); action(); } catch (error) { render(); toast(error.message, true); }
    }
    function updateExport() {
      const hasFlow = rules.some(rule => rule.vcl_flow);
      exportButton.textContent = t(hasFlow ? "cacheRulesExportJson" : "cacheRulesExportVcl");
      exportSummary.textContent = t(hasFlow ? "cacheRulesJsonPreview" : "cacheRulesVclPreview");
      exportPre.textContent = hasFlow ? JSON.stringify(rules.map(rule => clean(rule, scope === "global")), null, 2) : exportVcl(rules);
    }
    if (scope === "global") {
      void loadTargets();
      document.addEventListener("rustproxy-cache-targets", () => { if (root.isConnected && open.size) render(); });
    }
    function renderNotices() {
      notices.replaceChildren();
      if (rules.some(rule => rule.vcl_flow)) notices.append(el("p", t("cacheRulesFlowHelp"), "fine cache-rules-notice"));
      if (scope !== "vhost") return;
      const globals = applicableGlobals(vhostId);
      if (ignoreGlobal) { if (globals.length) notices.append(el("p", t("cacheRulesGlobalSkipped").replace("{count}", globals.length), "fine cache-rules-notice")); return; }
      if (globals.length) notices.append(el("p", t("cacheRulesGlobalApply").replace("{count}", globals.length).replace("{names}", globals.slice(0, 6).map(rule => rule.name || rule.id).join(", ") + (globals.length > 6 ? "…" : "")), "fine"));
      for (const note of conflictsFor(rules, globals)) notices.append(el("p", note, "fine cache-rules-notice"));
    }
    function updateHitCounts() {
      for (const node of list.querySelectorAll(".cache-rule-hits")) {
        const count = hits[node.dataset.hitKey];
        node.textContent = count == null ? "" : t("cacheRulesHits").replace("{count}", fmt(count));
      }
    }
    function render() {
      list.replaceChildren(...rules.map((rule, index) => ruleCard(rule, index)));
      empty.hidden = rules.length > 0;
      addButton.disabled = rules.length >= MAX_RULES;
      updateExport();
      renderNotices();
    }
    function move(from, to) {
      if (from < 0 || from >= rules.length || to < 0 || to >= rules.length) return;
      safelyEditFlow(() => {
        const source = unit(from), target = unit(to);
        if (source.start === target.start) return;
        const destination = source.start < target.start ? target.start + target.length - source.length : target.start;
        const moved = rules.splice(source.start, source.length);
        rules.splice(destination, 0, ...moved); render(); changed();
      });
    }
    function ruleCard(rule, index) {
      const grouped = !!rule.vcl_flow, block = unit(index);
      const card = el("div", undefined, `cache-rule${rule.enabled ? "" : " is-disabled"}${open.has(rule.id) ? " is-open" : ""}`); card.draggable = true; card.dataset.index = index;
      card.addEventListener("dragstart", event => { event.dataTransfer.setData("text/plain", String(index)); card.classList.add("is-dragging"); });
      card.addEventListener("dragend", () => card.classList.remove("is-dragging"));
      card.addEventListener("dragover", event => { event.preventDefault(); card.classList.add("is-drop"); });
      card.addEventListener("dragleave", () => card.classList.remove("is-drop"));
      card.addEventListener("drop", event => { event.preventDefault(); card.classList.remove("is-drop"); const from = Number(event.dataTransfer.getData("text/plain")); if (Number.isInteger(from) && from !== index) move(from, index); });
      const head = el("div", undefined, "cache-rule-head");
      const grip = el("span", "⠿", "cache-rule-grip"); grip.title = t(grouped ? "cacheRulesFlowMove" : "cacheRulesDrag");
      const toggle = el("input", undefined, "switch"); toggle.type = "checkbox"; toggle.checked = rule.enabled; toggle.setAttribute("aria-label", t("enabled"));
      toggle.addEventListener("change", () => safelyEditFlow(() => { for (const item of block.members) item.enabled = toggle.checked; render(); changed(); }));
      const title = el("button", undefined, "cache-rule-title"); title.type = "button"; title.dataset.uiIconName = "none";
      title.append(el("b", rule.name || rule.id), el("span", t(STAGE_KEYS[rule.stage]), "pill cache-rule-stage"), el("span", flowMarker(rule) ? t("cacheRuleFlowBranch") : summary(rule), "fine cache-rule-summary"));
      title.addEventListener("click", () => { if (open.has(rule.id)) open.delete(rule.id); else open.add(rule.id); render(); });
      const hitKey = scope === "vhost" ? `vhost:${vhostId}:${rule.id}` : `global:${rule.id}`;
      const hitCount = el("span", hits[hitKey] != null ? t("cacheRulesHits").replace("{count}", fmt(hits[hitKey])) : "", "fine cache-rule-hits");
      hitCount.dataset.hitKey = hitKey;
      const actions = el("span", undefined, "cache-rule-actions");
      const up = el("button", "↑", "quiet"); up.type = "button"; up.disabled = block.start === 0; up.setAttribute("aria-label", t("cacheRulesMoveUp")); up.addEventListener("click", () => move(index, block.start - 1));
      const down = el("button", "↓", "quiet"); down.type = "button"; down.disabled = block.start + block.length === rules.length; down.setAttribute("aria-label", t("cacheRulesMoveDown")); down.addEventListener("click", () => move(index, block.start + block.length));
      const copy = el("button", t(grouped ? "cacheRulesFlowDuplicate" : "cacheRulesDuplicate"), "quiet"); copy.type = "button"; copy.disabled = rules.length + block.length > MAX_RULES;
      copy.addEventListener("click", () => safelyEditFlow(() => {
        if (rules.length + block.length > MAX_RULES) { toast(t("cacheRulesLimit"), true); return; }
        const ids = taken(), group = grouped ? newFlowGroup(new Set(rules.map(item => item.vcl_flow?.group).filter(Boolean))) : null;
        const copies = block.members.map(item => {
          const clone = normalize(item); clone.id = slug(`${item.id}-copy`, ids); ids.add(clone.id);
          clone.name = `${item.name || item.id} (${t("cacheRulesCopySuffix")})`;
          if (group) clone.vcl_flow.group = group;
          return clone;
        });
        rules.splice(block.start + block.length, 0, ...copies); open.add(copies[0].id); render(); changed();
      }));
      const remove = el("button", t(grouped ? "cacheRulesFlowRemove" : "remove"), "quiet danger"); remove.type = "button";
      remove.addEventListener("click", () => safelyEditFlow(() => { rules.splice(block.start, block.length); for (const item of block.members) open.delete(item.id); render(); changed(); }));
      actions.append(up, down, copy, remove);
      head.append(grip, toggle, title, hitCount, actions);
      card.append(head);
      if (grouped) card.append(el("p", t("cacheRuleFlowPart").replace("{index}", rule.vcl_flow.index + 1).replace("{count}", rule.vcl_flow.count), "fine cache-rules-notice cache-rule-note"));
      if (scope === "global") for (const note of globalOverrideNotes(rule)) card.append(el("p", note, "fine cache-rules-notice cache-rule-note"));
      if (cookieOnlyPass(rule)) {
        const note = el("p", t("cacheRuleCookieGuardHint"), "fine cache-rules-notice cache-rule-note");
        const convert = el("button", t("cacheRuleCookieGuardConvert"), "outline"); convert.type = "button";
        convert.addEventListener("click", () => { rule.actions = rule.actions.map(a => a.type === "pass" ? { type: "cookie_pass" } : a); render(); changed(); toast(t("cacheRuleCookieGuardConverted")); });
        note.append(" ", convert);
        card.append(note);
      }
      if (open.has(rule.id)) card.append(ruleEditor(rule));
      return card;
    }
    function ruleEditor(rule) {
      const body = el("div", undefined, "cache-rule-body");
      const grouped = !!rule.vcl_flow, marker = flowMarker(rule);
      const grid = el("div", undefined, "cache-rule-grid");
      const name = textInput(rule.name, t("cacheRuleNamePlaceholder")); name.maxLength = 96;
      name.addEventListener("input", () => { rule.name = name.value; changed(); syncPreview(); });
      const id = textInput(rule.id, "", "mono"); id.maxLength = 64; id.pattern = "[A-Za-z0-9_\\-]{1,64}";
      id.addEventListener("change", () => { const value = id.value.trim(); if (!/^[A-Za-z0-9_-]{1,64}$/.test(value) || (value !== rule.id && taken().has(value))) { id.value = rule.id; toast(t("cacheRuleIdInvalid"), true); return; } open.delete(rule.id); rule.id = value; open.add(value); changed(); });
      const stage = select(STAGES.map(value => [value, t(STAGE_KEYS[value])]), rule.stage, t("cacheRuleStage"));
      stage.disabled = grouped;
      stage.addEventListener("change", () => { if (grouped) { stage.value = rule.stage; toast(t("cacheRulesFlowStructureLocked"), true); return; } rule.stage = stage.value; if (rule.stage !== "request") rule.hash_stage = false; rule.actions = rule.actions.filter(a => ACTIONS[rule.stage].includes(a.type)); if (!rule.actions.length && !rule.stop) rule.actions = [{ type: ACTIONS[rule.stage][0] }]; rule.conditions = rule.conditions.filter(c => FIELDS[c.field].stages.includes(rule.stage)); render(); changed(); });
      const match = select([["all", t("cacheRuleMatchAll")], ["any", t("cacheRuleMatchAny")]], rule.match, t("cacheRuleMatch"));
      match.disabled = grouped;
      match.addEventListener("change", () => { if (grouped) { match.value = rule.match; toast(t("cacheRulesFlowStructureLocked"), true); return; } rule.match = match.value; changed(); syncPreview(); });
      const stop = el("input", undefined, "switch"); stop.type = "checkbox"; stop.checked = rule.stop; stop.disabled = grouped; stop.addEventListener("change", () => { if (grouped) { stop.checked = rule.stop; toast(t("cacheRulesFlowStructureLocked"), true); return; } rule.stop = stop.checked; changed(); });
      const labeled = (key, control, help) => { const label = el("label", undefined, "cache-rule-field"); label.append(el("span", t(key)), control); if (help) label.append(el("small", t(help), "fine")); return label; };
      const stopLabel = el("label", undefined, "check cache-rule-stop"); stopLabel.append(stop, el("span", t("cacheRuleStop")));
      grid.append(labeled("cacheRuleName", name), labeled("cacheRuleId", id), labeled("cacheRuleStage", stage, `cacheRuleStageHelp${rule.stage[0].toUpperCase()}${rule.stage.slice(1)}`), labeled("cacheRuleMatch", match), stopLabel);
      body.append(grid);
      if (scope === "global") {
        const vhostItems = targetList().map(target => ({ id: target.id, title: targetTitle(target), detail: target.docker ? target.id : (target.hosts || []).slice(0, 3).join(", "), search: (target.hosts || []).join(" "), badge: target.docker ? "Docker" : "", badgeClass: "is-allow" }));
        const picker = window.rustProxyChoicePicker.create({ className: "cache-rule-vhosts", selected: rule.vhosts, items: vhostItems, limit: 64, labels: { choose: "cacheRuleVhostsAll", selected: "cacheRuleVhostsSelected", none: "cacheRuleVhostsNone", empty: "cacheRuleVhostsEmpty" } });
        picker.addEventListener("choicechange", event => {
          if (grouped) safelyEditFlow(() => { for (const item of unit(rules.indexOf(rule)).members) item.vhosts = [...(event.detail || [])]; render(); changed(); });
          else { rule.vhosts = event.detail || []; updateExport(); }
        });
        picker.addEventListener("change", () => { if (!grouped) changed(); });
        const field = el("div", undefined, "cache-rule-field cache-rule-vhosts-field"); field.append(el("span", t("cacheRuleVhosts")), picker, el("small", t("cacheRuleVhostsHelp"), "fine"));
        body.append(field);
      }
      const conditions = el("div", undefined, "cache-rule-section");
      conditions.append(el("h4", t("cacheRuleConditions")));
      const conditionRows = el("div", undefined, "cache-rule-rows");
      if (grouped) {
        conditionRows.append(el("p", t("cacheRulesFlowStructureLocked"), "fine"), el("pre", JSON.stringify(rule.vcl_flow, null, 2), "metrics-example mono cache-rule-flow"));
      } else {
        rule.conditions.forEach((condition, index) => conditionRows.append(conditionRow(rule, condition, index)));
        if (!rule.conditions.length) conditionRows.append(el("p", t("cacheRuleNoConditions"), "fine"));
      }
      const addCondition = el("button", t("cacheRuleAddCondition"), "outline"); addCondition.type = "button";
      addCondition.disabled = grouped || rule.conditions.length >= 16;
      addCondition.addEventListener("click", () => { if (grouped) return; rule.conditions.push({ field: "path", operator: "prefix", values: [] }); render(); changed(); });
      conditions.append(conditionRows, addCondition);
      const actionsSection = el("div", undefined, "cache-rule-section");
      actionsSection.append(el("h4", t("cacheRuleActions")));
      const actionRows = el("div", undefined, "cache-rule-rows");
      rule.actions.forEach((action, index) => actionRows.append(actionRow(rule, action, index)));
      const addAction = el("button", t("cacheRuleAddAction"), "outline"); addAction.type = "button";
      addAction.disabled = marker || rule.actions.length >= 16;
      addAction.addEventListener("click", () => { if (marker) return; const used = new Set(rule.actions.map(a => a.type)); rule.actions.push({ type: ACTIONS[rule.stage].find(type => !used.has(type)) || ACTIONS[rule.stage][0] }); render(); changed(); });
      if (marker) actionRows.append(el("p", t("cacheRuleFlowBranch"), "fine"));
      actionsSection.append(actionRows, addAction);
      const preview = el("pre", "", "metrics-example mono cache-rule-vcl");
      const syncPreview = () => { preview.textContent = grouped ? JSON.stringify(clean(rule, scope === "global"), null, 2) : ruleVcl(rule); updateExport(); };
      body.addEventListener("input", syncPreview); body.addEventListener("change", syncPreview);
      const previewWrap = el("div", undefined, "cache-rule-section"); previewWrap.append(el("h4", t(grouped ? "cacheRulesJsonPreview" : "cacheRuleVcl")), preview);
      body.append(conditions, actionsSection, previewWrap);
      syncPreview();
      return body;
    }
    function conditionRow(rule, condition, index) {
      const row = el("div", undefined, "cache-rule-row");
      const fields = Object.keys(FIELDS).filter(field => FIELDS[field].stages.includes(rule.stage));
      const field = select(fields.map(value => [value, fieldLabel(value)]), condition.field, t("cacheRuleField"));
      const name = textInput(condition.name, t("cacheRuleNamePlaceholderField"), "cache-rule-name"); name.hidden = !FIELDS[condition.field].name;
      const ops = FIELDS[condition.field].ops;
      if (!ops.includes(condition.operator)) condition.operator = ops[0];
      const operator = select(ops.map(value => [value, opLabel(value)]), condition.operator, t("cacheRuleOperator"));
      const values = textInput((condition.values || []).join(", "), t(`cacheRuleValuesPlaceholder${condition.field === "status" ? "Status" : condition.field === "client_ip" ? "Cidr" : condition.field === "extension" ? "Extension" : condition.field === "method" ? "Method" : ""}`), "cache-rule-values");
      values.hidden = condition.operator === "exists";
      const negateLabel = el("label", undefined, "check cache-rule-negate"), negate = el("input"); negate.type = "checkbox"; negate.checked = !!condition.negate; negateLabel.append(negate, el("span", t("cacheRuleNegate")));
      const remove = el("button", "×", "quiet"); remove.type = "button"; remove.setAttribute("aria-label", t("remove"));
      field.addEventListener("change", () => { condition.field = field.value; condition.operator = FIELDS[field.value].ops[0]; if (!FIELDS[field.value].name) delete condition.name; render(); changed(); });
      name.addEventListener("input", () => { condition.name = name.value.trim(); changed(); });
      operator.addEventListener("change", () => { condition.operator = operator.value; if (operator.value === "exists") condition.values = []; render(); changed(); });
      values.addEventListener("input", () => { condition.values = operator.value === "regex" ? [values.value.trim()].filter(Boolean) : splitList(values.value); changed(); });
      negate.addEventListener("change", () => { condition.negate = negate.checked; changed(); });
      remove.addEventListener("click", () => { rule.conditions.splice(index, 1); render(); changed(); });
      row.append(field, name, operator, values, negateLabel, remove);
      return row;
    }
    function actionRow(rule, action, index) {
      const row = el("div", undefined, "cache-rule-row");
      const type = select(ACTIONS[rule.stage].map(value => [value, actionLabel(value)]), action.type, t("cacheRuleAction"));
      const params = el("span", undefined, "cache-rule-params");
      const remove = el("button", "×", "quiet"); remove.type = "button"; remove.setAttribute("aria-label", t("remove")); remove.disabled = rule.actions.length <= 1 && !rule.stop;
      type.addEventListener("change", () => { rule.actions[index] = { type: type.value }; render(); changed(); });
      remove.addEventListener("click", () => { rule.actions.splice(index, 1); render(); changed(); });
      const listInput = (key, placeholder) => { const node = textInput((action[key] || []).join(", "), placeholder); node.addEventListener("input", () => { action[key] = splitList(node.value); changed(); }); return node; };
      const nameInput = placeholder => { const node = textInput(action.name, placeholder); node.addEventListener("input", () => { action.name = node.value.trim(); changed(); }); return node; };
      switch (action.type) {
        case "strip_cookies": params.append(listInput("keep", t("cacheRuleKeepCookies"))); break;
        case "remove_named_cookies": params.append(listInput("names", t("cacheRuleRemoveNamedCookies"))); break;
        case "strip_query": {
          const keepOnly = el("label", undefined, "check"), box = el("input", undefined, "switch"); box.type = "checkbox"; box.checked = !!action.keep_only; keepOnly.append(box, el("span", t("cacheRuleKeepOnly")));
          box.addEventListener("change", () => { action.keep_only = box.checked; changed(); });
          params.append(listInput("params", t("cacheRuleQueryParams")), keepOnly); break;
        }
        case "store_compression": {
          if (!action.encoding) action.encoding = "gzip";
          const encoding = select([["gzip", t("cacheStoreEncodingGzip")], ["br", t("cacheStoreEncodingBr")], ["zstd", t("cacheStoreEncodingZstd")], ["identity", t("cacheStoreEncodingIdentity")], ["off", t("cacheStoreEncodingOff")]], action.encoding, t("cacheStoreCompression"));
          encoding.addEventListener("change", () => { action.encoding = encoding.value; changed(); });
          params.append(encoding); break;
        }
        case "hash_header": params.append(nameInput("Accept-Language")); break;
        case "hash_cookie": params.append(nameInput("lang")); break;
        case "ttl": case "grace": params.append(durationInput(action.seconds ?? (action.type === "ttl" ? 3600 : 60), seconds => { action.seconds = seconds; changed(); })); if (action.seconds == null) action.seconds = action.type === "ttl" ? 3600 : 60; break;
        case "set_backend_header": case "set_request_header": { const value = textInput(action.value, t("cacheRuleHeaderValue")); value.addEventListener("input", () => { action.value = value.value; changed(); }); params.append(nameInput(action.type === "set_request_header" ? "X-Device" : "Cache-Control"), value); break; }
        case "remove_backend_header": case "remove_request_header": params.append(nameInput(action.type === "remove_request_header" ? "X-Tracking" : "Cache-Control")); break;
        case "set_header": { const value = textInput(action.value, t("cacheRuleHeaderValue")); value.addEventListener("input", () => { action.value = value.value; changed(); }); params.append(nameInput("X-Cache-Rule"), value); break; }
        case "default_header": { const value = textInput(action.value, t("cacheRuleHeaderValue")); value.addEventListener("input", () => { action.value = value.value; changed(); }); params.append(nameInput("Cache-Control"), value); break; }
        case "remove_header": params.append(nameInput("X-Powered-By")); break;
        default: params.append(el("small", t(`cacheRuleActionHelp${action.type.split("_").map(p => p[0].toUpperCase() + p.slice(1)).join("")}`), "fine"));
      }
      row.append(type, params, remove);
      return row;
    }
    function buildTester() {
      const node = el("details", undefined, "cache-rules-tester");
      node.append(el("summary", t("cacheRulesTester")));
      const bodyWrap = el("div", undefined, "cache-rules-tester-body");
      const sections = el("div", undefined, "cache-rules-tester-sections");
      const requestPane = el("section", undefined, "cache-rules-tester-pane");
      requestPane.append(el("h4", t("cacheRulesTesterRequestTitle"), "cache-rules-tester-heading"));
      const requestGrid = el("div", undefined, "cache-rules-tester-grid cache-rules-tester-request-grid");
      const method = select(["GET", "HEAD", "POST"].map(value => [value, value]), "GET", t("cacheRuleFieldMethod"));
      const url = textInput("", scope === "vhost" ? "/produkt?id=7&utm_source=fb" : "https://shop.example.com/produkt?id=7&utm_source=fb", "mono");
      const vhostSelect = select([["", t("cacheRulesTesterNoVhost")], ...targetList().map(target => [target.id, targetTitle(target)])], vhostId, t("cacheRulesTesterVhost"));
      if (scope === "global") document.addEventListener("rustproxy-cache-targets", () => {
        if (!root.isConnected) return;
        const current = vhostSelect.value;
        vhostSelect.replaceChildren(...[["", t("cacheRulesTesterNoVhost")], ...targetList().map(target => [target.id, targetTitle(target)])].map(([value, text]) => { const option = el("option", text); option.value = value; return option; }));
        vhostSelect.value = [...vhostSelect.options].some(option => option.value === current) ? current : "";
      });
      const headers = document.createElement("textarea"); headers.rows = 2; headers.placeholder = "Cookie: lang=pl; sid=1\nAccept-Language: pl"; headers.spellcheck = false;
      const clientIp = textInput("", "203.0.113.10", "mono");
      const status = el("input"); status.type = "number"; status.min = 100; status.max = 599; status.value = 200;
      const responseHeaders = document.createElement("textarea"); responseHeaders.rows = 2; responseHeaders.placeholder = "Cache-Control: public, max-age=60\nContent-Type: text/html"; responseHeaders.spellcheck = false;
      const run = el("button", t("cacheRulesTesterRun"), "primary"); run.type = "button";
      const result = el("div", undefined, "cache-rules-tester-result"); result.setAttribute("aria-live", "polite");
      const field = (key, control, cls) => { const label = el("label", undefined, `cache-rule-field ${cls}`); label.append(el("span", t(key)), control); return label; };
      requestGrid.append(field("cacheRuleFieldMethod", method, "is-method"), field("cacheRulesTesterUrl", url, "is-url"));
      if (scope === "global") requestGrid.append(field("cacheRulesTesterVhost", vhostSelect, "is-vhost"));
      requestGrid.append(field("cacheRuleFieldClientIp", clientIp, "is-ip"), field("cacheRulesTesterHeaders", headers, "is-headers"));
      requestPane.append(requestGrid);
      const responsePane = el("section", undefined, "cache-rules-tester-pane");
      responsePane.append(el("h4", t("cacheRulesTesterResponseTitle"), "cache-rules-tester-heading"));
      const responseGrid = el("div", undefined, "cache-rules-tester-grid cache-rules-tester-response-grid");
      responseGrid.append(field("cacheRuleFieldStatus", status, "is-status"), field("cacheRulesTesterResponseHeaders", responseHeaders, "is-response-headers"));
      responsePane.append(responseGrid);
      sections.append(requestPane, responsePane);
      const pairs = text => String(text || "").split(/\r?\n/).map(line => line.trim()).filter(Boolean).map(line => { const at = line.indexOf(":"); return at > 0 ? [line.slice(0, at).trim(), line.slice(at + 1).trim()] : [line, ""]; });
      run.addEventListener("click", async () => {
        run.disabled = true; result.replaceChildren(el("p", t("cacheRulesTesterRunning"), "fine"));
        try {
          const requestHeaders = pairs(headers.value);
          if (scope === "vhost" && url.value.trim().startsWith("/") && !requestHeaders.some(([name]) => name.toLowerCase() === "host")) {
            const host = String(typeof options.testHost === "function" ? options.testHost() || "" : "").trim();
            if (host && !host.startsWith("*.")) requestHeaders.push(["Host", host]);
          }
          const payload = { request: { method: method.value, url: url.value.trim(), headers: requestHeaders, client_ip: clientIp.value.trim() || null }, response: { status: Number(status.value) || 200, headers: pairs(responseHeaders.value) } };
          if (scope === "global") { payload.global_rules = read(); payload.vhost_id = vhostSelect.value || null; }
          else { payload.vhost_id = vhostId || null; payload.vhost_rules = read(); payload.ignore_global_rules = ignoreGlobal; }
          renderResult(await api("/api/cache/rules/test", { method: "POST", body: JSON.stringify(payload) }));
        } catch (error) { result.replaceChildren(el("p", error.message, "fine is-error")); }
        finally { run.disabled = false; }
      });
      function renderResult(data) {
        const items = [];
        const line = (label, value, cls = "") => { const row = el("div", undefined, `cache-rules-result-line ${cls}`.trim()); row.append(el("span", label, "fine"), el("strong", value)); items.push(row); };
        const names = matched => (matched || []).map(item => `${item.name || item.id} (${item.origin === "vhost" ? t("cacheRulesOriginVhost") : t("cacheRulesOriginGlobal")})`).join(", ") || "-";
        const request = data.request || {};
        line(t("cacheRulesResultDecision"), request.cacheable ? (data.response?.stored ? t("cacheRulesResultHit").replace("{ttl}", fmtDuration(data.response.ttl)).replace("{grace}", fmtDuration(data.response.grace)) : t("cacheRulesResultNotStored").replace("{reason}", data.response?.reason || "-")) : t("cacheRulesResultPass").replace("{reason}", request.reason || "-"), request.cacheable && data.response?.stored ? "is-ok" : "is-warn");
        line(t("cacheRulesResultRequest"), names(request.matched));
        if (request.reason_class) line(t("cacheRulesResultReasonClass"), t(`cacheReasonClass_${request.reason_class}`));
        if (request.static_cookie_relaxed) line(t("cacheRulesResultStaticCookie"), t("cacheRulesResultStaticCookieRelaxed"), "is-ok");
        else if (request.shared_static_check) line(t("cacheRulesResultStaticCookie"), t("cacheRulesResultStaticCookieChecked"));
        if (request.header_edits?.length) line(t("cacheRulesResultRequestHeaders"), request.header_edits.map(edit => edit.type === "set" ? `${edit.name}: ${edit.value}` : `−${edit.name}`).join(", "));
        line(t("cacheRulesResultKey"), `${data.host || "-"}${request.target || ""}${request.variant?.length ? ` + ${request.variant.join(", ")}` : ""}`);
        if (request.cookie != null) line(t("cacheRulesResultCookie"), request.cookie || "-");
        if (data.response) line(t("cacheRulesResultResponse"), names(data.response.matched));
        if (data.deliver) line(t("cacheRulesResultDeliver"), [...(data.deliver.set || []).map(([k, v]) => `${k}: ${v}`), ...(data.deliver.remove || []).map(k => `−${k}`)].join(", ") || "-");
        for (const item of [...(request.overridden || []), ...(data.response?.overridden || [])]) line(t("cacheRulesResultOverridden"), t("cacheRulesResultOverriddenText").replace("{winner}", item.winner).replace("{ignored}", item.ignored).replace("{aspect}", t(`cacheRuleAspect${item.aspect[0].toUpperCase()}${item.aspect.slice(1)}`)), "is-warn");
        result.replaceChildren(...items);
      }
      const footer = el("div", undefined, "cache-rules-tester-footer");
      footer.append(el("p", t(scope === "global" ? "cacheRulesTesterHelpGlobal" : "cacheRulesTesterHelpVhost"), "fine"), run);
      bodyWrap.append(sections, footer, result);
      node.append(bodyWrap);
      return { node };
    }
    function addRules(items, templateKey = "") {
      if (rules.length + items.length > MAX_RULES) { toast(t("cacheRulesLimit"), true); return 0; }
      const ids = taken(), groups = new Set(rules.map(rule => rule.vcl_flow?.group).filter(Boolean)), remappedGroups = new Map();
      const addedRules = items.map(item => {
        const rule = normalize({ ...item, id: slug(item.id || item.name, ids), vhosts: scope === "global" ? item.vhosts || [] : [] });
        ids.add(rule.id);
        if (rule.vcl_flow) {
          const original = rule.vcl_flow.group;
          if (!remappedGroups.has(original)) {
            const group = groups.has(original) ? newFlowGroup(groups) : original;
            remappedGroups.set(original, group); groups.add(group);
          }
          rule.vcl_flow.group = remappedGroups.get(original);
        }
        return rule;
      });
      const cdnIndex = templateKey === "publiccookies" ? rules.findIndex(rule =>
        /^CDN:/.test(rule.name || "") && rule.conditions.some(c => c.field === "header" && String(c.name || "").toLowerCase() === "cookie") &&
        rule.actions.some(a => a.type === "strip_cookies" || a.type === "pass" || a.type === "cookie_pass")) : -1;
      // Cookie cleanup only helps above the first rule that decides on the Cookie header.
      const guardIndex = templateKey === "analytics" ? rules.findIndex(rule => rule.stage === "request" &&
        rule.conditions.some(c => c.field === "cookie" || c.field === "header" && String(c.name || "").toLowerCase() === "cookie") &&
        rule.actions.some(a => ["strip_cookies", "pass", "cookie_pass", "lookup"].includes(a.type))) : cdnIndex;
      const candidate = [...rules];
      candidate.splice(guardIndex >= 0 ? unit(guardIndex).start : candidate.length, 0, ...addedRules);
      validateFlow(candidate);
      rules = candidate;
      if (addedRules.length) open.add(addedRules[0].id);
      render();
      if (addedRules.length) changed();
      return addedRules.length;
    }
    function addTemplate(key) {
      const make = TEMPLATES[key];
      if (!make || !templateAvailable(key, scope)) return;
      const items = make();
      let added;
      try { added = addRules(items, key); } catch (error) { toast(error.message, true); return; }
      if (!added) return;
      const needsReview = items.some(item => item.enabled === false);
      toast(t(needsReview ? "cacheRuleCatalogAddedDisabled" : "cacheRulesTemplateAdded").replace("{count}", added));
    }
    function renderCatalog() {
      catalogGroups.replaceChildren();
      const query = catalogSearch.value.trim().toLocaleLowerCase();
      let shown = 0;
      for (const group of TEMPLATE_GROUPS) {
        const matches = group.keys.filter(key => templateAvailable(key, scope) &&
          (!query || `${templateName(key)} ${templateHelp(key)} ${t(`cacheRuleTplGroup${group.id[0].toUpperCase()}${group.id.slice(1)}`)}`.toLocaleLowerCase().includes(query)));
        if (!matches.length) continue;
        const section = el("section", undefined, "cache-rule-catalog-group");
        section.append(el("h5", t(`cacheRuleTplGroup${group.id[0].toUpperCase()}${group.id.slice(1)}`)));
        for (const key of matches) {
          const card = el("div", undefined, "cache-rule-catalog-card");
          const copy = el("div", undefined, "cache-rule-catalog-card-copy");
          const heading = el("strong", templateName(key));
          const description = el("p", templateHelp(key), "fine");
          copy.append(heading, description);
          if (TEMPLATES[key]().some(rule => rule.enabled === false))
            copy.append(el("span", t("cacheRuleCatalogReview"), "cache-rule-catalog-review"));
          const add = el("button", t("cacheRuleCatalogAdd"), "outline");
          add.type = "button";
          add.setAttribute("aria-label", `${t("cacheRuleCatalogAdd")}: ${templateName(key)}`);
          add.addEventListener("click", () => addTemplate(key));
          card.append(copy, add); section.append(card); shown++;
        }
        catalogGroups.append(section);
      }
      if (!shown) catalogGroups.append(el("p", t("cacheRuleCatalogEmpty"), "fine"));
    }
    browseButton.addEventListener("click", () => {
      catalog.hidden = !catalog.hidden;
      browseButton.setAttribute("aria-expanded", String(!catalog.hidden));
      if (!catalog.hidden) { renderCatalog(); catalogSearch.focus(); }
    });
    catalogSearch.addEventListener("input", renderCatalog);
    templates.addEventListener("change", () => { const key = templates.value; templates.value = ""; addTemplate(key); });
    addButton.addEventListener("click", () => { const rule = blankRule(taken()); rules.push(rule); open.add(rule.id); render(); changed(); list.lastElementChild?.scrollIntoView?.({ block: "nearest", behavior: "smooth" }); });
    importButton.addEventListener("click", () => { importBox.hidden = !importBox.hidden; if (importBox.hidden) resetImportPreview(); else importText.focus(); });
    importCancel.addEventListener("click", () => { importBox.hidden = true; resetImportPreview(); });
    importRun.addEventListener("click", async () => {
      resetImportPreview();
      const generation = importGeneration;
      importRun.disabled = true;
      const source = importText.value;
      try {
        const data = await api("/api/cache/rules/import-vcl", { method: "POST", body: JSON.stringify({ vcl: source }) });
        if (generation !== importGeneration || importText.value !== source || importBox.hidden) return;
        if (data.warnings?.length) {
          const list = el("ul", undefined, "cache-rules-warnings");
          for (const warning of data.warnings) list.append(el("li", warning));
          importResult.append(el("p", t("cacheRulesImportWarnings"), "fine is-warn"), list);
          if (data.rules?.length) {
            pendingImport = data.rules;
            importApply.hidden = false;
            importResult.append(el("p", t("cacheRulesImportPending").replace("{count}", data.rules.length), "fine"));
          } else {
            importResult.append(el("p", t("cacheRulesImportNoActions"), "fine"));
          }
          return;
        }
        const added = addRules(data.rules || []);
        importResult.append(el("p", added ? t("cacheRulesImportDone").replace("{count}", added) : t("cacheRulesImportNoActions"), "fine is-ok"));
      } catch (error) {
        if (generation === importGeneration && !importBox.hidden)
          importResult.append(el("p", error.message, "fine is-error"));
      } finally {
        if (generation === importGeneration) importRun.disabled = false;
      }
    });
    importApply.addEventListener("click", () => {
      if (!pendingImport) return;
      try {
        const added = addRules(pendingImport);
        if (!added) return;
        resetImportPreview();
        importResult.append(el("p", t("cacheRulesImportDone").replace("{count}", added), "fine is-ok"));
      } catch (error) { importResult.append(el("p", error.message, "fine is-error")); }
    });
    exportButton.addEventListener("click", async () => { exportBox.open = true; exportBox.scrollIntoView?.({ block: "nearest", behavior: "smooth" }); try { await navigator.clipboard.writeText(exportPre.textContent); toast(t("copied")); } catch { } });
    ignoreBox.addEventListener("change", () => { ignoreGlobal = ignoreBox.checked; renderNotices(); changed(); });
    function read() {
      validateFlow(rules);
      for (const rule of rules) {
        if (!rule.actions.length && !rule.stop && !flowMarker(rule)) throw new Error(t("cacheRuleNeedsAction").replace("{rule}", rule.name || rule.id));
        for (const c of rule.conditions) {
          if (FIELDS[c.field].name && !c.name) throw new Error(t("cacheRuleNeedsName").replace("{rule}", rule.name || rule.id));
          if (c.operator !== "exists" && !(c.values || []).length) throw new Error(t("cacheRuleNeedsValue").replace("{rule}", rule.name || rule.id));
        }
        for (const a of rule.actions) if (["hash_header", "hash_cookie", "set_request_header", "remove_request_header", "set_backend_header", "remove_backend_header", "set_header", "default_header", "remove_header"].includes(a.type) && !a.name) throw new Error(t("cacheRuleNeedsName").replace("{rule}", rule.name || rule.id));
      }
      return rules.map(rule => clean(rule, scope === "global"));
    }
    function refreshHits() {
      if (!rules.length) return Promise.resolve();
      return loadHits().then(updateHitCounts);
    }
    render();
    if (options.autoLoadHits !== false) void refreshHits();
    return { node: root, read, ignoreGlobal: () => ignoreGlobal, set(next) { rules = (next || []).map(normalize); open = new Set(); render(); }, refreshHits };
  }
  return { create, exportVcl, TEMPLATES, TEMPLATE_GROUPS };
})();
