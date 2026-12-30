// Edits cache rules as VCL or JSON. The text only replaces the draft after the server has read it.
window.rustProxyCacheRuleText = (() => {
  const canonical = value => {
    if (Array.isArray(value)) return value.map(canonical);
    if (!value || typeof value !== "object") return value;
    const kept = Object.keys(value).sort().map(key => [key, canonical(value[key])]);
    return Object.fromEntries(kept.filter(([, item]) => item !== null && item !== undefined && item !== false && item !== "" && !(Array.isArray(item) && !item.length)));
  };
  // The step numbers of a block shift with every added step and say nothing about a change.
  const PARTS = {
    name: rule => rule.name, enabled: rule => rule.enabled !== false, stage: rule => [rule.stage, !!rule.hash_stage],
    conditions: (rule, list) => [rule.conditions, rule.conditions.length > 1 ? rule.match : "", rule.vcl_flow && [rule.vcl_flow.group, rule.vcl_flow.branches, (rule.vcl_flow.guards || []).map(guard => list.find(item => item.vcl_flow?.group === rule.vcl_flow.group && item.vcl_flow.index === guard.entry)?.vcl_flow.branches?.[guard.branch])]],
    actions: rule => [rule.actions, !!rule.stop], vhosts: rule => rule.vhosts,
  };
  function compare(before, after) {
    const old = new Map(before.map(rule => [rule.id, rule])), next = new Map(after.map(rule => [rule.id, rule]));
    const same = (left, right, part) => JSON.stringify(canonical([part(left, before)])) === JSON.stringify(canonical([part(right, after)]));
    const changed = [];
    for (const rule of after) {
      const previous = old.get(rule.id); if (!previous) continue;
      const parts = Object.keys(PARTS).filter(name => !same(previous, rule, PARTS[name]));
      if (parts.length) changed.push({ rule, parts });
    }
    const order = (list, other) => list.filter(rule => other.has(rule.id)).map(rule => rule.id).join("\n");
    return { added: after.filter(rule => !old.has(rule.id)), removed: before.filter(rule => !next.has(rule.id)), changed, moved: order(before, next) !== order(after, old), kept: after.length - changed.length - after.filter(rule => !old.has(rule.id)).length };
  }
  const post = (path, body) => api(`/api/cache/rules/${path}`, { method: "POST", body: JSON.stringify(body) });
  const nothing = source => !source.replace(/\/\*[\s\S]*?\*\//g, "").replace(/(?:#|\/\/).*$/gm, "").replace(/^\s*vcl\s+[\d.]+\s*;/, "").trim();
  async function parse(source, format) {
    if (format === "json") {
      const rules = JSON.parse(source.trim() || "[]");
      if (!Array.isArray(rules)) throw new Error(t("cacheTextJsonList"));
      return { rules, warnings: [] };
    }
    return nothing(source) ? { rules: [], warnings: [] } : post("import-vcl", { vcl: source });
  }

  // options: format, current() -> rules, candidate(rules) -> whole list, normalize, vhosts, apply(rules), close
  function create(options) {
    const { format } = options, root = el("div", undefined, "cache-rules-text");
    const text = el("textarea", undefined, "mono"); text.spellcheck = false; text.setAttribute("aria-label", format === "json" ? "JSON" : "VCL");
    const status = el("div", undefined, "cache-rules-tester-result"); status.setAttribute("aria-live", "polite");
    const button = (key, cls, icon) => { const node = el("button", t(key), cls); node.type = "button"; node.dataset.uiIconName = icon; return node; };
    const apply = button("cacheTextApply", "primary", "check"), check = button("cacheTextCheck", "outline", "play"), restore = button(options.close ? "cancel" : "cacheTextRestore", "outline", options.close ? "x" : "undo"), copy = button("cacheTextCopy", "outline", "copy");
    const actions = el("div", undefined, "form-actions"); actions.append(apply, check, restore, copy);
    root.append(el("p", t(options.close ? "cacheTextRuleHelp" : format === "json" ? "cacheTextJsonHelp" : "cacheTextVclHelp"), "fine"), text, status, actions);
    let loaded = "", generation = 0, timer = 0, ready = null;
    const dirty = () => text.value !== loaded;
    const notify = () => root.dispatchEvent(new CustomEvent("textstate", { detail: dirty() }));
    const fail = message => status.replaceChildren(el("p", message, "fine is-error"));
    function resize() { text.rows = Math.min(options.close ? 24 : 40, Math.max(options.close ? 6 : 14, text.value.split("\n").length + 1)); }
    async function load(force = false) {
      if (dirty() && !force) return;
      const current = ++generation; clearTimeout(timer);
      try {
        const rules = options.current();
        let source = "[]", exact = true;
        if (format === "json") source = JSON.stringify(rules, null, 2);
        else { const data = await post("export-vcl", { rules }); source = options.close ? data.vcl.replace(/^vcl 4\.1;\s*/, "") : data.vcl; exact = data.lossless; }
        if (current !== generation) return;
        const grown = source !== text.value; text.value = loaded = source; ready = null; if (grown) resize();
        status.replaceChildren(...(exact ? [] : [el("p", t("cacheRulesVclNotExact"), "fine cache-rules-notice")]));
      } catch (error) { if (current === generation) fail(error.message); }
      if (current === generation) notify();
    }
    function showWarnings(warnings) {
      const list = el("ul", undefined, "cache-rules-warnings");
      for (const warning of warnings) {
        const item = el("li"), line = Number(warning.match(/^line (\d+)/)?.[1]);
        if (line) {
          const jump = el("button", warning, "quiet"); jump.type = "button"; jump.dataset.uiIconName = "none";
          jump.addEventListener("click", () => {
            const lines = text.value.split("\n"), start = lines.slice(0, line - 1).join("\n").length + (line > 1 ? 1 : 0);
            text.focus(); text.setSelectionRange(start, start + (lines[line - 1] || "").length);
            text.scrollTop = Math.max(0, (line - 4) * (parseFloat(getComputedStyle(text).lineHeight) || 18));
          });
          item.append(jump);
        } else item.textContent = warning;
        list.append(item);
      }
      status.replaceChildren(el("p", t("cacheTextWarnings"), "fine is-error"), list);
    }
    function showChanges(diff) {
      const outcome = el("p", undefined, "cache-trace-outcome"), none = !diff.added.length && !diff.removed.length && !diff.changed.length && !diff.moved;
      const summary = t("cacheTextSummary").replace("{changed}", diff.changed.length).replace("{added}", diff.added.length).replace("{removed}", diff.removed.length).replace("{kept}", diff.kept);
      outcome.append(el("span", t("cacheTextValid"), "pill live"), el("span", none ? t("cacheTextNoChanges") : summary));
      const lines = [outcome], line = (key, value, cls = "") => { const row = el("div", undefined, `cache-rules-result-line ${cls}`.trim()); row.append(el("span", t(key), "fine"), el("strong", value)); lines.push(row); };
      const title = rule => rule.name || rule.id;
      for (const { rule, parts } of diff.changed) line("cacheTextChanged", `${title(rule)} (${parts.map(part => t(`cacheTextPart${part[0].toUpperCase()}${part.slice(1)}`)).join(", ")})`, "is-warn");
      for (const rule of diff.added) line("cacheTextAdded", title(rule), "is-ok");
      for (const rule of diff.removed) line("cacheTextRemoved", title(rule), "is-removed");
      if (diff.moved) line("cacheTextMoved", t("cacheTextMovedText"));
      status.replaceChildren(...lines);
    }
    // Returns the rules of the text, or null after showing what is wrong with it.
    async function verify() {
      const current = ++generation, source = text.value; clearTimeout(timer); ready = null; check.disabled = true;
      try {
        const data = await parse(source, format); if (current !== generation) return null;
        if (data.warnings.length) { showWarnings(data.warnings); return null; }
        if (options.close && !data.rules.length) throw new Error(t("cacheTextRuleEmpty"));
        if (!options.vhosts && data.rules.some(rule => rule.vhosts?.length)) throw new Error(t("cacheTextNoVhosts"));
        await post("export-vcl", { rules: options.candidate(data.rules) }); if (current !== generation) return null;
        const rules = data.rules.map(options.normalize);
        showChanges(compare(options.current().map(options.normalize), rules));
        ready = { source, rules }; return rules;
      } catch (error) { if (current === generation) fail(error.message); return null; }
      finally { if (current === generation) check.disabled = false; }
    }
    text.addEventListener("input", () => {
      generation++; ready = null; check.disabled = false; clearTimeout(timer); notify();
      if (dirty()) timer = setTimeout(verify, 600); else status.replaceChildren();
    });
    check.addEventListener("click", verify);
    apply.addEventListener("click", async () => {
      apply.disabled = true;
      try {
        const source = text.value, rules = ready?.source === source ? ready.rules : await verify();
        if (!rules || text.value !== source) return;
        loaded = source; options.apply(rules); toast(t("cacheTextApplied"));
      } catch (error) { loaded = ""; fail(error.message); }
      finally { apply.disabled = false; notify(); }
    });
    restore.addEventListener("click", () => { if (options.close) { loaded = text.value; notify(); options.close(); } else void load(true); });
    copy.addEventListener("click", async () => { try { await navigator.clipboard.writeText(text.value); toast(t("copied")); } catch { text.select(); } });
    return { node: root, load, dirty, focus: () => text.focus() };
  }
  return { create, compare };
})();
