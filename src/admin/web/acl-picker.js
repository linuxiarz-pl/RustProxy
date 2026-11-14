"use strict";
window.rustProxyAclPicker = (() => {
  const LIMIT = 8;
  const profiles = () => envelope?.config?.acl_profiles || [];
  const chosenIds = root => [...(root?.querySelectorAll('.acl-picker-option input[type="checkbox"]:checked') || [])].map(input => input.value);
  const preview = profile => {
    const rules = profile.acl?.rules || [], country = profile.country_access || {};
    const lines = rules.slice(0, 3).map(rule => `${rule.action === "deny" ? t("deny") : t("allow")} ${rule.network}`);
    if (rules.length > 3) lines.push(`+${rules.length - 3} ${t("aclPickerMoreRules")}`);
    if (country.mode === "allow" || country.mode === "block") {
      const codes = (country.countries || []).slice(0, 5).join(", ");
      const extra = (country.countries || []).length - 5;
      lines.push(`${t(country.mode === "block" ? "aclPickerBlockedCountries" : "aclPickerAllowedCountries")}: ${codes}${extra > 0 ? ` +${extra}` : ""}`);
    }
    if (!lines.length) lines.push(t(profile.acl ? "aclPickerNoRules" : "aclPickerNoIpRules"));
    return lines.join(" · ");
  };
  function create(selected = [], className = "") {
    const root = el("div", undefined, `acl-picker ${className}`.trim());
    const details = el("details", undefined, "acl-picker-details"), summary = el("summary", undefined, "acl-picker-summary");
    const heading = el("span", t("aclPickerChoose"), "acl-picker-heading");
    const counter = el("span", "", "acl-picker-counter");
    summary.append(heading, counter); details.append(summary);
    const dropdown = el("div", undefined, "acl-picker-dropdown");
    const search = el("input", "", "acl-picker-search"); search.type = "search"; search.placeholder = t("aclPickerSearch"); search.setAttribute("aria-label", t("aclPickerSearch"));
    const options = el("div", undefined, "acl-picker-options");
    const empty = el("p", t("aclPickerNoMatches"), "fine acl-picker-empty");
    const maxHint = el("small", t("aclPickerLimit"), "fine acl-picker-limit");
    dropdown.append(search, options, empty, maxHint); details.append(dropdown);
    const selectedTags = el("div", undefined, "acl-picker-selected");
    root.append(details, selectedTags);
    const items = profiles();
    const checks = new Map(), selectedSet = new Set(selected);
    if (!items.length) {
      const noProfiles = el("p", t("aclPickerNoProfiles"), "fine");
      options.append(noProfiles); search.disabled = true;
    }
    for (const profile of items) {
      const label = el("label", undefined, "acl-picker-option");
      const check = el("input"); check.type = "checkbox"; check.value = profile.id; check.checked = selectedSet.has(profile.id);
      const content = el("span", undefined, "acl-picker-option-content");
      const headingRow = el("span", undefined, "acl-picker-option-heading");
      const name = el("strong", profile.name || profile.id), identity = el("code", profile.id, "acl-picker-id");
      const badge = el("span", t(!profile.acl ? "aclPickerNoIpRules" : profile.acl.default === "allow" ? "aclPickerDefaultAllow" : "aclPickerDefaultDeny"), `acl-picker-policy ${profile.acl?.default === "deny" ? "is-deny" : profile.acl?.default === "allow" ? "is-allow" : "is-none"}`);
      headingRow.append(name, identity, badge);
      content.append(headingRow, el("small", preview(profile), "acl-picker-rule-preview"));
      label.append(check, content); options.append(label); checks.set(profile.id, check);
      const allRules = (profile.acl?.rules || []).map(rule => `${rule.action} ${rule.network}`).join(" ");
      const countries = (profile.country_access?.countries || []).join(" ");
      const searchText = `${profile.name || ""} ${profile.id} ${allRules} ${countries}`.toLocaleLowerCase();
      label.dataset.search = searchText;
    }
    const syncSearch = () => {
      const query = search.value.trim().toLocaleLowerCase(); let visible = 0;
      for (const label of options.querySelectorAll(".acl-picker-option")) {
        label.hidden = !!query && !label.dataset.search.includes(query);
        if (!label.hidden) visible++;
      }
      empty.hidden = visible > 0 || items.length === 0;
    };
    const sync = () => {
      const ids = chosenIds(root), full = ids.length >= LIMIT;
      counter.textContent = `${ids.length}/${LIMIT}`;
      heading.textContent = ids.length ? t("aclPickerSelected").replace("{count}", ids.length) : t("aclPickerChoose");
      selectedTags.replaceChildren();
      for (const id of ids) {
        const profile = items.find(item => item.id === id);
        const tag = el("span", undefined, "acl-picker-tag");
        const label = el("span", profile?.name || id); label.title = preview(profile || {});
        const remove = el("button", "×", "acl-picker-remove"); remove.type = "button"; remove.setAttribute("aria-label", `${t("remove")} ${profile?.name || id}`);
        remove.addEventListener("click", () => { const box = checks.get(id); box.checked = false; box.dispatchEvent(new Event("change", { bubbles: true })); });
        tag.append(label, remove); selectedTags.append(tag);
      }
      if (!ids.length) selectedTags.append(el("span", t("aclPickerNone"), "fine acl-picker-no-selection"));
      for (const check of checks.values()) check.disabled = full && !check.checked;
      maxHint.hidden = !full;
    };
    options.addEventListener("change", event => { if (event.target.matches('input[type="checkbox"]')) sync(); });
    search.addEventListener("input", syncSearch);
    search.addEventListener("keydown", event => { if (event.key === "Escape") { search.value = ""; syncSearch(); details.open = false; summary.focus(); } });
    syncSearch(); sync(); return root;
  }
  return { create, read: chosenIds, count: root => chosenIds(root).length };
})();

window.rustProxyChoicePicker = (() => {
  function create(options) {
    const limit = options.limit || 16, labels = options.labels || {};
    const label = (key, fallback) => labels[key] ? t(labels[key]) : t(fallback);
    const root = el("div", undefined, `acl-picker choice-picker ${options.className || ""}`.trim());
    const details = el("details", undefined, "acl-picker-details"), summary = el("summary", undefined, "acl-picker-summary");
    const heading = el("span", "", "acl-picker-heading"), counter = el("span", "", "acl-picker-counter");
    summary.append(heading, counter); details.append(summary);
    const dropdown = el("div", undefined, "acl-picker-dropdown");
    const search = el("input", "", "acl-picker-search"); search.type = "search"; search.placeholder = label("search", "aclPickerSearch"); search.setAttribute("aria-label", search.placeholder);
    const optionsBox = el("div", undefined, "acl-picker-options"), empty = el("p", label("noMatches", "aclPickerNoMatches"), "fine acl-picker-empty");
    const maxHint = el("small", t("aclPickerLimit"), "fine acl-picker-limit");
    dropdown.append(search, optionsBox, empty, maxHint); details.append(dropdown);
    const selectedTags = el("div", undefined, "acl-picker-selected"); root.append(details, selectedTags);
    const items = [...(options.items || [])], checks = new Map(), order = [];
    const addOption = (item, checked) => {
      if (checks.has(item.id)) { const box = checks.get(item.id); if (checked && !box.checked) { box.checked = true; order.push(item.id); } return box; }
      const row = el("label", undefined, "acl-picker-option"), check = el("input"); check.type = "checkbox"; check.value = item.id; check.checked = !!checked;
      const content = el("span", undefined, "acl-picker-option-content"), headingRow = el("span", undefined, "acl-picker-option-heading");
      headingRow.append(el("strong", item.title || item.id));
      if (item.title && item.title !== item.id) headingRow.append(el("code", item.id, "acl-picker-id"));
      if (item.badge) headingRow.append(el("span", item.badge, `acl-picker-policy ${item.badgeClass || "is-none"}`));
      content.append(headingRow); if (item.detail) content.append(el("small", item.detail, "acl-picker-rule-preview"));
      row.append(check, content); row.dataset.search = `${item.id} ${item.title || ""} ${item.search || ""} ${item.detail || ""}`.toLocaleLowerCase();
      optionsBox.append(row); checks.set(item.id, check); if (!items.includes(item)) items.push(item); if (checked) order.push(item.id);
      return check;
    };
    const selected = [...new Set(options.selected || [])];
    for (const item of items.slice()) addOption(item, false);
    for (const id of selected) addOption(items.find(item => item.id === id) || { id, title: id, detail: options.unknownDetail ? t(options.unknownDetail) : "" }, true);
    const chosen = () => order.filter(id => checks.get(id)?.checked);
    const syncSearch = () => {
      const query = search.value.trim().toLocaleLowerCase(); let visible = 0;
      for (const row of optionsBox.querySelectorAll(".acl-picker-option")) { row.hidden = !!query && !row.dataset.search.includes(query); if (!row.hidden) visible++; }
      empty.hidden = visible > 0 || (!query && !items.length);
      empty.textContent = query && options.custom ? label("addHint", "choicePickerAddHint").replace("{value}", search.value.trim()) : label("noMatches", "aclPickerNoMatches");
      if (!items.length && !query) { empty.hidden = false; empty.textContent = label("empty", "choicePickerEmpty"); }
    };
    const sync = () => {
      for (const [id, box] of checks) { const index = order.indexOf(id); if (box.checked && index < 0) order.push(id); if (!box.checked && index >= 0) order.splice(index, 1); }
      const ids = chosen(), full = ids.length >= limit;
      counter.textContent = `${ids.length}/${limit}`;
      heading.textContent = ids.length ? label("selected", "aclPickerSelected").replace("{count}", ids.length) : label("choose", "aclPickerChoose");
      selectedTags.replaceChildren();
      ids.forEach((id, index) => {
        const item = items.find(entry => entry.id === id), tag = el("span", undefined, `acl-picker-tag${index === 0 && options.markFirst ? " is-primary" : ""}`);
        const text = el("span", item?.title || id); text.title = item?.detail || id;
        if (index === 0 && options.markFirst) tag.title = t(options.markFirst);
        const remove = el("button", "×", "acl-picker-remove"); remove.type = "button"; remove.setAttribute("aria-label", `${t("remove")} ${item?.title || id}`);
        remove.addEventListener("click", () => { const box = checks.get(id); box.checked = false; box.dispatchEvent(new Event("change", { bubbles: true })); });
        tag.append(text);
        if (index > 0 && options.markFirst && options.makeFirst) {
          const promote = el("button", "★", "acl-picker-promote"); promote.type = "button"; promote.title = t(options.makeFirst); promote.setAttribute("aria-label", `${t(options.makeFirst)}: ${item?.title || id}`);
          promote.addEventListener("click", () => { order.splice(order.indexOf(id), 1); order.unshift(id); sync(); root.dispatchEvent(new Event("change", { bubbles: true })); });
          tag.append(promote);
        }
        tag.append(remove); selectedTags.append(tag);
      });
      if (!ids.length) selectedTags.append(el("span", label("none", "aclPickerNone"), "fine acl-picker-no-selection"));
      for (const box of checks.values()) box.disabled = full && !box.checked;
      maxHint.hidden = !full; root.dispatchEvent(new CustomEvent("choicechange", { detail: ids }));
    };
    const addCustom = () => {
      const raw = search.value.trim(); if (!raw || !options.custom) return;
      const values = raw.split(/[\s,;]+/).filter(Boolean);
      for (const value of values) {
        let item; try { item = options.custom(value); } catch (error) { toast(error.message, true); return; }
        if (!item) continue;
        if (chosen().length >= limit && !checks.get(item.id)?.checked) { toast(t("aclPickerLimit"), true); break; }
        const box = addOption(items.find(entry => entry.id === item.id) || item, false); box.checked = true;
      }
      search.value = ""; syncSearch(); sync(); root.dispatchEvent(new Event("change", { bubbles: true }));
    };
    optionsBox.addEventListener("change", event => { if (event.target.matches('input[type="checkbox"]')) sync(); });
    search.addEventListener("input", syncSearch);
    search.addEventListener("keydown", event => {
      if (event.key === "Enter") { event.preventDefault(); if (options.custom) addCustom(); else { const first = [...optionsBox.querySelectorAll(".acl-picker-option:not([hidden]) input:not(:disabled)")][0]; if (first) { first.checked = !first.checked; first.dispatchEvent(new Event("change", { bubbles: true })); } } }
      if (event.key === "Escape") { search.value = ""; syncSearch(); details.open = false; summary.focus(); }
    });
    search.addEventListener("blur", () => { if (options.custom && search.value.trim()) addCustom(); });
    root.read = chosen;
    root.setDisabled = disabled => { root.classList.toggle("is-disabled", disabled); details.open = details.open && !disabled; summary.tabIndex = disabled ? -1 : 0; summary.setAttribute("aria-disabled", String(disabled)); };
    root.select = ids => { for (const [id, box] of checks) box.checked = ids.includes(id); order.length = 0; order.push(...ids.filter(id => checks.has(id))); sync(); };
    syncSearch(); sync(); return root;
  }
  return { create, read: root => root?.read?.() || [] };
})();
