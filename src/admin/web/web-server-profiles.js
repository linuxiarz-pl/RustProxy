"use strict";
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

  const profileFields = [
    ["enabled", "webServicePhpEnabled", "checkbox"],
    ["handler", "webServiceFastCgiHandler", "select"],
    ["endpoint", "webServicePhpEndpoint", "text"],
    ["script_name_prefix", "webServiceFastCgiScriptPrefix", "text"],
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
    handler: "webServiceFastCgiHandlerHelp", script_name_prefix: "webServiceFastCgiScriptPrefixHelp",
    extensions: "phpHintExtensions", pass_authorization: "phpHintPassAuthorization",
    connect_timeout_ms: "phpHintConnectTimeout", request_timeout_ms: "phpHintRequestTimeout",
    max_concurrent_requests: "phpHintConcurrency", max_request_body_bytes: "phpHintBodyLimit",
    max_response_header_bytes: "phpHintHeaderLimit", stderr_log_bytes: "phpHintStderrLimit",
    custom_params: "webServicePhpCustomParamsHelp", php_values: "phpDocsValuesText",
    php_admin_values: "phpHintAdminValues"
  };

  function profileEditor(profile, creating = false) {
    const details = document.createElement("details"); details.className = "card fastcgi-profile-card";
    if (creating) details.open = true;
    const summary = el("summary", undefined, "fastcgi-profile-summary");
    const title = el("span", profile.name || profile.id || t("phpProfileNew"), "fastcgi-profile-title");
    const kindBadge = el("span", "", "fastcgi-profile-handler pill warn");
    const usedBy = creating ? [] : (envelope?.config.web_services || []).filter(service => service.php_profile_id === profile.id).map(service => service.id);
    const usage = el("span", usedBy.length ? t("phpProfileUsedCount").replace("{count}", String(usedBy.length)) : t("webServiceUnused"), usedBy.length ? "pill live" : "pill");
    usage.title = usedBy.join(", ");
    const endpointText = el("span", profile.php?.endpoint || "", "fastcgi-profile-endpoint");
    details.dataset.profileId = profile.id || "";
    summary.append(title, kindBadge, ...(creating ? [] : [usage]), endpointText);
    const editor = document.createElement("form"); editor.className = "vh-grid fastcgi-profile-editor"; editor.noValidate = true;
    const namedInput = (key, value, readonly = false) => {
      const wrapper = el("label", undefined, "fastcgi-profile-identity");
      wrapper.append(el("span", t(key)));
      const input = document.createElement("input"); input.value = value || ""; input.maxLength = key === "phpProfileId" ? 64 : 96;
      input.required = true; input.readOnly = readonly; wrapper.append(input); editor.append(wrapper); return input;
    };
    const nameInput = namedInput("phpProfileName", profile.name);
    const idInput = namedInput("phpProfileId", profile.id);
    window.rustProxyAutoId.attach(idInput, {
      elements: [nameInput],
      taken: () => (envelope?.config.php_fpm_profiles || []).map(item => item.id).filter(id => creating || id !== profile.id),
      original: creating ? null : profile.id, inUse: id => configReferences(id, ["php_profile_id"]), renameKey: "idRenameHelpProfile"
    });
    if (creating && nameInput.value) nameInput.dispatchEvent(new Event("input"));
    idInput.closest("label").append(el("small", t("phpProfileIdHelp"), "fine fastcgi-profile-identity-help"));
    nameInput.closest("label").append(el("small", t("phpProfileNameHelp"), "fine fastcgi-profile-identity-help"));
    const controls = {};
    const phpOnlyWrappers = [];
    const section = key => { const box = el("section", undefined, "vh-wide vh-setting-section fastcgi-profile-section"), heading = el("h3", t(key)), grid = el("div", undefined, "vh-grid"); heading.dataset.i18n = key; box.append(heading, grid); editor.append(box); return { box, grid }; };
    const identitySection = section("phpProfileSectionConnection");
    for (const input of [nameInput, idInput]) identitySection.grid.append(input.closest("label"));
    const sections = { connection: identitySection, limits: section("webServicePhpLimitsSection"), params: section("webServicePhpCustomParams"), php: section("phpProfilePhpOnlySection") };
    const sectionOf = key => ["connect_timeout_ms", "request_timeout_ms", "max_concurrent_requests", "max_request_body_bytes", "max_response_header_bytes", "stderr_log_bytes"].includes(key) ? "limits" : key === "custom_params" ? "params" : ["php_values", "php_admin_values"].includes(key) ? "php" : "connection";
    const phpOnlySection = sections.php.box;
    for (const [key, label, kind, min, max] of profileFields) {
      const toggle = kind === "checkbox";
      const wrapper = toggle ? el("div", undefined, "php-switch-row vh-wide") : el("label");
      if (!toggle && kind === "textarea") wrapper.className = "vh-wide";
      if (key === "php_values" || key === "php_admin_values") {
        wrapper.classList.add("fastcgi-php-only");
        phpOnlyWrappers.push(wrapper);
      }
      const labelEl = toggle ? el("label", undefined, "check php-switch-label") : wrapper;
      const input = document.createElement(kind === "textarea" ? "textarea" : kind === "select" ? "select" : "input");
      if (kind !== "textarea" && kind !== "select") input.type = kind;
      if (kind === "select") {
        for (const [value, label] of [["php_fpm", "PHP-FPM"], ["fcgiwrap", "fcgiwrap (CGI)"], ["fastcgi", "FastCGI responder"]]) {
          const option = el("option", label); option.value = value; input.append(option);
        }
      }
      if (toggle) input.classList.add("switch");
      const caption = el("span", t(label));
      if (toggle) labelEl.append(input, caption); else labelEl.append(caption, input);
      if (toggle) input.checked = profile.php?.[key] === true;
      else if (kind === "textarea") { input.rows = 4; input.maxLength = 65536; input.value = mapLines(profile.php?.[key]); }
      else if (key === "extensions") input.value = (profile.php?.extensions || ["php"]).join(", ");
      else if (key === "handler") input.value = profile.php?.handler || "php_fpm";
      else input.value = profile.php?.[key] ?? "";
      if (kind === "number") { input.min = min; input.max = max; input.step = 1; input.required = true; }
      if (key === "endpoint") { input.required = true; input.maxLength = 512; input.placeholder = "unix:/run/php/php-fpm.sock"; }
      if (key === "script_name_prefix") { input.maxLength = 256; input.placeholder = "/app/cgi-bin"; }
      if (key === "extensions") input.placeholder = "php, cgi, fcgi";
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
      sections[sectionOf(key)].grid.append(wrapper); controls[key] = input;
    }
    const handlerSelector = controls.handler;
    const syncHandler = () => {
      const kind = handlerSelector.value;
      const phpFpm = kind === "php_fpm";
      const caption = { php_fpm: "PHP-FPM", fcgiwrap: "fcgiwrap", fastcgi: "FastCGI" };
      kindBadge.textContent = caption[kind] || "FastCGI";
      for (const wrapper of phpOnlyWrappers) wrapper.hidden = !phpFpm;
      phpOnlySection.hidden = !phpFpm;
      controls.php_values.disabled = !phpFpm;
      controls.php_admin_values.disabled = !phpFpm;
      endpointText.textContent = controls.endpoint.value;
      controls.endpoint.placeholder = kind === "fcgiwrap" ? "unix:/run/fcgiwrap.socket" : kind === "fastcgi" ? "tcp:127.0.0.1:9001" : "unix:/run/php/php-fpm.sock";
      controls.extensions.placeholder = kind === "fcgiwrap" ? "cgi, pl" : kind === "fastcgi" ? "fcgi" : "php, phtml";
    };
    handlerSelector.addEventListener("change", () => {
      const kind = handlerSelector.value;
      if (kind !== "php_fpm" && controls.extensions.value.trim().toLowerCase() === "php") {
        controls.extensions.value = kind === "fcgiwrap" ? "cgi" : "fcgi";
      } else if (kind === "php_fpm" && ["cgi", "fcgi"].includes(controls.extensions.value.trim().toLowerCase())) {
        controls.extensions.value = "php";
      }
      if (kind === "fcgiwrap" && controls.endpoint.value === "unix:/run/php/php-fpm.sock") {
        controls.endpoint.value = "unix:/run/fcgiwrap.socket";
      }
      if (kind === "php_fpm" && controls.endpoint.value === "unix:/run/fcgiwrap.socket") {
        controls.endpoint.value = "unix:/run/php/php-fpm.sock";
      }
      syncHandler();
    });
    syncHandler();
    const actions = el("div", undefined, "form-actions vh-wide");
    const save = el("button", t("apply"), "primary"); save.type = "submit";
    actions.append(save);
    if (!creating) {
      const copy = el("button", t("copyEntry"), "quiet"); copy.type = "button";
      copy.addEventListener("click", () => {
        const clone = structuredClone(profile); clone.id = ""; clone.name = `${profile.name || profile.id} (${t("copySuffix")})`;
        const node = profileEditor(clone, true); $("php-fpm-profiles-list").prepend(node); node.scrollIntoView({ block: "nearest" }); node.querySelector("input")?.focus();
      });
      actions.append(copy);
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
                key === "php_values" || key === "php_admin_values" ?
                  handlerSelector.value === "php_fpm" ? parsePhpValues(controls[key].value) : {} : controls[key].value.trim()
        ]));
        if (php.handler !== "php_fpm") {
          php.php_values = {};
          php.php_admin_values = {};
        }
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
  function openProfiles(focusId = "") {
    renderProfiles();
    $("php-fpm-profiles-dialog").showModal();
    const target = focusId ? [...$("php-fpm-profiles-list").children].find(node => node.dataset.profileId === focusId) : null;
    if (target) { target.open = true; target.scrollIntoView({ block: "nearest" }); }
  }

  return { renderProfiles, openProfiles, refreshProfileSelect };
};
