"use strict";
// Shared profile editor is independent of the Web Service editor. Values are
// never rendered as HTML and saves use the revisioned configuration API.
window.rustProxyPhpProfiles = ({ defaults, mapLines, lines, parseFastCgiParams, parsePhpValues, validatePhpCustomData }) => {
  function refreshProfileSelect(chosen = $("web-service-php-profile").value) {
    const select = $("web-service-php-profile");
    const local = el("option", t("phpProfileLocal")); local.value = "";
    const profiles = (envelope?.config.php_fpm_profiles || []).map(profile => {
      const option = el("option", profile.name || profile.id); option.value = profile.id; return option;
    });
    select.replaceChildren(local, ...profiles);
    select.value = chosen;
  }

  // Use exactly the same validators and FastCGI field semantics for local and
  // shared configuration. None of the profile values are interpolated as HTML.
  const profileFields = [
    ["enabled", "webServicePhpEnabled", "checkbox"],
    ["endpoint", "webServicePhpEndpoint", "text"],
    ["extensions", "webServicePhpExtensions", "text"],
    ["path_info", "webServicePhpPathInfo", "checkbox"],
    ["pass_authorization", "webServicePhpPassAuthorization", "checkbox"],
    ["connect_timeout_ms", "webServicePhpConnectTimeout", "number", 50, 60000],
    ["request_timeout_ms", "webServicePhpRequestTimeout", "number", 100, 3600000],
    ["max_concurrent_requests", "webServicePhpConcurrency", "number", 1, 4096],
    ["max_request_body_bytes", "webServicePhpBodyLimit", "number", 0, 8589934592],
    ["max_response_header_bytes", "webServicePhpHeaderLimit", "number", 4096, 1048576],
    ["stderr_log_bytes", "webServicePhpStderrLimit", "number", 0, 65536],
    ["custom_params", "webServicePhpCustomParams", "textarea"],
    ["php_values", "webServicePhpValues", "textarea"],
    ["php_admin_values", "phpProfileAdminValues", "textarea"],
  ];

  const helpKeys = {
    enabled: "phpHintEnabled", path_info: "phpHintPathInfo", endpoint: "webServicePhpDocsEndpoint",
    extensions: "phpHintExtensions", pass_authorization: "phpHintPassAuthorization",
    connect_timeout_ms: "phpHintConnectTimeout", request_timeout_ms: "phpHintRequestTimeout",
    max_concurrent_requests: "phpHintConcurrency", max_request_body_bytes: "phpHintBodyLimit",
    max_response_header_bytes: "phpHintHeaderLimit", stderr_log_bytes: "phpHintStderrLimit",
    custom_params: "webServicePhpCustomParamsHelp", php_values: "phpDocsValuesText",
    php_admin_values: "phpHintAdminValues"
  };

  function profileEditor(profile, creating = false) {
    const details = document.createElement("details"); details.className = "card";
    if (creating) details.open = true;
    const summary = el("summary", profile.name || profile.id || t("phpProfileNew"));
    const editor = document.createElement("form"); editor.className = "vh-grid"; editor.noValidate = true;
    const namedInput = (key, value, readonly = false) => {
      const wrapper = el("label");
      wrapper.append(el("span", t(key)));
      const input = document.createElement("input"); input.value = value || ""; input.maxLength = key === "phpProfileId" ? 64 : 96;
      input.required = true; input.readOnly = readonly; wrapper.append(input); editor.append(wrapper); return input;
    };
    const idInput = namedInput("phpProfileId", profile.id, !creating);
    const nameInput = namedInput("phpProfileName", profile.name);
    const controls = {};
    for (const [key, label, kind, min, max] of profileFields) {
      const toggle = kind === "checkbox";
      const wrapper = toggle ? el("div", undefined, "php-switch-row vh-wide") : el("label");
      if (!toggle && kind === "textarea") wrapper.className = "vh-wide";
      const labelEl = toggle ? el("label", undefined, "check php-switch-label") : wrapper;
      const input = document.createElement(kind === "textarea" ? "textarea" : "input");
      if (kind !== "textarea") input.type = kind;
      const caption = el("span", t(label));
      if (toggle) labelEl.append(input, caption); else labelEl.append(caption, input);
      if (toggle) input.checked = profile.php?.[key] === true;
      else if (kind === "textarea") { input.rows = 4; input.maxLength = 65536; input.value = mapLines(profile.php?.[key]); }
      else if (key === "extensions") input.value = (profile.php?.extensions || ["php"]).join(", ");
      else input.value = profile.php?.[key] ?? "";
      if (kind === "number") { input.min = min; input.max = max; input.step = 1; input.required = true; }
      if (key === "endpoint") { input.required = true; input.maxLength = 512; input.placeholder = "unix:/run/php/php-fpm.sock"; }
      if (key === "extensions") input.placeholder = "php, phtml";
      if (key === "custom_params") input.placeholder = "APP_ENV = production\nAPP_DEBUG = 0";
      if (key === "php_values") input.placeholder = "memory_limit = 256M\npost_max_size = 64M";
      if (key === "php_admin_values") input.placeholder = "open_basedir = /var/www/webmail/:/tmp/";
      if (toggle) {
        const tip = el("details", undefined, "metric-info php-field-info"), summaryTip = el("summary", "i");
        summaryTip.setAttribute("aria-label", t(helpKeys[key]));
        const popover = el("div", undefined, "metric-info-popover");
        popover.append(el("p", t(helpKeys[key]), "fine")); tip.append(summaryTip, popover);
        wrapper.append(labelEl, tip);
      } else {
        const hint = el("small", t(helpKeys[key]), "fine");
        labelEl.append(hint);
      }
      editor.append(wrapper); controls[key] = input;
    }
    const actions = el("div", undefined, "form-actions vh-wide");
    const save = el("button", t("apply"), "primary"); save.type = "submit";
    actions.append(save);
    if (!creating) {
      const remove = el("button", t("remove"), "quiet"); remove.type = "button";
      remove.addEventListener("click", async () => {
        const used = (envelope?.config.web_services || []).filter(service => service.php_profile_id === profile.id).map(service => service.id);
        if (used.length) return toast(`${t("phpProfileInUse")}: ${used.join(", ")}`, true);
        if (!(await appConfirm(t("phpProfileDelete"), { danger: true }))) return;
        const next = (envelope.config.php_fpm_profiles || []).filter(item => item.id !== profile.id);
        if (await saveSection("php-fpm-profiles", next)) { refreshProfileSelect(); renderProfiles(); }
      });
      actions.append(remove);
    }
    editor.append(actions);
    editor.addEventListener("submit", async event => {
      event.preventDefault();
      try {
        const id = idInput.value.trim(), name = nameInput.value.trim();
        if (!/^[A-Za-z0-9_-]{1,64}$/.test(id) || !name || name.length > 96) throw new Error(t("phpProfileInvalid"));
        for (const input of Object.values(controls)) if (!input.checkValidity()) throw new Error(t("phpProfileInvalid"));
        const php = Object.fromEntries(profileFields.map(([key, , kind]) => [key,
          kind === "checkbox" ? controls[key].checked : kind === "number" ? Number(controls[key].value) :
          key === "extensions" ? lines(controls[key].value).map(item => item.replace(/^\./, "").toLowerCase()) :
          key === "custom_params" ? parseFastCgiParams(controls[key].value) :
          key === "php_values" || key === "php_admin_values" ? parsePhpValues(controls[key].value) : controls[key].value.trim()
        ]));
        validatePhpCustomData(php.custom_params, php.php_values, php.php_admin_values);
        const next = structuredClone(envelope.config.php_fpm_profiles || []);
        if (next.some(item => item.id === id && (creating || item.id !== profile.id))) throw new Error(t("phpProfileDuplicate"));
        const position = next.findIndex(item => item.id === profile.id);
        if (!creating && position >= 0) next[position] = { id, name, php }; else next.push({ id, name, php });
        if (await saveSection("php-fpm-profiles", next)) { refreshProfileSelect(); renderProfiles(); }
      } catch (error) { toast(error.message, true); }
    });
    details.append(summary, editor);
    return details;
  }

  function renderProfiles(addNew = false) {
    const profiles = envelope?.config.php_fpm_profiles || [];
    const list = profiles.map(item => profileEditor(item));
    if (addNew) list.unshift(profileEditor({ id: "", name: "", php: defaults().php }, true));
    $("php-fpm-profiles-list").replaceChildren(...list);
  }
  function openProfiles() {
    renderProfiles();
    $("php-fpm-profiles-dialog").showModal();
  }

  return { renderProfiles, openProfiles, refreshProfileSelect };
};
