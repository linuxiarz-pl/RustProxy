// Pictograms of a cache rule and the traffic flow window. Decisions come from /api/cache/rules/test.
window.rustProxyCacheRuleFlow = (() => {
  const STEPS = ["request", "cache", "backend", "response", "deliver"];
  const STEP_KEYS = { client: "cacheTraceClient", request: "cacheTraceRequest", cache: "cacheTraceCache", backend: "cacheTraceBackend", response: "cacheTraceResponse", deliver: "cacheTraceDeliver" };
  const STEP_ICONS = { client: "users", request: "filter", cache: "database", backend: "network", response: "sliders", deliver: "transfer" };
  const BYPASS = ["pass", "cookie_pass"], NO_STORE = ["no_store"];
  const FORWARDED = ["strip_cookies", "remove_named_cookies", "strip_query", "set_request_header", "remove_request_header"];
  const CACHED = ["lookup", "hash_header", "hash_cookie", "strip_query", "ttl", "grace", "allow_store", "ignore_cache_control", "strip_set_cookie", "store_compression"];
  // The interface icon setting removes every .ui-icon; these pictograms carry meaning and stay.
  function icon(name) { const svg = uiIconSvg(name); svg.classList.replace("ui-icon", "cache-trace-icon"); return svg; }

  function effects(rule, actionLabel) {
    const types = rule.actions.map(action => action.type), has = list => types.filter(type => list.includes(type));
    const label = list => list.map(actionLabel).join(", ");
    const bypass = has([...BYPASS, ...NO_STORE]), cached = has(CACHED), forwarded = has(FORWARDED);
    const own = label(types) || t(rule.stop ? "cacheRuleStop" : "cacheRuleFlowBranch");
    const map = { [rule.stage]: { tone: "is-on", text: own } };
    if (bypass.length) map.cache = { tone: "is-bypass", icon: "ban", text: label(bypass) };
    else if (cached.length) map.cache = { tone: "is-cached", text: label(cached) };
    if (forwarded.length) map.backend = { tone: "is-on", text: label(forwarded) };
    return map;
  }
  function strip(rule, actionLabel, onOpen) {
    const map = effects(rule, actionLabel), button = el("button", undefined, "cache-trace-strip");
    button.type = "button"; button.dataset.uiIconName = "none"; button.title = t("cacheTraceOpen");
    const spoken = [];
    for (const step of STEPS) {
      const effect = map[step], node = el("span", undefined, `cache-trace-step ${effect?.tone || ""}`.trim());
      node.append(icon(effect?.icon || STEP_ICONS[step]));
      if (effect) { node.title = `${t(STEP_KEYS[step])}: ${effect.text}`; spoken.push(node.title); }
      button.append(node);
    }
    button.setAttribute("aria-label", `${t("cacheTraceOpen")}. ${rule.name || rule.id}. ${spoken.join("; ")}`);
    button.addEventListener("click", onOpen);
    return button;
  }

  // One text that a simple pattern accepts, or null when the pattern needs more than this reader knows.
  function patternExample(source) {
    let at = 0;
    const text = String(source).replace(/^\(\?i\)/, "");
    const escaped = char => ({ d: "1", w: "a", s: " ", t: "\t", b: "", A: "", z: "" })[char] ?? (/[a-z0-9]/i.test(char) ? null : char);
    function set() {
      const start = at++, negated = text[at] === "^"; if (negated) at++;
      let first = null;
      while (at < text.length && (text[at] !== "]" || at === start + (negated ? 2 : 1))) {
        let char = text[at++];
        if (char === "\\") char = escaped(text[at++]);
        if (char === null) throw new Error("escape");
        first ??= char;
      }
      at++;
      if (!negated) return first ?? "";
      const cls = new RegExp(text.slice(start, at));
      return ["a", "1", "-", "/"].find(char => cls.test(char)) ?? "";
    }
    function atom() {
      const char = text[at];
      if (char === "(") {
        at++;
        if (text[at] === "?") { if (text[at + 1] !== ":") throw new Error("group"); at += 2; }
        const inner = choice(); if (text[at++] !== ")") throw new Error("group");
        return inner;
      }
      if (char === "[") return set();
      at++;
      if (char === "\\") { const value = escaped(text[at++]); if (value === null) throw new Error("escape"); return value; }
      return char === "^" || char === "$" ? "" : char === "." ? "a" : char;
    }
    function sequence() {
      let out = "";
      while (at < text.length && text[at] !== "|" && text[at] !== ")") {
        const value = atom(), repeat = text.slice(at).match(/^(?:([*?+])|\{(\d+)(?:,\d*)?\})\??/);
        if (repeat) at += repeat[0].length;
        out += !repeat || repeat[1] === "+" ? value : repeat[2] ? value.repeat(Math.min(Number(repeat[2]), 64)) : "";
      }
      return out;
    }
    function choice() { const first = sequence(); while (text[at] === "|") { at++; sequence(); } return first; }
    try {
      const out = choice();
      return at === text.length && new RegExp(text, /^\(\?i\)/.test(source) ? "i" : "").test(out) ? out : null;
    } catch { return null; }
  }
  function valueFor(condition) {
    const value = String(condition.values?.[0] ?? "");
    if (condition.operator === "regex") return patternExample(value);
    if (condition.operator === "glob") return value.replaceAll("*", "a");
    return condition.operator === "exists" ? "1" : value;
  }
  function conditionsOf(rule, members) {
    if (!rule.vcl_flow) return rule.match === "any" ? rule.conditions.filter(c => !c.negate).slice(0, 1) : rule.conditions;
    const clause = (entry, branch) => entry?.vcl_flow?.branches?.[branch]?.any?.[0] || [];
    const own = rule.vcl_flow.branches?.length ? clause(rule, 0) : [];
    return [...(rule.vcl_flow.guards || []).flatMap(guard => clause(members[guard.entry], guard.branch)), ...own];
  }
  function example(rule, members) {
    const sample = { method: "GET", host: "example.com", path: "/", query: [], headers: new Map(), clientIp: "", status: 200, response: new Map([["content-type", ["Content-Type", "text/html"]], ["cache-control", ["Cache-Control", "public, max-age=60"]]]) };
    const put = (map, name, value) => map.set(name.toLowerCase(), [name, value]);
    const cookies = [], removed = rule.actions.find(action => action.type === "remove_named_cookies")?.names?.[0];
    const anyCookie = `${(removed || "session").replace("*", "a")}=1`;
    for (const condition of conditionsOf(rule, members)) {
      if (condition.negate && condition.field === "method") sample.method = ["GET", "POST", "HEAD"].find(method => !condition.values.some(value => value.toUpperCase() === method)) || "PUT";
      if (condition.negate && condition.field === "content_type") put(sample.response, "Content-Type", "text/plain");
      const value = condition.negate ? null : valueFor(condition), name = condition.name || "";
      if (value === null) continue;
      const path = value.startsWith("/") ? value : `/${value}`;
      switch (condition.field) {
        case "host": sample.host = condition.operator === "suffix" && value.startsWith(".") ? `www${value}` : value || sample.host; break;
        case "path": sample.path = path; break;
        case "url": { const [head, tail] = path.split(/\?(.*)/s); sample.path = head; if (tail) sample.query.push(tail); break; }
        case "extension": sample.path = `${sample.path.replace(/\/$/, "")}/example.${value}`; break;
        case "method": sample.method = value.toUpperCase(); break;
        case "query": sample.query.push(`${name.replaceAll("*", "a")}=${encodeURIComponent(value)}`); break;
        case "cookie": cookies.push(`${name}=${value}`); break;
        case "header": if (name.toLowerCase() === "cookie") cookies.push(condition.operator === "exists" ? anyCookie : value); else put(sample.headers, name, value); break;
        case "client_ip": sample.clientIp = value.split("/")[0]; break;
        case "status": sample.status = Number(value.replace(/xx$/i, "00").split("-")[0]) || 200; break;
        case "content_type": put(sample.response, "Content-Type", value); break;
        case "response_header": put(sample.response, name, value); break;
      }
    }
    if (cookies.length) put(sample.headers, "Cookie", cookies.join("; "));
    const lines = map => [...map.values()].map(([name, value]) => `${name}: ${value}`).join("\n");
    return { method: sample.method, host: sample.host, target: sample.path + (sample.query.length ? `?${sample.query.join("&")}` : ""), headers: lines(sample.headers), clientIp: sample.clientIp, status: sample.status, responseHeaders: lines(sample.response) };
  }

  function describe(data, copy, context) {
    const request = data.request || {}, response = data.response || {}, deliver = data.deliver || {};
    const bypass = !request.cacheable, hit = !bypass && copy === "fresh" && !!response.stored;
    const { rule, members, origin } = context;
    const stage = { request, response, deliver }[rule.stage], ran = !(hit && rule.stage === "response");
    const traceOf = item => (stage.trace || []).find(entry => entry.id === item.id && entry.origin === origin);
    const own = ran && rule.enabled ? traceOf(rule) : null, matched = !!own && (own.matched || own.branch !== undefined);
    const lost = own && (stage.overridden || []).find(item => item.ignored === `${origin}:${rule.id}`);
    const ended = !own && ran ? (stage.matched || []).at(-1) : null;
    // Each condition with its result: of the rule, or of the VCL branches that lead to it.
    const tests = [], add = (conditions, results, label = "") => (conditions || []).forEach((condition, index) => tests.push({ ok: !!results?.[index], text: label + context.conditionText(condition) }));
    const branch = (item, index) => {
      const results = traceOf(item)?.branches?.[index], label = index ? "elsif: " : "if: ";
      (item.vcl_flow.branches[index]?.any || []).forEach((clause, at) => add(clause, results?.[at], label));
    };
    if (own) {
      add(rule.conditions, own.conditions);
      for (const guard of rule.vcl_flow?.guards || []) if (traceOf(members[guard.entry])?.reached) for (let index = 0; index <= guard.branch; index++) branch(members[guard.entry], index);
      (rule.vcl_flow?.branches || []).forEach((_, index) => { if (own.reached) branch(rule, index); });
    }
    const count = items => t("cacheTraceMatched").replace("{count}", (items || []).length);
    const nodes = [
      { step: "client", text: `${context.method} ${request.target || ""}`.trim() },
      { step: "request", text: count(request.matched) },
      bypass ? { step: "cache", icon: "ban", tone: "is-bypass", text: t("cacheTraceSkipped") } : hit ? { step: "cache", tone: "is-cached", text: t("cacheTraceFresh") } : { step: "cache", text: t("cacheTraceNoCopy") },
      hit ? { step: "backend", tone: "is-skipped", text: t("cacheTraceUnused") } : { step: "backend", text: t("cacheTraceFetch") },
      hit ? { step: "response", tone: "is-skipped", text: t("cacheTraceNotRun") } : { step: "response", text: count(response.matched), detail: response.stored ? t("cacheTraceStored").replace("{ttl}", context.duration(response.ttl)) : t("cacheTraceNotStored"), tone: response.stored ? "is-cached" : "" },
      { step: "deliver", text: count(deliver.matched) },
    ];
    if (matched) nodes.find(node => node.step === rule.stage).current = true;
    const verdict = !rule.enabled ? "cacheTraceRuleDisabled" : !ran ? "cacheTraceRuleNotRun" : ended ? "cacheTraceRuleEnded" : lost ? "cacheTraceRuleOverridden" : matched ? "cacheTraceRuleMatched" : "cacheTraceRuleMissed";
    const reason = [request.reason_class ? t(`cacheReasonClass_${request.reason_class}`) : "", request.reason || ""].filter(Boolean).join(" / ");
    return {
      nodes, matched, stage: { request, response: hit ? {} : response, deliver },
      result: bypass ? "BYPASS" : hit ? "HIT" : "MISS",
      tone: bypass ? "warn" : hit ? "live" : "",
      text: bypass ? t("cacheTraceResultBypass").replace("{reason}", reason || "-") : hit ? t("cacheTraceResultHit") : t(response.stored ? "cacheTraceResultMiss" : "cacheTraceResultMissNotStored").replace("{reason}", response.reason || "-"),
      note: !bypass && copy === "fresh" && !response.stored ? t("cacheTraceCopyImpossible") : "",
      tests, verdict: t(verdict).replace("{winner}", lost?.winner || "").replace("{rule}", ended?.name || ended?.id || ""),
    };
  }

  let dialog = null, generation = 0;
  function open(options) {
    const { rule, members, origin, host, duration, conditionText, test } = options;
    if (!dialog) {
      dialog = el("dialog", undefined, "vhost-dialog cache-trace-dialog"); dialog.id = "cache-trace-dialog";
      dialog.setAttribute("aria-modal", "true"); dialog.setAttribute("aria-labelledby", "cache-trace-title");
      document.body.append(dialog);
    }
    const sample = example(rule, members);
    const heading = el("div", undefined, "window-heading cache-guide-dialog-heading"), titles = el("div"), title = el("h2", rule.name || rule.id);
    title.id = "cache-trace-title"; titles.append(el("span", t("cacheTraceTitle"), "small-label"), title);
    const close = el("button", t("close"), "outline"); close.type = "button"; close.dataset.i18n = "close"; close.addEventListener("click", () => dialog.close());
    heading.append(titles, close);
    const body = el("div", undefined, "cache-guide-content cache-trace-content");
    const field = (key, control, cls) => { const label = el("label", undefined, `cache-rule-field ${cls}`); label.append(el("span", t(key)), control); return label; };
    const input = (value, type = "text") => { const node = el("input"); node.type = type; node.value = value; node.spellcheck = false; return node; };
    const area = value => { const node = el("textarea"); node.rows = 2; node.value = value; node.spellcheck = false; return node; };
    const choose = (values, value) => { const node = el("select"); for (const [key, text] of values) { const option = el("option", text); option.value = key; node.append(option); } node.value = value; return node; };
    const method = choose([...new Set(["GET", "HEAD", "POST", sample.method])].map(value => [value, value]), sample.method);
    const url = input(origin === "vhost" && host && sample.host === "example.com" ? sample.target : `https://${sample.host}${sample.target}`); url.classList.add("mono");
    const clientIp = input(sample.clientIp), headers = area(sample.headers), status = input(sample.status, "number"), responseHeaders = area(sample.responseHeaders);
    status.min = 100; status.max = 599;
    const copy = choose([["none", t("cacheTraceCopyNone")], ["fresh", t("cacheTraceCopyFresh")]], "none");
    const pane = (key, grid) => { const section = el("section", undefined, "cache-rules-tester-pane"); section.append(el("h4", t(key), "cache-rules-tester-heading"), grid); return section; };
    const requestGrid = el("div", undefined, "cache-rules-tester-grid cache-rules-tester-request-grid"), responseGrid = el("div", undefined, "cache-rules-tester-grid cache-rules-tester-response-grid");
    requestGrid.append(field("cacheRuleFieldMethod", method, "is-method"), field("cacheRulesTesterUrl", url, "is-url"), field("cacheTraceCopy", copy, "is-copy"), field("cacheRuleFieldClientIp", clientIp, "is-ip"), field("cacheRulesTesterHeaders", headers, "is-headers"));
    responseGrid.append(field("cacheRuleFieldStatus", status, "is-status"), field("cacheRulesTesterResponseHeaders", responseHeaders, "is-response-headers"));
    const sections = el("div", undefined, "cache-rules-tester-sections"); sections.append(pane("cacheRulesTesterRequestTitle", requestGrid), pane("cacheRulesTesterResponseTitle", responseGrid));
    const run = el("button", t("cacheTraceRun"), "primary"); run.type = "button"; run.dataset.uiIconName = "play";
    const footer = el("div", undefined, "cache-rules-tester-footer"); footer.append(el("p", t("cacheTraceHelp"), "fine"), run);
    const track = el("ol", undefined, "cache-trace-track"), result = el("div", undefined, "cache-trace-result"); result.setAttribute("aria-live", "polite");
    body.append(track, result, sections, footer); dialog.replaceChildren(heading, body);

    let data = null, tested = sample.method;
    function render() {
      if (!data) return;
      const view = describe(data, copy.value, { rule, members, origin, duration, conditionText, method: tested });
      track.replaceChildren(...view.nodes.map(node => {
        const item = el("li", undefined, ["cache-trace-node", node.tone, node.current ? "is-current" : ""].filter(Boolean).join(" "));
        const words = el("div"); words.append(el("strong", t(STEP_KEYS[node.step])), el("span", node.text)); words.lastChild.title = node.text;
        if (node.detail) words.append(el("span", node.detail));
        item.append(icon(node.icon || STEP_ICONS[node.step]), words); return item;
      }));
      const outcome = el("p", undefined, "cache-trace-outcome"); outcome.append(el("span", view.result, `pill ${view.tone}`.trim()), el("span", view.text));
      const lines = [outcome, el("p", view.verdict, view.matched ? "is-matched" : "fine")];
      for (const item of view.tests) {
        const row = el("div", undefined, `cache-rules-result-line ${item.ok ? "is-ok" : "is-warn"}`);
        row.append(el("span", t(item.ok ? "cacheTraceConditionMet" : "cacheTraceConditionFailed"), "fine"), el("strong", item.text)); lines.push(row);
      }
      if (view.note) lines.push(el("p", view.note, "fine cache-rules-notice"));
      for (const [stage, key] of [["request", "cacheRulesResultRequest"], ["response", "cacheRulesResultResponse"], ["deliver", "cacheTraceDeliverRules"]]) {
        const matched = view.stage[stage].matched || []; if (!matched.length) continue;
        const row = el("div", undefined, "cache-rules-result-line");
        row.append(el("span", t(key), "fine"), el("strong", matched.map(item => `${item.name || item.id} (${t(item.origin === "vhost" ? "cacheRulesOriginVhost" : "cacheRulesOriginGlobal")})`).join(", "))); lines.push(row);
      }
      result.replaceChildren(...lines);
    }
    async function refresh() {
      const current = ++generation; run.disabled = true;
      try {
        const next = await test({ method: method.value, url: url.value, headers: headers.value, clientIp: clientIp.value, status: status.value, responseHeaders: responseHeaders.value });
        if (current !== generation) return;
        data = next; tested = method.value; render();
      } catch (error) {
        if (current !== generation) return;
        data = null; track.replaceChildren(); result.replaceChildren(el("p", error.message, "fine is-error"));
      } finally { if (current === generation) run.disabled = false; }
    }
    run.addEventListener("click", refresh); copy.addEventListener("change", render); method.addEventListener("change", refresh);
    body.addEventListener("keydown", event => { if (event.key === "Enter" && event.target.matches("input")) { event.preventDefault(); void refresh(); } });
    if (!dialog.open) dialog.showModal();
    void refresh();
  }
  return { strip, open, example, describe };
})();
