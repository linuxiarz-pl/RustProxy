"use strict";
// Per-member health editor shares the vhost form state from core.js.
  // Starting a custom override should copy the CURRENT shared policy once,
  // rather than surprising the operator with unrelated hardcoded defaults.
  function inheritBackendHealthInputs(panel) {
    for (const [local, shared] of [
      ["member-health-mode", "health-mode"], ["member-health-path", "health-path"],
      ["member-health-host", "health-host"], ["member-health-interval", "interval"],
      ["member-health-timeout", "timeout"], ["member-health-slow", "slow"],
      ["member-health-fall", "fall"], ["member-health-rise", "rise"],
      ["member-health-min", "status-min"], ["member-health-max", "status-max"]
    ]) {
      const source = read(shared), target = read(local, panel);
      if (source && target) target.value = source.value;
    }
  }
  function backendHealthEditor(parent, members) {
    const section = el("section", undefined, "vh-wide vh-backend-health-editor");
    section.append(text("h3", "backendHealthPerBackend"));
    note(section, "backendHealthSelectionHelp");
    const selection = field(section, "health-backend-select", "backendHealthSelect", "", "select");
    const empty = note(section, "backendHealthNoEnabled");
    const panels = el("div", undefined, "vh-health-member-panels"); section.append(panels); parent.append(section);
    let active = null, eligible = [];
    const refresh = () => {
      eligible = [...members.children].filter(row => row.memberHealthEnabled.checked);
      if (!eligible.includes(active)) active = eligible[0] || null;
      selection.replaceChildren(...eligible.map((row, index) => {
        const id = str("member-id", row) || t("backend");
        const address = str("member-url", row);
        const option = el("option", address ? `${id} — ${address}` : id);
        option.value = String(index); return option;
      }));
      selection.value = active ? String(eligible.indexOf(active)) : "";
      selection.disabled = eligible.length === 0;
      empty.hidden = eligible.length !== 0;
      panels.replaceChildren(...[...members.children].map(row => row.memberHealthPanel));
      for (const row of members.children) row.memberHealthPanel.hidden = row !== active;
    };
    selection.addEventListener("change", () => { active = eligible[Number(selection.value)] || null; refresh(); });
    refresh();
    return { refresh, reveal(row) { if (eligible.includes(row)) { active = row; refresh(); } } };
  }
