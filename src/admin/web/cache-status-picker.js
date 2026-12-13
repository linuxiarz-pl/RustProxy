"use strict";
window.rustProxyStatusPicker = (() => {
  const CHOICES = [
    [200, "OK"], [203, "Non-Authoritative Information"], [204, "No Content"],
    [300, "Multiple Choices"], [301, "Moved Permanently"], [302, "Found"], [307, "Temporary Redirect"], [308, "Permanent Redirect"],
    [404, "Not Found"], [405, "Method Not Allowed"], [410, "Gone"], [414, "URI Too Long"], [451, "Unavailable For Legal Reasons"],
    [501, "Not Implemented"]
  ];
  const parse = value => [...new Set(String(value || "").split(/[\s,;]+/).filter(Boolean).map(Number).filter(Number.isInteger))];
  const normalize = ids => [...new Set([200, ...ids.map(Number)])].sort((a, b) => a - b);
  const instances = new WeakMap();
  function attach(input) {
    input.hidden = true; input.required = false;
    const wrapper = input.parentElement;
    if (wrapper?.tagName === "LABEL") { const box = el("div", undefined, wrapper.className); box.append(...wrapper.childNodes); wrapper.replaceWith(box); }
    const host = el("div", undefined, "status-picker-host"); input.after(host);
    let picker = null, writing = false;
    const build = () => {
      picker = window.rustProxyChoicePicker.create({
        className: "status-picker", selected: normalize(parse(input.value)).map(String), limit: CHOICES.length,
        items: CHOICES.map(([code, name]) => ({ id: String(code), title: `${code} ${name}`, detail: code === 200 ? t("cacheStatus200Required") : "" })),
        labels: { choose: "statusPickerChoose", selected: "statusPickerSelected", none: "statusPickerNone", search: "statusPickerSearch", empty: "statusPickerEmpty" },
      });
      picker.addEventListener("choicechange", event => {
        if (writing) return;
        const ids = (event.detail || []).map(Number);
        if (!ids.includes(200)) { writing = true; try { picker.select(normalize(ids).map(String)); } finally { writing = false; } }
        const value = normalize(ids).join(", ");
        if (value === input.value) return;
        input.value = value;
        input.dispatchEvent(new Event("input", { bubbles: true })); input.dispatchEvent(new Event("change", { bubbles: true }));
      });
      host.replaceChildren(picker);
      picker.setDisabled(input.disabled);
    };
    const refresh = () => { if (picker && normalize(picker.read()).join() === normalize(parse(input.value)).join()) { picker.setDisabled(input.disabled); return; } writing = true; try { build(); } finally { writing = false; } };
    refresh();
    new MutationObserver(() => picker?.setDisabled(input.disabled)).observe(input, { attributes: true, attributeFilter: ["disabled"] });
    const api = { refresh, host }; instances.set(input, api); return api;
  }
  function mount(input) { if (!input) return null; const existing = instances.get(input); if (existing) { existing.refresh(); return existing; } return attach(input); }
  function sync(input) { instances.get(input)?.refresh(); }
  return { mount, sync, statuses: CHOICES.map(([code]) => code) };
})();
