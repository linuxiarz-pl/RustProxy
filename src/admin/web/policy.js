"use strict";
window.rustProxyPolicy = (() => {
  const STAGES = ["pre_route", "request", "backend_request", "backend_response", "deliver", "after_response"];
  const OPERATORS = ["equals", "contains", "prefix", "suffix", "regex", "exists", "cidr", "eq", "ne", "gt", "ge", "lt", "le"];
  const TEXT_OPERATORS = ["equals", "contains", "prefix", "suffix", "regex"];
  const NUMBER_OPERATORS = ["eq", "ne", "gt", "ge", "lt", "le"];
  const ACTION_STAGES = {
    set_path: ["pre_route"], set_query: ["pre_route"], use_backend: ["pre_route", "request"], deny: ["pre_route", "request"],
    return: ["request"], redirect: ["request"], pass: ["pre_route", "request"], lookup: ["pre_route", "request"], hash_header: ["pre_route", "request"],
    no_store: ["pre_route", "request", "backend_response"], set_ttl: ["backend_response"], set_grace: ["backend_response"],
    disable_compression: STAGES.filter(stage => stage !== "after_response")
  };
  const ACTION_FIELDS = {
    set_header: ["name", "value"], append_header: ["name", "value"], remove_header: ["name"], set_if_missing: ["name", "value"],
    normalize_header: ["name"], merge_header: ["name", "value"], remove_value: ["name", "value"], replace_header: ["name", "pattern", "replacement"], replace_value: ["name", "pattern", "replacement"],
    set_var: ["name", "value"], unset_var: ["name"], set_path: ["value"], set_query: ["value"], use_backend: ["id"],
    deny: ["status"], return: ["status", "body"], redirect: ["status", "location"], pass: [], lookup: [], no_store: [],
    set_ttl: ["seconds"], set_grace: ["seconds"], hash_header: ["name"], disable_compression: [], stop: []
  };
  const clone = value => structuredClone(value);
  const label = (prefix, value) => t(`${prefix}${String(value).split("_").filter(Boolean).map(part => part[0].toUpperCase() + part.slice(1)).join("")}`);
  const text = (tag, key, cls) => { const node = el(tag, t(key), cls); node.dataset.i18n = key; return node; };
  const button = (key, fn, cls = "quiet") => { const node = text("button", key, cls); node.type = "button"; node.addEventListener("click", fn); return node; };
  const object = value => value !== null && typeof value === "object" && !Array.isArray(value);
  let editorSequence = 0;
  function settings(value) {
    if (!object(value) || (value.rules !== undefined && !Array.isArray(value.rules)) || (value.acls !== undefined && !object(value.acls)) || (value.maps !== undefined && !object(value.maps))) throw Error(t("policyInvalid"));
    const copy = clone(value);
    copy.rules ??= []; copy.acls ??= {}; copy.maps ??= {};
    if (copy.rules.length > 128 || copy.rules.some(rule => !object(rule) || !Array.isArray(rule.actions)
      || rule.actions.some(action => !object(action) || typeof action.type !== "string")
      || (rule.when !== undefined && !object(rule.when))
      || ["id", "name", "stage"].some(key => rule[key] !== undefined && typeof rule[key] !== "string")
      || ["enabled", "stop"].some(key => rule[key] !== undefined && typeof rule[key] !== "boolean"))) throw Error(t("policyInvalid"));
    return copy;
  }
  function headers(source) {
    return String(source).split(/\r?\n/).filter(line => line.trim()).map((line, index) => {
      const at = line.indexOf(":");
      if (at < 1 || /^[ \t]/.test(line)) throw Error(t("policyHeaderInvalid").replace("{line}", index + 1));
      return { name: line.slice(0, at).trim(), value: line.slice(at + 1).replace(/^[ \t]+|[ \t]+$/g, "") };
    });
  }
  function input(parent, key, value, options = {}) {
    const holder = el("label", undefined, `policy-field${options.wide ? " policy-wide" : ""}${options.type === "checkbox" ? " policy-check" : ""}`);
    const node = document.createElement(options.type === "textarea" ? "textarea" : options.values ? "select" : "input");
    if (options.values) for (const [v, name] of options.values) { const item = el("option", name); item.value = v; node.append(item); }
    else if (options.type !== "textarea") node.type = options.type || "text";
    if (options.type === "checkbox") { node.checked = Boolean(value); node.classList.add("switch"); } else node.value = value ?? "";
    if (!options.values && options.type !== "checkbox") { node.spellcheck = false; node.autocomplete = "off"; }
    if (options.rows) node.rows = options.rows;
    if (options.maxLength) node.maxLength = options.maxLength;
    if (options.min !== undefined) node.min = options.min;
    if (options.max !== undefined) node.max = options.max;
    if (options.placeholder) node.placeholder = options.placeholder;
    node.setAttribute("aria-label", t(key));
    if (options.type === "checkbox") holder.append(node, text("span", key)); else holder.append(text("span", key), node);
    parent.append(holder); return node;
  }
  function defaultAction(type) {
    const action = { type };
    for (const field of ACTION_FIELDS[type] || []) action[field] = field === "status" ? (type === "deny" ? 403 : type === "redirect" ? 302 : 200) : field === "seconds" ? 60 : "";
    if (type === "normalize_header") action.name = "Vary";
    return action;
  }
  function limitActions(select, stage) {
    for (const option of select.options) option.disabled = Object.hasOwn(ACTION_STAGES, option.value) && !ACTION_STAGES[option.value].includes(stage);
    select.setCustomValidity(select.selectedOptions[0]?.disabled ? t("policyActionStage") : "");
  }
  function uniqueId(rules, prefix = "policy") { let n = 1; while (rules.some(rule => rule.id === `${prefix}-${n}`)) n++; return `${prefix}-${n}`; }
  function mergeImports(current, addition) {
    const next = settings(current), incoming = settings(addition);
    for (const kind of ["acls", "maps"]) for (const [name, value] of Object.entries(incoming[kind])) {
      if (Object.hasOwn(next[kind], name) && JSON.stringify(next[kind][name]) !== JSON.stringify(value)) throw Error(t("policyImportCollision").replace("{name}", name));
      Object.defineProperty(next[kind], name, { value: clone(value), enumerable: true, configurable: true, writable: true });
    }
    for (const rule of incoming.rules) {
      const copy = clone(rule);
      if (next.rules.some(item => item.id === copy.id)) copy.id = uniqueId(next.rules, "imported");
      next.rules.push(copy);
    }
    return settings(next);
  }
  function preset(kind, id) {
    const template = window.rustProxyPolicyPresets.find(item => item.id === kind);
    if (!template) throw Error(t("policyInvalid"));
    const { nameKey, ...rule } = clone(template.rules[0]);
    return { ...rule, id, name: t(nameKey || template.titleKey) };
  }
  function create({ value = {}, scope = "vhost", onChange = () => { } } = {}) {
    let model = settings(value), mode = "visual", epoch = 0, importResult = null;
    const stagesForScope = STAGES.filter(stage => scope !== "location" || stage !== "pre_route");
    const node = el("section", undefined, "http-policy-editor vh-wide"), message = el("p", undefined, "policy-message fine");
    message.setAttribute("role", "status"); message.setAttribute("aria-live", "polite"); message.hidden = true;
    const toolbar = el("div", undefined, "policy-toolbar"), visual = el("fieldset", undefined, "policy-visual"), rawPane = el("fieldset", undefined, "policy-raw"); rawPane.hidden = true; rawPane.disabled = true;
    node.append(text("p", "policyIntro", "fine"), text("p", "policyCompatibility", "fine"), toolbar, message, visual, rawPane);
    const raw = input(rawPane, "policyJson", JSON.stringify(model, null, 2), { type: "textarea", rows: 18, maxLength: 262144, wide: true });
    const fail = error => { message.textContent = error.message || String(error); message.classList.add("is-error"); message.hidden = false; };
    const clear = () => { message.hidden = true; message.classList.remove("is-error"); };
    const notice = value => { message.textContent = value; message.classList.remove("is-error"); message.hidden = false; };
    const change = () => { epoch++; clear(); onChange(); };
    const safely = fn => (...args) => { try { return fn(...args); } catch (error) { fail(error); } };
    node.addEventListener("invalid", event => {
      for (let parent = event.target.parentElement; parent && parent !== node; parent = parent.parentElement) if (parent.tagName === "DETAILS") parent.open = true;
    }, true);
    const parse = (control, check = value => value) => {
      try { const value = check(JSON.parse(control.value)); control.setCustomValidity(""); return value; }
      catch (error) { control.setCustomValidity(error.message || t("policyInvalid")); throw error; }
    };
    function read() {
      if (mode !== "json") for (const control of visual.querySelectorAll(".policy-config-json")) control._readJson();
      const value = mode === "json" ? settings(parse(raw, settings)) : settings(model);
      if (scope === "location" && value.rules.some(rule => rule.stage === "pre_route")) throw Error(t("policyLocationStage"));
      return value;
    }
    function setValue(value) { model = settings(value); raw.value = JSON.stringify(model, null, 2); raw.setCustomValidity(""); render(); }
    const setMode = safely(next => {
      model = read(); mode = next; visual.hidden = mode !== "visual"; rawPane.hidden = mode !== "json";
      visual.disabled = mode !== "visual"; rawPane.disabled = mode !== "json";
      if (mode === "json") raw.value = JSON.stringify(model, null, 2); else render();
      visualButton.setAttribute("aria-pressed", String(mode === "visual")); jsonButton.setAttribute("aria-pressed", String(mode === "json")); clear();
    });
    const visualButton = button("policyVisual", () => setMode("visual")), jsonButton = button("policyJson", () => setMode("json"));
    visualButton.setAttribute("aria-pressed", "true"); jsonButton.setAttribute("aria-pressed", "false"); toolbar.append(visualButton, jsonButton);
    raw.addEventListener("input", () => { raw.setCustomValidity(""); change(); });
    const guide = text("a", "documentation", "outline policy-guide"); guide.href = "/docs#doc=docs%2FPOLICY.md"; guide.target = "_blank"; guide.rel = "noopener noreferrer"; toolbar.append(guide);
    const editJson = (parent, key, current, apply, check = value => value, rows = 4) => {
      const area = input(parent, key, JSON.stringify(current, null, 2), { type: "textarea", rows, maxLength: 65536, wide: true }); area.classList.add("policy-config-json");
      area._readJson = () => { const data = parse(area, check); apply(data); return data; };
      area.addEventListener("input", () => { try { area._readJson(); } catch { } change(); }); return area;
    };
    const requireObject = value => { if (!object(value)) throw Error(t("policyInvalid")); return value; };
    function renderAction(parent, rule, action, index, refresh) {
      const row = el("div", undefined, "policy-action"); parent.append(row);
      const known = Object.hasOwn(ACTION_FIELDS, action.type), choices = Object.keys(ACTION_FIELDS).map(type => [type, label("policyAction", type)]);
      row.dataset.policyFields = String(known ? ACTION_FIELDS[action.type].length : 1);
      if (!known) choices.unshift([action.type || "", action.type || t("policyAdvancedAction")]);
      const op = input(row, "policyAction", action.type, { values: choices });
      op.dataset.policyAction = ""; limitActions(op, rule.stage || "request");
      op.addEventListener("change", safely(() => { read(); rule.actions[index] = defaultAction(op.value); refresh(); change(); }));
      if (!known) editJson(row, "policyAdvancedAction", action, value => { rule.actions[index] = value; }, requireObject);
      else for (const key of ACTION_FIELDS[action.type]) {
        const number = ["status", "seconds"].includes(key), field = input(row, `policyField${key[0].toUpperCase()}${key.slice(1)}`, action[key], { type: number ? "number" : key === "body" ? "textarea" : "text", rows: key === "body" ? 2 : undefined, maxLength: key === "body" ? 65536 : 8192, min: key === "status" ? (action.type === "deny" ? 400 : 200) : number ? 0 : undefined, max: key === "status" ? 599 : key === "seconds" ? 31536000 : undefined });
        field.addEventListener("input", () => { action[key] = number ? Number(field.value) : field.value; change(); });
      }
      const controls = el("div", undefined, "policy-row-controls"); row.append(controls);
      const up = button("policyMoveUp", safely(() => { read();[rule.actions[index - 1], rule.actions[index]] = [rule.actions[index], rule.actions[index - 1]]; refresh(); change(); })); up.disabled = index === 0;
      const down = button("policyMoveDown", safely(() => { read();[rule.actions[index + 1], rule.actions[index]] = [rule.actions[index], rule.actions[index + 1]]; refresh(); change(); })); down.disabled = index === rule.actions.length - 1;
      controls.append(up, down, button("remove", safely(() => { read(); rule.actions.splice(index, 1); refresh(); change(); })));
    }
    function renderConditions(card, rule) {
      const conditions = el("details", undefined, "policy-conditions"), summary = el("summary"), count = el("span", undefined, "policy-condition-count");
      summary.append(text("span", "policyConditions"), count); conditions.append(summary); card.append(conditions);
      const body = el("div", undefined, "policy-detail-body"), list = el("div", undefined, "policy-condition-list"); body.append(list); conditions.append(body);
      const advanced = el("details", undefined, "policy-condition-advanced"); advanced.append(text("summary", "policyConditionAdvanced"));
      const advancedBody = el("div", undefined, "policy-detail-body"); advanced.append(advancedBody); body.append(advanced);
      const groupOf = value => Object.keys(value).length === 1 ? ["all", "any"].find(key => Array.isArray(value[key])) : undefined;
      const describe = (value, depth = 0) => {
        if (!object(value) || depth > 16) return JSON.stringify(value);
        const group = groupOf(value);
        if (group) return value[group].length ? `(${value[group].map(item => describe(item, depth + 1)).join(group === "all" ? " AND " : " OR ")})` : t(group === "all" ? "policyConditionAlways" : "policyConditionNever");
        if (value.not) return `NOT (${describe(value.not, depth + 1)})`;
        if (value.acl) return `ACL: ${value.acl}`;
        if (typeof value.fetch === "string" && (value.values === undefined || Array.isArray(value.values))) return `${value.fetch} ${value.operator || ""}${value.operator === "exists" ? "" : ` ${(value.values || []).map(item => JSON.stringify(item)).join(" | ")}`}${value.ignore_case ? ` · ${t("policyIgnoreCase")}` : ""}`;
        return JSON.stringify(value);
      };
      const refreshConditions = () => {
        list.replaceChildren(); const value = rule.when || { all: [] }, group = groupOf(value), items = group ? value[group] : [value];
        count.textContent = String(items.length); count.title = t("policyConditionsCount").replace("{count}", items.length);
        count.setAttribute("aria-label", count.title);
        if (!items.length) { list.append(text("p", group === "any" ? "policyConditionNever" : "policyConditionEmpty", "fine")); return; }
        if (group) list.append(el("span", group === "all" ? "AND" : "OR", "policy-condition-join"));
        items.forEach((item, index) => {
          const row = el("div", undefined, "policy-condition-row"); row.append(el("code", describe(item)));
          row.append(button("policyConditionRemove", safely(() => {
            const current = parse(when, requireObject), currentGroup = groupOf(current);
            if (currentGroup) {
              const remaining = current[currentGroup].filter((_, at) => at !== index);
              rule.when = remaining.length ? { [currentGroup]: remaining } : { all: [] };
            } else rule.when = { all: [] };
            when.value = JSON.stringify(rule.when, null, 2); when.setCustomValidity(""); refreshConditions(); change();
          })));
          list.append(row);
        });
      };
      const when = editJson(advancedBody, "policyConditionJson", rule.when || { all: [] }, value => { rule.when = value; refreshConditions(); }, requireObject, 5);
      const simple = el("div", undefined, "policy-grid policy-condition-builder");
      const fetch = input(simple, "policyFetch", "path", { maxLength: 4096, placeholder: "path, method, req.fhdr(Host)…" });
      const operator = input(simple, "policyOperator", "prefix", { values: OPERATORS.map(op => [op, op]) });
      const modeSelect = input(simple, "policyCombine", groupOf(rule.when || {}) || "all", { values: [["all", "AND"], ["any", "OR"]] });
      const values = input(simple, "policyValues", "", { type: "textarea", rows: 2, maxLength: 8192, wide: true, placeholder: "/api/" });
      const controls = el("div", undefined, "policy-condition-controls policy-wide"), ignore = input(controls, "policyIgnoreCase", false, { type: "checkbox" });
      const feedback = el("p", undefined, "policy-condition-feedback fine"); feedback.setAttribute("role", "status"); feedback.hidden = true;
      const syncOperator = () => { values.disabled = operator.value === "exists"; ignore.disabled = !TEXT_OPERATORS.includes(operator.value); values.setCustomValidity(""); };
      operator.addEventListener("change", syncOperator); syncOperator();
      const invalid = (control, key) => { control.setCustomValidity(t(key)); control.focus(); control.reportValidity(); throw Error(t(key)); };
      controls.append(button("policyAddCondition", safely(() => {
        feedback.hidden = true; const before = parse(when, requireObject), sample = fetch.value.trim(), numeric = NUMBER_OPERATORS.includes(operator.value);
        if (!sample) invalid(fetch, "policyConditionFetchRequired");
        const operands = operator.value === "exists" ? [] : values.value.split(/\r?\n/).filter(value => value.length).map(value => numeric ? value.trim() : value);
        if (operator.value !== "exists" && !operands.length) invalid(values, "policyConditionValuesRequired");
        if (operands.length > 64) invalid(values, "policyConditionValueLimit");
        if (numeric && operands.some(value => !/^[+-]?\d+$/.test(value) || BigInt(value) < -9223372036854775808n || BigInt(value) > 9223372036854775807n)) invalid(values, "policyConditionNumber");
        if (numeric && operator.value !== "eq" && operands.length !== 1) invalid(values, "policyConditionSingleNumber");
        const condition = { fetch: sample, operator: operator.value, values: operands, ignore_case: !ignore.disabled && ignore.checked };
        const group = modeSelect.value, beforeGroup = groupOf(before), empty = beforeGroup && !before[beforeGroup].length;
        if (beforeGroup === group && before[group].length >= 32) throw Error(t("policyConditionLimit"));
        rule.when = empty ? { [group]: [condition] } : beforeGroup === group ? { [group]: [...before[group], condition] } : { [group]: [before, condition] };
        when.value = JSON.stringify(rule.when, null, 2); when.setCustomValidity(""); refreshConditions(); change();
        feedback.textContent = t("policyConditionAdded"); feedback.hidden = false;
      }), "primary"));
      simple.append(controls);
      for (const control of simple.querySelectorAll("input, select, textarea")) {
        control.setAttribute("form", "rustproxy-policy-tools");
        control.addEventListener("input", () => { control.setCustomValidity(""); feedback.hidden = true; });
      }
      simple.addEventListener("input", event => event.stopPropagation()); simple.addEventListener("change", event => event.stopPropagation());
      body.append(text("p", "policyConditionDraft", "fine"), simple, feedback, text("p", "policyConditionsHelp", "fine"));
      refreshConditions();
    }
    function renderRule(parent, rule, index) {
      const card = el("article", undefined, `policy-rule${rule.enabled === false ? " is-disabled" : ""}`); card.dataset.ruleId = rule.id || ""; parent.append(card);
      const heading = el("div", undefined, "policy-rule-heading"), enabled = input(heading, "enabled", rule.enabled !== false, { type: "checkbox" });
      heading.append(el("b", `${index + 1}.`, "policy-order"));
      const title = input(heading, "policyRuleName", rule.name || "", { maxLength: 128 });
      card.append(heading);
      enabled.addEventListener("change", () => { rule.enabled = enabled.checked; card.classList.toggle("is-disabled", !enabled.checked); change(); });
      title.addEventListener("input", () => { rule.name = title.value; change(); });
      const commands = el("div", undefined, "policy-row-controls"); heading.append(commands);
      const up = button("policyMoveUp", safely(() => { read();[model.rules[index - 1], model.rules[index]] = [model.rules[index], model.rules[index - 1]]; render(); change(); })); up.disabled = index === 0;
      const down = button("policyMoveDown", safely(() => { read();[model.rules[index + 1], model.rules[index]] = [model.rules[index], model.rules[index + 1]]; render(); change(); })); down.disabled = index === model.rules.length - 1;
      commands.append(up, down, button("remove", safely(() => { read(); model.rules.splice(index, 1); render(); change(); })));
      const meta = el("div", undefined, "policy-grid policy-rule-meta"), id = input(meta, "policyRuleId", rule.id, { maxLength: 128 });
      const stages = [...stagesForScope]; if (rule.stage && !stages.includes(rule.stage)) stages.push(rule.stage);
      const stage = input(meta, "policyStage", rule.stage || "request", { values: stages.map(stage => [stage, label("policyStage", stage)]) });
      const stageHint = el("p", label("policyStageHelp", stage.value), "policy-wide fine");
      stage.addEventListener("change", () => { rule.stage = stage.value; stageHint.textContent = label("policyStageHelp", stage.value); for (const op of card.querySelectorAll("select[data-policy-action]")) limitActions(op, stage.value); change(); });
      meta.append(stageHint); card.append(meta);
      const stopRow = el("div", undefined, "policy-stop"), stop = input(stopRow, "policyStop", !!rule.stop, { type: "checkbox" });
      stopRow.append(text("p", "policyStopHelp", "fine")); card.append(stopRow);
      id.addEventListener("input", () => { rule.id = id.value; change(); }); stop.addEventListener("change", () => { rule.stop = stop.checked; change(); });
      renderConditions(card, rule);
      card.append(text("h4", "policyActions")); const actions = el("div", undefined, "policy-actions"); card.append(actions);
      const refresh = () => { actions.replaceChildren(); rule.actions.forEach((action, index) => renderAction(actions, rule, action, index, refresh)); };
      refresh(); const addAction = button("policyAddAction", safely(() => { read(); if (rule.actions.length >= 16) throw Error(t("policyActionLimit")); rule.actions.push(defaultAction("set_header")); refresh(); change(); })); card.append(addAction);
    }
    function render() {
      visual.replaceChildren();
      const bar = el("div", undefined, "policy-toolbar policy-add-toolbar"); visual.append(bar);
      const focusRule = (id, expand = false) => {
        const card = [...visual.querySelectorAll(".policy-rule")].find(item => item.dataset.ruleId === id);
        if (expand && card) card.querySelector(".policy-conditions").open = true;
        card?.scrollIntoView?.({ block: "nearest" }); card?.querySelector(".policy-rule-heading input[type=text]")?.focus({ preventScroll: true });
      };
      const add = safely(() => {
        model = read(); if (model.rules.length >= 128) throw Error(t("policyRuleLimit"));
        const id = uniqueId(model.rules);
        model.rules.push({ id, name: t("policyNewRule"), enabled: true, stage: "after_response", when: { all: [] }, actions: [defaultAction("set_header")], stop: false });
        render(); change(); focusRule(id, true);
      });
      const catalog = el("section", undefined, "policy-template-library"); catalog.hidden = true; catalog.id = `policy-presets-${++editorSequence}`; catalog.setAttribute("aria-label", t("policyTemplates"));
      const templatesButton = button("policyTemplates", () => {
        catalog.hidden = !catalog.hidden; templatesButton.setAttribute("aria-expanded", String(!catalog.hidden));
        if (!catalog.hidden) search.focus();
      });
      templatesButton.setAttribute("aria-expanded", "false"); templatesButton.setAttribute("aria-controls", catalog.id);
      bar.append(button("policyAddRule", add, "primary"), templatesButton); visual.append(catalog);
      const catalogHeading = el("div", undefined, "policy-template-heading"), catalogCount = el("span", undefined, "policy-template-count");
      catalogHeading.append(text("h4", "policyTemplates"), catalogCount, button("close", () => { catalog.hidden = true; templatesButton.setAttribute("aria-expanded", "false"); templatesButton.focus(); }));
      const filters = el("div", undefined, "policy-template-filters"), search = input(filters, "policyTemplateSearch", "", { type: "search", maxLength: 128 });
      const category = input(filters, "policyTemplateCategory", "all", { values: [["all", t("policyTemplateAll")], ...["headers", "cache", "security", "routing", "diagnostics"].map(key => [key, label("policyPresetCategory", key)])] });
      const cards = el("div", undefined, "policy-template-cards"), noResults = text("p", "policyTemplateNone", "fine"); noResults.hidden = true;
      catalog.append(catalogHeading, text("p", "policyTemplatesIntro", "fine"), filters, cards, noResults);
      const normalizeSearch = value => value.toLocaleLowerCase().normalize("NFD").replace(/[\u0300-\u036f]/g, "").replace(/ł/g, "l");
      const entries = window.rustProxyPolicyPresets.filter(template => template.rules.every(rule => stagesForScope.includes(rule.stage))).map(template => {
        const card = el("article", undefined, "policy-template-card"); card.dataset.presetId = template.id;
        const title = t(template.titleKey), badges = el("div", undefined, "policy-template-badges");
        badges.append(el("span", label("policyPresetCategory", template.category)), el("span", t("policyTemplateCount").replace("{count}", template.rules.length)));
        card.append(badges, el("h4", title), el("p", t(template.descriptionKey), "fine"));
        if (template.noteKey) card.append(el("p", t(template.noteKey), "policy-template-note fine"));
        const preview = el("details", undefined, "policy-template-preview"); preview.append(text("summary", "policyTemplatePreview"));
        preview.append(el("pre", JSON.stringify(template.rules.map(({ nameKey, ...rule }) => ({ name: t(nameKey || template.titleKey), ...rule })), null, 2), "policy-result"));
        card.append(preview, button("policyTemplateAdd", safely(() => {
          const next = read(); if (next.rules.length + template.rules.length > 128) throw Error(t("policyRuleLimit"));
          let firstId;
          for (const item of template.rules) {
            const { nameKey, ...rule } = clone(item), id = uniqueId(next.rules, template.id);
            firstId ??= id; next.rules.push({ ...rule, id, name: t(nameKey || template.titleKey) });
          }
          model = settings(next); render(); change();
          notice(t("policyTemplateAdded").replace("{name}", title).replace("{count}", template.rules.length)); focusRule(firstId);
        }), "primary")); cards.append(card);
        return { card, template, search: normalizeSearch([template.id, title, t(template.descriptionKey), template.noteKey ? t(template.noteKey) : "", label("policyPresetCategory", template.category), JSON.stringify(template.rules)].join(" ")) };
      });
      const filter = () => {
        const query = normalizeSearch(search.value.trim()); let count = 0;
        for (const item of entries) { item.card.hidden = (category.value !== "all" && item.template.category !== category.value) || !item.search.includes(query); if (!item.card.hidden) count++; }
        noResults.hidden = count > 0; catalogCount.textContent = t("policyTemplateAvailable").replace("{count}", count);
      };
      for (const control of [search, category]) control.setAttribute("form", "rustproxy-policy-tools");
      search.addEventListener("input", filter); category.addEventListener("change", filter);
      filters.addEventListener("input", event => event.stopPropagation()); filters.addEventListener("change", event => event.stopPropagation());
      catalog.addEventListener("keydown", event => { if (event.key === "Escape") { event.stopPropagation(); catalog.hidden = true; templatesButton.setAttribute("aria-expanded", "false"); templatesButton.focus(); } });
      filter();
      if (!model.rules.length) visual.append(text("p", "policyEmpty", "fine"));
      const rules = el("div", undefined, "policy-rules"); visual.append(rules); model.rules.forEach((rule, index) => renderRule(rules, rule, index));
      const definitions = el("details", undefined, "policy-definitions"); definitions.append(text("summary", "policyDefinitions"));
      const body = el("div", undefined, "policy-detail-body"); definitions.append(body);
      editJson(body, "policyAcls", model.acls, value => { model.acls = value; }, requireObject, 5);
      editJson(body, "policyMaps", model.maps, value => { model.maps = value; }, requireObject, 5);
      body.append(text("p", "policyDefinitionsHelp", "fine")); visual.append(definitions);
    }
    render();

    const importer = el("details", undefined, "policy-import"); importer.append(text("summary", "policyImport"));
    const importBody = el("div", undefined, "policy-detail-body"); importer.append(importBody);
    const source = input(importBody, "policyHaproxySource", "", { type: "textarea", rows: 7, maxLength: 262144, wide: true, placeholder: "acl vary_duplicate res.fhdr_cnt(Vary) eq 2\nacl vary_encoding res.fhdr(Vary) -i Accept-Encoding\nacl vary_combined res.fhdr(Vary) -i \"Accept,Accept-Encoding\" \"Accept, Accept-Encoding\"\nhttp-response set-header Vary \"Accept, Accept-Encoding\" if vary_duplicate vary_encoding vary_combined" });
    source.setAttribute("form", "rustproxy-policy-tools");
    const imported = el("pre", undefined, "policy-result"), importNotes = el("p", undefined, "fine"); imported.hidden = true; importNotes.hidden = true;
    const applyImport = button("policyImportAdd", safely(() => {
      if (!importResult) return;
      const next = mergeImports(read(), importResult.policy); setValue(next); change(); importResult = null; applyImport.disabled = true;
      importNotes.textContent = t("policyImportAdded"); importNotes.hidden = false;
    })); applyImport.disabled = true;
    const importButton = button("policyImportPreview", async () => {
      clear(); importResult = null; applyImport.disabled = true; importButton.disabled = true; imported.hidden = true; importNotes.hidden = true;
      const submitted = source.value;
      try {
        const result = await api("/api/policy/import-haproxy", { method: "POST", body: JSON.stringify({ source: submitted }) });
        if (source.value !== submitted) return;
        settings(result.policy); importResult = result; imported.textContent = JSON.stringify(result.policy, null, 2); imported.hidden = false;
        importNotes.textContent = (result.warnings || []).join("\n") || t("policyImportReady"); importNotes.hidden = false; applyImport.disabled = false;
      } catch (error) { fail(error); } finally { importButton.disabled = false; }
    });
    source.addEventListener("input", event => { event.stopPropagation(); importResult = null; applyImport.disabled = true; imported.hidden = true; importNotes.hidden = true; });
    source.addEventListener("change", event => event.stopPropagation());
    const importActions = el("div", undefined, "policy-toolbar"); importActions.append(importButton, applyImport);
    importBody.append(importActions, importNotes, imported, text("p", "policyImportHelp", "fine")); node.append(importer);
    const tester = el("details", undefined, "policy-tester"); tester.append(text("summary", "policyTest"));
    const testBody = el("div", undefined, "policy-detail-body"), testGrid = el("div", undefined, "policy-grid"); tester.append(testBody); testBody.append(text("p", "policyTestHelp", "fine"), testGrid);
    const testStage = input(testGrid, "policyStage", "after_response", { values: stagesForScope.map(stage => [stage, label("policyStage", stage)]) });
    const method = input(testGrid, "policyMethod", "GET", { values: ["GET", "HEAD", "POST", "PUT", "PATCH", "DELETE", "OPTIONS"].map(value => [value, value]) });
    const host = input(testGrid, "policyHost", "example.com", { maxLength: 255 }), path = input(testGrid, "policyPath", "/", { maxLength: 8192 }), query = input(testGrid, "policyQuery", "", { maxLength: 8192 });
    const ip = input(testGrid, "policyClientIp", "203.0.113.10", { maxLength: 64 }), country = input(testGrid, "policyCountry", "PL", { maxLength: 2 }), tls = input(testGrid, "policyTls", true, { type: "checkbox" });
    const status = input(testGrid, "policyStatus", 200, { type: "number", min: 100, max: 599 });
    const cache = input(testGrid, "policyCacheStatus", "MISS", { values: [["", "-"], ...["HIT", "MISS", "BYPASS"].map(value => [value, value])] }), backend = input(testGrid, "policyBackend", "", { maxLength: 128 });
    const requestHeaders = input(testGrid, "policyRequestHeaders", "Accept-Encoding: gzip\nAccept: text/html", { type: "textarea", rows: 4, maxLength: 65536, wide: true });
    const responseHeaders = input(testGrid, "policyResponseHeaders", "Vary: Accept-Encoding\nVary: Accept,Accept-Encoding", { type: "textarea", rows: 4, maxLength: 65536, wide: true });
    const variables = input(testGrid, "policyVariables", "{}", { type: "textarea", rows: 2, maxLength: 8192, wide: true });
    const resultBox = el("div", undefined, "policy-test-output"); resultBox.setAttribute("aria-live", "polite");
    const testButton = button("policyRunTest", async () => {
      clear(); testButton.disabled = true; resultBox.replaceChildren(); const submittedEpoch = epoch;
      try {
        const vars = parse(variables, requireObject);
        if (Object.values(vars).some(value => typeof value !== "string")) throw Error(t("policyVariablesInvalid"));
        const payload = { policy: read(), stage: testStage.value, request: { method: method.value, host: host.value, path: path.value, query: query.value || null, headers: headers(requestHeaders.value), client_ip: ip.value || null, country: country.value || null, tls: tls.checked }, response: { status: Number(status.value), headers: headers(responseHeaders.value) }, variables: vars, cache_status: cache.value || null, srv_id: backend.value || null };
        const result = await api("/api/policy/test", { method: "POST", body: JSON.stringify(payload) });
        if (epoch !== submittedEpoch) { resultBox.append(text("p", "policyTestStale", "fine")); return; }
        if (result.requires_private_response) resultBox.append(text("p", "policyPrivateResponse", "fine"));
        const table = el("table", undefined, "policy-trace"), head = el("tr");
        for (const key of ["policyRuleId", "policyStage", "policyMatched", "policyActions"]) head.append(text("th", key));
        const thead = el("thead"), body = el("tbody"); thead.append(head); table.append(thead, body);
        for (const entry of result.trace || []) {
          const row = el("tr"); row.className = entry.matched ? "is-matched" : "is-skipped";
          row.append(el("td", entry.rule), el("td", label("policyStage", entry.stage)), el("td", t(entry.matched ? "policyYes" : "policyNo")), el("td", [...(entry.actions || []), ...(entry.warnings || [])].join("\n"))); body.append(row);
        }
        if (body.children.length) resultBox.append(table); else resultBox.append(text("p", "policyNoStageRules", "fine"));
        const printHeaders = (key, values) => { resultBox.append(text("h4", key), el("pre", (values || []).map(item => `${item.name}: ${item.value}`).join("\n") || "-", "policy-result")); };
        printHeaders("policyRequestResult", result.request?.headers); printHeaders("policyResponseResult", result.response?.headers);
        const details = el("details"); details.append(text("summary", "policyFullResult"), el("pre", JSON.stringify(result, null, 2), "policy-result")); resultBox.append(details);
      } catch (error) { fail(error); } finally { testButton.disabled = false; }
    }, "primary");

    for (const control of testGrid.querySelectorAll("input, select, textarea")) control.setAttribute("form", "rustproxy-policy-tools");
    testGrid.addEventListener("input", event => { event.stopPropagation(); epoch++; }); testGrid.addEventListener("change", event => { event.stopPropagation(); epoch++; });
    testBody.append(testButton, resultBox); node.append(tester);
    const counters = el("details", undefined, "policy-counters"); counters.append(text("summary", "policyCounters"));
    const counterBody = el("div", undefined, "policy-detail-body"), counterResult = el("div", undefined, "policy-counter-scroll");
    counterResult.setAttribute("aria-live", "polite"); counterBody.append(text("p", "policyCountersHelp", "fine"));
    const refreshCounters = button("policyRefreshCounters", async () => {
      refreshCounters.disabled = true; counterResult.replaceChildren(); clear();
      try {
        const result = await api("/api/policy/stats");
        counterResult.append(el("p", `${t("policySavedRevision")}: ${result.revision}`, "fine"));
        const table = el("table", undefined, "policy-trace"), thead = el("thead"), heading = el("tr"), body = el("tbody");
        for (const key of ["policyScope", "policyRuleId", "policyStage", "policyMatches", "policyErrors"]) heading.append(text("th", key));
        thead.append(heading); table.append(thead, body);
        for (const item of result.scopes || []) for (const rule of item.rules || []) {
          const row = el("tr"), identity = [item.scope, item.vhost, item.location].filter(Boolean).join(" / ");
          row.append(el("td", identity), el("td", rule.id), el("td", label("policyStage", rule.stage)), el("td", String(rule.matches ?? 0)), el("td", String(rule.errors ?? 0))); body.append(row);
        }
        if (body.children.length) counterResult.append(table); else counterResult.append(text("p", "policyCountersEmpty", "fine"));
      } catch (error) { fail(error); } finally { refreshCounters.disabled = false; }
    });
    counterBody.append(refreshCounters, counterResult); counters.append(counterBody); node.append(counters);
    node.dataset.policyScope = scope;
    return { node, read, set: setValue };
  }
  return { create, settings, headers, mergeImports, preset };
})();
