"use strict";
// Checkbox picker for cache.cacheable_statuses. The original text input stays the source of
// truth (hidden), so loading, saving and dirty tracking keep working unchanged.
window.rustProxyStatusPicker = (() => {
  const CHOICES = [
    [200, "OK"], [203, "Non-Authoritative Information"], [204, "No Content"],
    [300, "Multiple Choices"], [301, "Moved Permanently"], [302, "Found"], [307, "Temporary Redirect"], [308, "Permanent Redirect"],
    [404, "Not Found"], [405, "Method Not Allowed"], [410, "Gone"], [414, "URI Too Long"], [451, "Unavailable For Legal Reasons"],
    [501, "Not Implemented"]
  ];
  const KNOWN = new Set(CHOICES.map(([code]) => code));
  const parse = value => String(value || "").split(/[\s,]+/).filter(Boolean).map(Number).filter(Number.isInteger);
  const pickers = new WeakMap();
  function sync(input) { pickers.get(input)?.(); }
  function mount(input) {
    if (!input) return input;
    if (pickers.has(input)) { sync(input); return input; }
    const root = el("div", undefined, "status-picker");
    root.setAttribute("role", "group");
    root.setAttribute("aria-label", t("cacheCacheableStatuses"));
    const boxes = new Map();
    const write = () => {
      const extra = parse(input.value).filter(code => !KNOWN.has(code));
      const chosen = [...boxes].filter(([, box]) => box.checked).map(([code]) => code);
      input.value = [...new Set([200, ...chosen, ...extra])].sort((a, b) => a - b).join(", ");
      input.dispatchEvent(new Event("input", { bubbles: true }));
      input.dispatchEvent(new Event("change", { bubbles: true }));
    };
    for (const [code, name] of CHOICES) {
      const label = el("label", undefined, `status-chip status-chip-${String(code)[0]}xx`);
      const box = el("input"); box.type = "checkbox"; box.value = String(code);
      label.append(box, el("b", String(code)), el("span", name));
      if (code === 200) { box.checked = true; box.disabled = true; label.classList.add("is-locked"); label.title = t("cacheStatus200Required"); }
      else { label.title = `${code} ${name}`; box.addEventListener("change", write); }
      boxes.set(code, box); root.append(label);
    }
    const refresh = () => {
      const selected = new Set(parse(input.value));
      for (const [code, box] of boxes) if (code !== 200) { box.checked = selected.has(code); box.disabled = input.disabled; }
      root.classList.toggle("is-disabled", input.disabled);
    };
    input.hidden = true; input.required = false;
    (input.closest("label.vh-field") || input).after(root);
    pickers.set(input, refresh); refresh();
    return input;
  }
  return { mount, sync };
})();
