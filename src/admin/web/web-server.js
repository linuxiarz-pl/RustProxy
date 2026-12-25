"use strict";
(() => {
  let editing = null, dirty = false;
  let htaccessWarnings = {}, htaccessWarningsRevision = null, htaccessWarningsLoading = false;
  const form = $("web-service-form"), dialog = $("web-service-dialog");
  function syncRootPermissions() {
    window.rustProxyPermissions?.render($("web-service-permissions"), { kind: "web", paths: [$("web-service-root").value] });
  }
  const lines = value => value.split(/[\n,]+/).map(item => item.trim()).filter(Boolean);
  const strictLines = value => value.split(/\n+/).map(item => item.trim()).filter(Boolean);
  const mimeLines = value => Object.entries(value || {}).map(([extension, mime]) => `${extension} = ${mime}`).join("\n");
  const mapLines = value => Object.entries(value || {}).map(([name, item]) => `${name} = ${item}`).join("\n");
  const cacheLines = value => (value || []).map(rule => `${rule.matcher} = ${rule.cache_control}`).join("\n");
  const rewriteLines = value => (value || []).map(rule => `${rule.pattern} => ${rule.status ? `${rule.status}:` : ""}${rule.replacement}`).join("\n");
  const staticCacheRules = () => [
    { matcher: "ext:html", cache_control: "no-cache" },
    { matcher: "ext:htm", cache_control: "no-cache" },
    { matcher: "ext:css", cache_control: "public, max-age=604800" },
    { matcher: "ext:js", cache_control: "public, max-age=604800" },
    { matcher: "ext:mjs", cache_control: "public, max-age=604800" },
    { matcher: "mime:image/", cache_control: "public, max-age=2592000" },
    { matcher: "mime:font/", cache_control: "public, max-age=2592000" },
  ];
  const phpFrontController = () => ["$uri", "$uri/", "/index.php?$query_string"];
  const presetHints = {
    static: "webServicePresetHintStatic", spa: "webServicePresetHintSpa", php_generic: "webServicePresetHintPhpGeneric",
    wordpress: "webServicePresetHintWordpress", drupal: "webServicePresetHintDrupal", laravel: "webServicePresetHintLaravel",
    symfony: "webServicePresetHintSymfony", joomla: "webServicePresetHintJoomla", prestashop: "webServicePresetHintPrestashop",
    downloads: "webServicePresetHintDownloads"
  };

  function parseMimeTypes(value) {
    const result = {};
    for (const line of strictLines(value)) {
      const match = line.match(/^\.?([A-Za-z0-9_-]{1,32})\s*=\s*(.+)$/);
      if (!match) throw new Error(t("webServiceMimeInvalid"));
      const extension = match[1].toLowerCase(), mime = match[2].trim();
      if (!mime || Object.hasOwn(result, extension)) throw new Error(t("webServiceMimeInvalid"));
      result[extension] = mime;
    }
    return result;
  }

  function parseKeyValueLines(value, errorKey, normalizeKey = key => key) {
    const result = {};
    for (const line of strictLines(value)) {
      const split = line.indexOf("=");
      if (split <= 0) throw new Error(t(errorKey));
      const key = normalizeKey(line.slice(0, split).trim()), item = line.slice(split + 1).trim();
      if (!key || !item || Object.hasOwn(result, key)) throw new Error(t(errorKey));
      result[key] = item;
    }
    return result;
  }

  const reservedFastCgiParams = new Set([
    "REQUEST_METHOD", "SCRIPT_FILENAME", "SCRIPT_NAME", "QUERY_STRING", "REQUEST_URI", "DOCUMENT_ROOT",
    "SERVER_PROTOCOL", "SERVER_NAME", "SERVER_PORT", "REMOTE_ADDR", "REMOTE_PORT", "REMOTE_USER", "AUTH_USER", "HTTPS",
    "GATEWAY_INTERFACE", "SERVER_SOFTWARE", "REDIRECT_STATUS", "CONTENT_TYPE", "CONTENT_LENGTH",
    "PATH_INFO", "PATH_TRANSLATED", "PHP_VALUE", "PHP_ADMIN_VALUE"
  ]);

  function parseFastCgiParams(value) {
    const result = parseKeyValueLines(value, "webServicePhpCustomParamsInvalid", key => key.toUpperCase());
    const entries = Object.entries(result);
    if (entries.length > 64) throw new Error(t("webServicePhpCustomParamsInvalid"));
    for (const [name, item] of entries) {
      if (!/^[A-Z][A-Z0-9_]{0,63}$/.test(name) || name.startsWith("HTTP_") || reservedFastCgiParams.has(name) || item.length > 8192 || /[\x00-\x1f\x7f]/.test(item)) {
        throw new Error(t("webServicePhpCustomParamsInvalid"));
      }
    }
    return result;
  }

  function parsePhpValues(value) {
    const result = parseKeyValueLines(value, "webServicePhpValuesInvalid", key => key.toLowerCase());
    const entries = Object.entries(result);
    if (entries.length > 64) throw new Error(t("webServicePhpValuesInvalid"));
    for (const [name, item] of entries) {
      if (!/^[a-z0-9_.-]{1,64}$/.test(name) || item.length > 8192 || /[\x00-\x1f\x7f]/.test(item)) {
        throw new Error(t("webServicePhpValuesInvalid"));
      }
    }
    return result;
  }

  function validatePhpCustomData(customParams, phpValues, phpAdminValues = {}) {
    if (Object.keys(phpValues).some(name => Object.hasOwn(phpAdminValues, name))) throw new Error(t("webServicePhpValuesInvalid"));
    const size = [...Object.entries(customParams), ...Object.entries(phpValues), ...Object.entries(phpAdminValues)]
      .reduce((total, [name, value]) => total + name.length + value.length + 2, 0);
    if (size > 128 * 1024) throw new Error(t("webServicePhpCustomDataTooLarge"));
  }

  function parseCacheRules(value) {
    const result = [];
    for (const line of strictLines(value)) {
      const split = line.indexOf("=");
      if (split <= 0) throw new Error(t("webServiceCacheRulesInvalid"));
      const matcher = line.slice(0, split).trim().toLowerCase(), cache_control = line.slice(split + 1).trim();
      if (!/^(?:ext:[A-Za-z0-9_-]{1,32}|mime:.+)$/.test(matcher) || !cache_control) throw new Error(t("webServiceCacheRulesInvalid"));
      result.push({ matcher, cache_control });
    }
    return result;
  }

  function parseRewrites(value) {
    const result = [];
    for (const line of strictLines(value)) {
      const split = line.indexOf("=>");
      if (split <= 0) throw new Error(t("webServiceRewritesInvalid"));
      const pattern = line.slice(0, split).trim();
      let replacement = line.slice(split + 2).trim(), status = null;
      const redirect = replacement.match(/^(301|302|307|308):(\/.*)$/);
      if (redirect) { status = Number(redirect[1]); replacement = redirect[2]; }
      if (!pattern || !replacement.startsWith("/")) throw new Error(t("webServiceRewritesInvalid"));
      result.push({ pattern, replacement, status });
    }
    return result;
  }

  const tabDefinitions = [
    ["general", "webServiceTabGeneral"],
    ["routing", "webServiceTabRouting"],
    ["php", "webServiceTabPhp"],
    ["htaccess", "webServiceTabHtaccess"],
    ["cache", "webServiceTabCacheHeaders"],
    ["delivery", "webServiceTabDelivery"],
    ["mime", "webServiceTabMime"],
    ["security", "webServiceTabSecurity"],
  ];

  function activateTab(name) {
    document.querySelectorAll("#web-service-tabs button").forEach(button => {
      const active = button.dataset.tab === name;
      button.classList.toggle("active", active);
      button.setAttribute("aria-pressed", String(active));
      button.setAttribute("aria-selected", String(active));
      button.tabIndex = active ? 0 : -1;
    });
    document.querySelectorAll("[data-web-service-page]").forEach(page => { page.hidden = page.dataset.webServicePage !== name; });
  }

  function initTabs() {
    const tabs = $("web-service-tabs");
    tabs.replaceChildren();
    tabs.setAttribute("role", "tablist");
    for (const [name, key] of tabDefinitions) {
      const button = el("button", t(key), "quiet");
      button.type = "button";
      button.dataset.tab = name;
      button.dataset.i18n = key;
      button.setAttribute("role", "tab");
      button.addEventListener("click", () => activateTab(name));
      button.addEventListener("keydown", event => {
        const buttons = [...tabs.querySelectorAll("button")], index = buttons.indexOf(button); let next;
        if (event.key === "ArrowRight" || event.key === "ArrowDown") next = (index + 1) % buttons.length;
        else if (event.key === "ArrowLeft" || event.key === "ArrowUp") next = (index + buttons.length - 1) % buttons.length;
        else if (event.key === "Home") next = 0; else if (event.key === "End") next = buttons.length - 1; else return;
        event.preventDefault(); activateTab(buttons[next].dataset.tab); buttons[next].focus();
      });
      tabs.append(button);
    }
    activateTab("general");
  }

  const { renderProfiles, openProfiles, refreshProfileSelect } = window.rustProxyPhpProfiles({
    defaults, mapLines, lines, parseFastCgiParams, parsePhpValues, validatePhpCustomData
  });

  function choiceCard(group, value, titleKey, helpKey) {
    const label = el("label", undefined, "vh-www-choice"), input = document.createElement("input"), copy = el("span", undefined, "vh-www-choice-copy");
    input.type = "radio"; input.name = group; input.value = value;
    const title = el("strong", t(titleKey)); title.dataset.i18n = titleKey; const help = el("span", t(helpKey), "fine"); help.dataset.i18n = helpKey;
    copy.append(title, help); label.append(input, copy); return label;
  }
  const PHP_APPS = ["php_generic", "wordpress", "drupal", "laravel", "symfony", "joomla", "prestashop"];
  const kindOf = preset => PHP_APPS.includes(preset) ? "php" : ["static", "spa", "downloads"].includes(preset) ? preset : "custom";
  const kindChoices = [["static", "webServiceKindStatic", "webServiceKindStaticHelp"], ["spa", "webServicePresetSpa", "webServiceKindSpaHelp"], ["php", "webServiceKindPhp", "webServiceKindPhpHelp"], ["downloads", "webServicePresetDownloads", "webServiceKindDownloadsHelp"], ["custom", "webServicePresetCustom", "webServiceKindCustomHelp"]];
  $("web-service-kinds").replaceChildren(...kindChoices.map(([value, titleKey, helpKey]) => choiceCard("web-service-kind", value, titleKey, helpKey)));
  const phpApp = el("select", undefined, "web-service-php-app"); phpApp.setAttribute("aria-label", "PHP");
  for (const value of PHP_APPS) { const source = $("web-service-preset").querySelector(`option[value="${value}"]`); const option = el("option", source?.textContent.trim() || value); option.value = value; if (source?.dataset.i18n) option.dataset.i18n = source.dataset.i18n; phpApp.append(option); }
  $("web-service-kinds").querySelector('input[value="php"]').closest("label").querySelector(".vh-www-choice-copy").append(phpApp);
  function syncKinds() {
    const preset = $("web-service-preset").value, kind = kindOf(preset);
    for (const input of document.querySelectorAll('#web-service-kinds input[name="web-service-kind"]')) { input.checked = input.value === kind; input.closest("label").classList.toggle("is-selected", input.checked); }
    if (PHP_APPS.includes(preset)) phpApp.value = preset;
  }
  function kindChanged(value) {
    $("web-service-preset").value = value === "php" ? phpApp.value : value;
    syncKinds(); presetChanged();
  }
  $("web-service-kinds").addEventListener("change", event => {
    if (event.target === phpApp) { if (document.querySelector('#web-service-kinds input[value="php"]').checked) kindChanged("php"); return; }
    if (event.target.name === "web-service-kind") kindChanged(event.target.value);
  });
  $("web-service-preset-field").hidden = true;

  const phpSources = $("web-service-php-sources");
  phpSources.replaceChildren(choiceCard("web-service-php-source", "profile", "phpSourceProfile", "phpSourceProfileHelp"), choiceCard("web-service-php-source", "local", "phpSourceLocal", "phpSourceLocalHelp"));
  const phpLocalOnly = () => [
    $("web-service-php-enabled").closest(".php-switch-row"), $("web-service-php-handler").closest("label"), $("web-service-php-script-prefix").closest("label"),
    $("web-service-php-endpoint").closest("label"), $("web-service-php-extensions").closest("label"),
    ...[...document.querySelectorAll('[data-web-service-page="php"] > section')].slice(1)
  ];
  function syncPhpSource() {
    const select = $("web-service-php-profile"), attached = !!select.value, profiles = envelope?.config.php_fpm_profiles || [];
    const profileChoice = phpSources.querySelector('input[value="profile"]');
    profileChoice.disabled = !profiles.length && !attached; profileChoice.closest("label").classList.toggle("is-disabled", profileChoice.disabled);
    for (const input of phpSources.querySelectorAll("input")) { input.checked = input.value === (attached ? "profile" : "local"); input.closest("label").classList.toggle("is-selected", input.checked); }
    $("web-service-php-profile-field").hidden = !attached;
    for (const node of phpLocalOnly()) if (node) node.hidden = attached;
    const profile = attached ? profiles.find(item => item.id === select.value) : null, summary = $("web-service-php-profile-summary");
    summary.hidden = !profile; $("web-service-php-profile-edit").hidden = !profile;
    if (profile) {
      const php = profile.php || {}, handler = { php_fpm: "PHP-FPM", fcgiwrap: "fcgiwrap", fastcgi: "FastCGI" }[php.handler || "php_fpm"] || "FastCGI";
      const items = [["webServiceFastCgiHandler", php.enabled ? handler : `${handler} / ${t("notEnabled")}`], ["webServicePhpEndpoint", php.endpoint || "-"], ["webServicePhpExtensions", (php.extensions || []).join(", ") || "-"],
      ["webServicePhpLimitsSection", `${php.connect_timeout_ms ?? 1000} / ${php.request_timeout_ms ?? 30000} ms / ${php.max_concurrent_requests ?? 64}`], ["webServiceUsedBy", (envelope?.config.web_services || []).filter(item => item.php_profile_id === profile.id).map(item => item.id).join(", ") || "-"]];
      summary.replaceChildren(...items.map(([key, value]) => { const item = el("div", undefined, "vhost-detail"); item.append(el("span", t(key), "small-label"), el("b", value)); return item; }));
    }
  }
  phpSources.addEventListener("change", event => {
    if (event.target.name !== "web-service-php-source") return;
    const select = $("web-service-php-profile");
    if (event.target.value === "local") select.value = "";
    else if (!select.value) select.value = (envelope?.config.php_fpm_profiles || [])[0]?.id || "";
    dirty = true; syncPhp();
  });

  function syncPhp() {
    const attached = !!$("web-service-php-profile").value;
    const enabled = $("web-service-php-enabled").checked;
    $("web-service-php-enabled").disabled = attached;
    const selectedProfile = attached
      ? (envelope?.config.php_fpm_profiles || []).find(profile => profile.id === $("web-service-php-profile").value)
      : null;
    const phpFpm = (selectedProfile?.php?.handler || $("web-service-php-handler").value) === "php_fpm";
    for (const item of document.querySelectorAll(".fastcgi-php-only-local")) item.hidden = !phpFpm;
    $("web-service-php-values").disabled = !enabled || attached || !phpFpm;
    $("web-service-php-admin-values").disabled = !enabled || attached || !phpFpm;

    for (const id of [
      "web-service-php-endpoint", "web-service-php-handler", "web-service-php-script-prefix",
      "web-service-php-extensions", "web-service-php-connect-timeout",
      "web-service-php-request-timeout", "web-service-php-concurrency", "web-service-php-pass-authorization",
      "web-service-php-path-info",
      "web-service-php-body-limit", "web-service-php-header-limit", "web-service-php-stderr-limit",
      "web-service-php-custom-params"
    ]) $(id).disabled = !enabled || attached;
    syncPhpSource();
  }

  function syncCompression() {
    const disabled = $("web-service-compression").value === "off";
    $("web-service-compression-options").hidden = disabled;
    for (const name of ["zstd", "br", "gzip", "deflate"]) $(`web-service-compression-${name}`).disabled = disabled;
  }

  function syncPrecompressed() {
    const enabled = $("web-service-precompressed").checked;
    $("web-service-precompressed-br").disabled = !enabled;
    $("web-service-precompressed-gzip").disabled = !enabled;
  }

  function syncHtaccess() {
    const enabled = $("web-service-htaccess-enabled").checked;
    for (const id of ["web-service-htaccess-filename", "web-service-htaccess-recursive", "web-service-htaccess-strict"]) $(id).disabled = !enabled;
  }

  const sourceId = source => source?.type === "web_server" ? source.web_service_id : null;
  function usage(id) {
    const uses = [];
    for (const vhost of envelope?.config.vhosts || []) {
      if (sourceId(vhost.source) === id) uses.push(vhost.id);
      for (const route of vhost.routes || []) if (!route.response && sourceId(route.source) === id) uses.push(`${vhost.id}/${route.id}`);
    }
    return uses;
  }

  function defaults() {
    return {
      id: "", name: "", document_root: "", index: ["index.html", "index.htm"], directory_listing: false, sendfile: "off", file_cache: "auto",
      mime_types: {}, default_mime_type: "application/octet-stream", cache_control: null, cache_rules: [], response_headers: {},
      try_files: [], rewrites: [], compression: { enabled: null, gzip: null, br: null, zstd: null, deflate: null }, precompressed: { enabled: false, brotli: true, gzip: true }, download_extensions: [],
      symlink_policy: "deny", php_profile_id: null, php: {
        enabled: false, path_info: false, extensions: ["php"], endpoint: "unix:/run/php/php-fpm.sock",
        handler: "php_fpm", script_name_prefix: "", connect_timeout_ms: 1000,
        request_timeout_ms: 30000, max_concurrent_requests: 64, pass_authorization: true, max_request_body_bytes: 0,
        max_response_header_bytes: 65536, stderr_log_bytes: 4096, custom_params: {}, php_values: {}, php_admin_values: {}
      },
      htaccess: { enabled: false, filename: ".htaccess", scan_subdirectories: true, strict: false },
      hardening: { block_common_attacks: false, strip_unnecessary_headers: false }
    };
  }

  function presetConfig(name) {
    const item = defaults();
    item.precompressed.enabled = true;
    item.cache_rules = staticCacheRules();
    if (name === "static") return item;
    if (name === "spa") { item.index = ["index.html"]; item.try_files = ["$uri", "/index.html"]; return item; }
    if (name === "downloads") {
      item.index = []; item.directory_listing = true; item.cache_control = "public, max-age=3600"; item.cache_rules = [];
      item.precompressed.enabled = false; item.download_extensions = ["zip", "7z", "tar", "gz", "tgz", "bz2", "xz", "pdf", "iso"]; return item;
    }
    item.index = ["index.php", "index.html", "index.htm"];
    item.php.enabled = true;
    item.php.extensions = ["php"];
    if (name === "php_generic") { item.try_files = ["$uri", "$uri/", "=404"]; return item; }
    if (["wordpress", "drupal", "laravel", "symfony", "joomla", "prestashop"].includes(name)) {
      item.try_files = phpFrontController();
      return item;
    }
    return null;
  }

  function populateSettings(item) {
    $("web-service-index").value = (item.index || []).join("\n");
    $("web-service-listing").checked = item.directory_listing === true;
    $("web-service-sendfile").value = item.sendfile === "auto" ? "auto" : "off";
    $("web-service-file-cache").value = item.file_cache === "off" ? "off" : "auto";
    $("web-service-try-files").value = (item.try_files || []).join("\n");
    $("web-service-rewrites").value = rewriteLines(item.rewrites);
    $("web-service-mime-types").value = mimeLines(item.mime_types);
    $("web-service-default-mime").value = item.default_mime_type || "application/octet-stream";
    $("web-service-cache-control").value = item.cache_control || "";
    $("web-service-cache-rules").value = cacheLines(item.cache_rules);
    $("web-service-response-headers").value = mapLines(item.response_headers);
    $("web-service-compression").value = item.compression?.enabled === true ? "on" : item.compression?.enabled === false ? "off" : "";
    for (const name of ["zstd", "br", "gzip", "deflate"]) $(`web-service-compression-${name}`).value = item.compression?.[name] === true ? "on" : item.compression?.[name] === false ? "off" : "";
    $("web-service-precompressed").checked = item.precompressed?.enabled === true;
    $("web-service-precompressed-br").checked = item.precompressed?.brotli !== false;
    $("web-service-precompressed-gzip").checked = item.precompressed?.gzip !== false;
    $("web-service-download-extensions").value = (item.download_extensions || []).join("\n");
    $("web-service-accel-redirect").checked = item.accel_redirect === true;
    $("web-service-internal-locations").value = (item.internal_locations || []).map(location => location.alias ? `${location.prefix} ${location.alias}` : location.prefix).join("\n");
    refreshProfileSelect(item.php_profile_id || "");
    $("web-service-php-enabled").checked = item.php?.enabled === true;
    $("web-service-php-path-info").checked = item.php?.path_info === true;
    $("web-service-php-endpoint").value = item.php?.endpoint || "unix:/run/php/php-fpm.sock";
    $("web-service-php-handler").value = ["php_fpm", "fcgiwrap", "fastcgi"].includes(item.php?.handler) ? item.php.handler : "php_fpm";
    $("web-service-php-script-prefix").value = item.php?.script_name_prefix || "";
    $("web-service-php-extensions").value = (item.php?.extensions || ["php"]).join(", ");
    $("web-service-php-connect-timeout").value = item.php?.connect_timeout_ms ?? 1000;
    $("web-service-php-request-timeout").value = item.php?.request_timeout_ms ?? 30000;
    $("web-service-php-concurrency").value = item.php?.max_concurrent_requests ?? 64;
    $("web-service-php-pass-authorization").checked = item.php?.pass_authorization !== false;
    $("web-service-php-body-limit").value = item.php?.max_request_body_bytes ?? 0;
    $("web-service-php-header-limit").value = item.php?.max_response_header_bytes ?? 65536;
    $("web-service-php-stderr-limit").value = item.php?.stderr_log_bytes ?? 4096;
    $("web-service-php-custom-params").value = mapLines(item.php?.custom_params);
    $("web-service-php-values").value = mapLines(item.php?.php_values);
    $("web-service-php-admin-values").value = mapLines(item.php?.php_admin_values);
    $("web-service-symlink-policy").value = item.symlink_policy || "deny";
    $("web-service-htaccess-enabled").checked = item.htaccess?.enabled === true;
    $("web-service-htaccess-filename").value = item.htaccess?.filename || ".htaccess";
    $("web-service-htaccess-recursive").checked = item.htaccess?.scan_subdirectories !== false;
    $("web-service-htaccess-strict").checked = item.htaccess?.strict === true;
    $("web-service-hardening-attacks").checked = item.hardening?.block_common_attacks === true;
    $("web-service-hardening-headers").checked = item.hardening?.strip_unnecessary_headers === true;
    syncPhp();
    syncCompression();
    syncPrecompressed();
    syncHtaccess();
    syncRootPermissions();
  }

  function updatePresetSummary() {
    const key = presetHints[$("web-service-preset").value];
    $("web-service-preset-summary").textContent = key ? t(key) : t("webServicePresetHelp");
  }

  function applyPreset() {
    try {
      const preset = presetConfig($("web-service-preset").value);
      if (!preset) { toast(t("webServicePresetChoose"), true); return; }
      preset.php.endpoint = $("web-service-php-endpoint").value.trim() || preset.php.endpoint;
      preset.php.connect_timeout_ms = Number($("web-service-php-connect-timeout").value || preset.php.connect_timeout_ms);
      preset.php.request_timeout_ms = Number($("web-service-php-request-timeout").value || preset.php.request_timeout_ms);
      preset.php.max_concurrent_requests = Number($("web-service-php-concurrency").value || preset.php.max_concurrent_requests);
      preset.php.pass_authorization = $("web-service-php-pass-authorization").checked;
      preset.php.path_info = $("web-service-php-path-info").checked;
      preset.php.max_request_body_bytes = Number($("web-service-php-body-limit").value || 0);
      preset.php.max_response_header_bytes = Number($("web-service-php-header-limit").value || preset.php.max_response_header_bytes);
      preset.php.stderr_log_bytes = Number($("web-service-php-stderr-limit").value || 0);
      preset.php.custom_params = parseFastCgiParams($("web-service-php-custom-params").value);
      preset.php.php_values = parsePhpValues($("web-service-php-values").value);
      preset.php.php_admin_values = parsePhpValues($("web-service-php-admin-values").value);
      validatePhpCustomData(preset.php.custom_params, preset.php.php_values, preset.php.php_admin_values);
      preset.hardening.block_common_attacks = $("web-service-hardening-attacks").checked;
      preset.hardening.strip_unnecessary_headers = $("web-service-hardening-headers").checked;
      populateSettings(preset);
      updatePresetSummary(); dirty = true;
      toast(t("webServicePresetApplied"));
    } catch (error) {
      toast(error.message, true);
    }
  }

  function presetChanged() {
    updatePresetSummary(); syncKinds();
    if ($("web-service-preset").value !== "custom") applyPreset();
  }

  function open(value = null) {
    const item = Object.assign(defaults(), structuredClone(value || {}));
    item.compression = Object.assign(defaults().compression, item.compression || {});
    item.precompressed = Object.assign(defaults().precompressed, item.precompressed || {});
    item.php = Object.assign(defaults().php, item.php || {});
    item.htaccess = Object.assign(defaults().htaccess, item.htaccess || {});
    item.hardening = Object.assign(defaults().hardening, item.hardening || {});
    editing = value?.id || null;
    $("web-service-id").value = item.id || "";
    $("web-service-id").readOnly = false;
    $("web-service-name").value = item.name || "";
    window.rustProxyAutoId.attach($("web-service-id"), { elements: [$("web-service-name")], taken: () => (envelope?.config.web_services || []).map(value => value.id).filter(value => value !== editing), original: editing || null, inUse: id => configReferences(id, ["web_service_id"]), renameKey: "idRenameHelpWebService" });
    $("web-service-root").value = item.document_root || "";
    populateSettings(item);
    $("web-service-preset").value = "custom";
    updatePresetSummary(); syncKinds();
    $("web-service-editing").textContent = t(editing ? "vhEditLabel" : "vhNewLabel");
    activateTab("general"); dirty = false;
    dialog.showModal();
  }

  function clearEditor() { editing = null; dirty = false; form.reset(); syncRootPermissions(); if (dialog.open) dialog.close(); }
  function suspendDraft() {
    const activeTab = $("web-service-tabs").querySelector("button.active")?.dataset.tab || "general";
    const state = { editing, activeTab, label: $("web-service-editing").textContent, controls: window.rustProxyDrafts.captureControls(form) };
    const title = $("web-service-id").value.trim() || $("web-service-name").value.trim() || editing || t("draftUntitled");
    editing = null; dirty = false; form.reset(); syncRootPermissions(); dialog.close(); return { title, state };
  }
  function restoreDraft(state) {
    const saved = state.editing ? (envelope?.config.web_services || []).find(item => item.id === state.editing) : null;
    open(saved ? structuredClone(saved) : (state.editing ? { id: state.editing } : null));
    window.rustProxyDrafts.restoreControls(form, state.controls); editing = state.editing; $("web-service-editing").textContent = state.label;
    syncPhp(); syncPrecompressed(); syncHtaccess(); syncRootPermissions(); updatePresetSummary(); syncKinds(); activateTab(state.activeTab || "general"); dirty = true;
  }
  function closeEditor() { if (dirty) return window.rustProxyDrafts.dock("web-server"); clearEditor(); return true; }

  async function loadHtaccessWarnings() {
    if (htaccessWarningsLoading || !envelope || !authenticated) return;
    htaccessWarningsLoading = true;
    try {
      const result = await api("/api/web-services/htaccess-warnings");
      if (!envelope || result.revision !== envelope.revision) return;
      htaccessWarnings = result.services || {};
      htaccessWarningsRevision = result.revision;
      if (currentPanel === "web-server") render();
    } catch { }
    finally { htaccessWarningsLoading = false; }
  }

  function render() {
    syncRootPermissions();
    if (!envelope) return;
    if (htaccessWarningsRevision !== envelope.revision && !htaccessWarningsLoading) void loadHtaccessWarnings();
    const query = ($("web-service-search")?.value || "").trim().toLowerCase();
    const services = (envelope.config.web_services || []).filter(service => !query || [service.id, service.name, service.document_root].join(" ").toLowerCase().includes(query));
    const cards = services.map(service => {
      const box = el("article", undefined, "vhost-card");
      const head = el("div", undefined, "vhost-card-head"), identity = el("div", undefined, "vhost-card-identity");
      const title = el("div", undefined, "vhost-title-line"), used = usage(service.id);
      const profile = service.php_profile_id ? (envelope.config.php_fpm_profiles || []).find(item => item.id === service.php_profile_id) : null;
      const php = profile ? profile.php : service.php, handler = { php_fpm: "PHP-FPM", fcgiwrap: "fcgiwrap", fastcgi: "FastCGI" }[php?.handler || "php_fpm"] || "FastCGI";
      const kind = php?.enabled ? (profile ? `${handler}: ${profile.name || profile.id}` : handler) : t("webServiceKindStatic");
      title.append(el("strong", service.name || service.id, "entity-title"), el("span", t(used.length ? "webServiceUsed" : "webServiceUnused"), used.length ? "pill live" : "pill"), el("span", kind, php?.enabled ? "pill warn" : "pill"));
      identity.append(title, el("div", `${service.id} / ${service.document_root}`, "vhost-hosts"));
      const actions = el("div", undefined, "entity-actions");
      const edit = el("button", t("edit"), "quiet"); edit.type = "button"; edit.addEventListener("click", () => { window.rustProxyDrafts.prepare(); open(structuredClone(service)); });
      const copy = el("button", t("copyEntry"), "quiet"); copy.type = "button"; copy.addEventListener("click", () => { window.rustProxyDrafts.prepare(); const clone = structuredClone(service); clone.id = ""; clone.name = `${service.name || service.id} (${t("copySuffix")})`; open(clone); $("web-service-name").dispatchEvent(new Event("input", { bubbles: true })); });
      const remove = el("button", t("remove"), "quiet"); remove.type = "button"; remove.addEventListener("click", async () => {
        const used = usage(service.id);
        if (used.length) { toast(`${t("webServiceInUse")}: ${used.join(", ")}`, true); return; }
        if (!(await appConfirm(t("webServiceDelete"), { danger: true }))) return;
        const next = (envelope.config.web_services || []).filter(item => item.id !== service.id);
        if (await saveSection("web-services", next)) render();
      });
      actions.append(edit, copy, remove); head.append(identity, actions); box.append(head);
      const details = el("div", undefined, "vhost-detail-strip");
      const join = parts => parts.filter(Boolean).join(" / ") || "-";
      const tryFiles = service.try_files || [];
      const warningsCount = htaccessWarningsRevision === envelope.revision ? (htaccessWarnings[service.id]?.warnings || []).length : 0;
      const detailItems = [
        ["webServiceCardFastCgi", php?.enabled ? join([php.endpoint, (php.extensions || []).join(", ")]) : "-"],
        ["webServiceCardIndex", join([(service.index || []).join(", ") || t("webServiceNoIndex"), tryFiles.length ? `try_files / ${tryFiles[tryFiles.length - 1]}` : "", service.directory_listing ? t("webServiceDirectoryListing") : ""])],
        ["webServiceTabHtaccess", service.htaccess?.enabled ? join([t("enabled"), warningsCount ? `${warningsCount} ${t("webServiceCardWarnings")}` : ""]) : "-"],
        ["webServiceCardDelivery", join([service.compression?.enabled === true ? `${t("webServiceCompression")}: ${t("enabled")}` : service.compression?.enabled === false ? `${t("webServiceCompression")}: ${t("notEnabled")}` : "", service.precompressed?.enabled ? t("webServiceCardPrecompressed") : "", service.sendfile === "auto" ? "sendfile" : ""])],
        ["webServiceCacheControl", join([service.cache_control || "", (service.cache_rules || []).length ? `${service.cache_rules.length} ${t("webServiceCardRules")}` : ""])],
        ["webServiceHardeningTitle", join([service.hardening?.block_common_attacks ? t("webServiceCardAttacks") : "", service.hardening?.strip_unnecessary_headers ? t("webServiceCardHeaders") : "", service.symlink_policy && service.symlink_policy !== "deny" ? "symlinks" : ""])],
        ["webServiceUsedBy", used.length ? used.join(", ") : t("webServiceUnused")],
      ];
      for (const [key, value] of detailItems) {
        const item = el("div", undefined, "vhost-detail");
        item.append(el("span", t(key), "small-label"), el("b", value));
        details.append(item);
      }
      const ignored = htaccessWarningsRevision === envelope.revision ? (htaccessWarnings[service.id]?.warnings || []) : [];
      if (service.htaccess?.enabled && ignored.length) {
        const details = el("details", undefined, "web-service-htaccess-warnings");
        details.append(el("summary", `${t("webServiceHtaccessWarningsCount")}: ${ignored.length}`));
        const lines = el("ul");
        for (const warning of ignored.slice(0, 50)) lines.append(el("li", warning));
        if (ignored.length > 50) lines.append(el("li", `+${ignored.length - 50}`));
        details.append(lines); box.append(details);
      }
      const live = el("section", undefined, "www-service-panel");

      const panel = el("div", undefined, "www-service-live"); panel.dataset.webLiveId = service.id;
      const figures = el("div", undefined, "vhost-live-grid");
      for (const [field, key] of [
        ["requests", "webLiveRequests"], ["rate", "webLiveRate"],
        ["errors", "webLiveErrors"], ["latency", "webLiveLatency"],
        ["php", "webLivePhpCapacity"], ["bytes", "webLiveBytes"]]) {
        const item = el("div", undefined, "vhost-live-metric");
        const name = el("span", t(key)); name.dataset.i18n = key;
        const value = el("strong", "-"); value.dataset.webLiveField = field;
        item.append(name, value); figures.append(item);
      }
      const chart = el("div", undefined, "vhost-chart");
      const chartHead = el("div", undefined, "vhost-chart-head");
      chartHead.append(el("span", t("webLiveRateHistory"), "small-label")); chart.append(chartHead);
      const svg = document.createElementNS("http://www.w3.org/2000/svg", "svg");
      svg.setAttribute("viewBox", "0 0 320 54"); svg.setAttribute("preserveAspectRatio", "none");
      svg.setAttribute("role", "img"); svg.setAttribute("aria-label", t("webLiveRate"));
      const line = document.createElementNS("http://www.w3.org/2000/svg", "polyline");
      line.setAttribute("class", "vhost-chart-line");
      line.setAttribute("points", "0,50 320,50"); svg.append(line); chart.append(svg);
      const split = el("p", "-", "www-service-split"); split.dataset.webLiveField = "split";
      chart.append(split); panel.append(figures, chart); live.append(panel);
      box.append(details, live); return box;
    });
    $("web-service-list").replaceChildren(...(cards.length ? cards : [el("p", t(query ? "webServiceSearchEmpty" : "webServiceEmpty"), "fine")]));
    if (latestStatus && currentPanel === "web-server") renderLive(latestStatus, false);
  }

  const serviceHistory = new Map();
  const serviceLast = new Map();
  function renderLive(status, record = true) {
    if (currentPanel !== "web-server") return;
    const services = status?.web_server_metrics || {};
    for (const panel of document.querySelectorAll("#web-service-list [data-web-live-id]")) {
      const id = panel.dataset.webLiveId, values = services[id], web = values?.web;
      const lookup = key => panel.querySelector(`[data-web-live-field="${key}"]`);
      const set = (key, value) => { const node = lookup(key); if (node) node.textContent = value; };
      if (!web) { for (const key of ["requests", "rate", "errors", "latency", "php", "bytes", "split"]) set(key, "-"); continue; }
      const n = value => value == null || !Number.isFinite(Number(value)) ? 0 : Number(value);
      const total = n(web.requests), php = values.php, last = serviceLast.get(id);
      const sample = rustProxyRateSampling.difference(record ? last : null,
        [total, n(web.response_headers_us), n(web.status_5xx)], performance.now(),
        rustProxyRateSampling.cadence("overview_seconds"));
      if (record) serviceLast.set(id, sample.next);
      const deltas = record ? sample.deltas : null;
      const rate = deltas ? deltas[0] / sample.seconds : null;
      const previous = serviceHistory.get(id) || [];
      if (record && rate !== null) { previous.push(rate); window.rustProxyOverviewSamples.trim(previous); serviceHistory.set(id, previous); }
      const peak = Math.max(1, ...previous.filter(x => x != null));
      const y = value => 50 - (value || 0) / peak * 46;
      const points = previous.length === 1 ? `0,${y(previous[0])} 320,${y(previous[0])}` :
        previous.map((value, i) => `${320 * i / Math.max(1, previous.length - 1)},${y(value)}`).join(" ");
      panel.querySelector("polyline")?.setAttribute("points", points || "0,50 320,50");
      window.rustProxyChartScale.axes(panel.querySelector(".vhost-chart svg"), peak, "rate", previous.length,
        { top: 4 / 54, bottom: 50 / 54 });
      set("requests", fmt(total)); set("rate", rate == null ? "-" : `${fmt(rate, 1)}/s`);
      set("errors", fmt(n(web.status_5xx)));
      set("latency", deltas?.[0] > 0 ? `${fmt(deltas[1] / deltas[0] / 1000, 1)} ms` : "-");
      set("php", php ? `${fmt(n(php.capacity_used))} / ${fmt(n(php.capacity_limit))}` : t("webLiveNoPhp"));
      set("bytes", fmtBytes(n(web.response_bytes)));
      set("split", `${t("webLiveKinds")}: ${fmt(n(web.static_requests))} / ${fmt(n(web.php_requests))} / ${fmt(n(web.fastcgi_requests))} / ${fmt(n(web.other_requests))}`);
    }
  }
  window.rustProxyOverviewSamples.onChange(() => {
    for (const history of serviceHistory.values()) window.rustProxyOverviewSamples.trim(history);
    if (latestStatus && currentPanel === "web-server") renderLive(latestStatus, false);
  });

  form.addEventListener("submit", async event => {
    event.preventDefault(); if (!envelope || busy) return;
    const invalid = [...form.elements].find(input => input.willValidate && !input.checkValidity()); if (invalid) { activateTab(invalid.closest("[data-web-service-page]")?.dataset.webServicePage || "general"); invalid.reportValidity(); return; }
    try {
      const phpEnabled = $("web-service-php-enabled").checked;
      const item = {
        id: $("web-service-id").value.trim(),
        name: $("web-service-name").value.trim(),
        document_root: $("web-service-root").value.trim(),
        index: lines($("web-service-index").value),
        directory_listing: $("web-service-listing").checked,
        sendfile: $("web-service-sendfile").value,
        file_cache: $("web-service-file-cache").value,
        mime_types: parseMimeTypes($("web-service-mime-types").value),
        default_mime_type: $("web-service-default-mime").value.trim() || "application/octet-stream",
        cache_control: $("web-service-cache-control").value.trim() || null,
        cache_rules: parseCacheRules($("web-service-cache-rules").value),
        response_headers: parseKeyValueLines($("web-service-response-headers").value, "webServiceResponseHeadersInvalid", key => key.toLowerCase()),
        try_files: strictLines($("web-service-try-files").value),
        rewrites: parseRewrites($("web-service-rewrites").value),
        compression: {
          enabled: $("web-service-compression").value === "" ? null : $("web-service-compression").value === "on",
          zstd: $("web-service-compression-zstd").value === "" ? null : $("web-service-compression-zstd").value === "on",
          br: $("web-service-compression-br").value === "" ? null : $("web-service-compression-br").value === "on",
          gzip: $("web-service-compression-gzip").value === "" ? null : $("web-service-compression-gzip").value === "on",
          deflate: $("web-service-compression-deflate").value === "" ? null : $("web-service-compression-deflate").value === "on"
        },
        precompressed: { enabled: $("web-service-precompressed").checked, brotli: $("web-service-precompressed-br").checked, gzip: $("web-service-precompressed-gzip").checked },
        download_extensions: lines($("web-service-download-extensions").value).map(value => value.replace(/^\./, "").toLowerCase()),
        accel_redirect: $("web-service-accel-redirect").checked,
        internal_locations: lines($("web-service-internal-locations").value).map(line => { const [prefix, ...rest] = line.trim().split(/\s+/); const alias = rest.join(" "); return alias ? { prefix, alias } : { prefix }; }),
        symlink_policy: $("web-service-symlink-policy").value,
        htaccess: {
          enabled: $("web-service-htaccess-enabled").checked,
          filename: $("web-service-htaccess-filename").value.trim() || ".htaccess",
          scan_subdirectories: $("web-service-htaccess-recursive").checked,
          strict: $("web-service-htaccess-strict").checked
        },
        hardening: {
          block_common_attacks: $("web-service-hardening-attacks").checked,
          strip_unnecessary_headers: $("web-service-hardening-headers").checked
        },
        php_profile_id: $("web-service-php-profile").value || null,
        php: {
          enabled: phpEnabled,
          path_info: $("web-service-php-path-info").checked,
          extensions: lines($("web-service-php-extensions").value).map(value => value.replace(/^\./, "").toLowerCase()),
          endpoint: $("web-service-php-endpoint").value.trim() || "unix:/run/php/php-fpm.sock",
          handler: $("web-service-php-handler").value,
          script_name_prefix: $("web-service-php-script-prefix").value.trim(),
          connect_timeout_ms: Number($("web-service-php-connect-timeout").value || 1000),
          request_timeout_ms: Number($("web-service-php-request-timeout").value || 30000),
          max_concurrent_requests: Number($("web-service-php-concurrency").value || 64),
          pass_authorization: $("web-service-php-pass-authorization").checked,
          max_request_body_bytes: Number($("web-service-php-body-limit").value || 0),
          max_response_header_bytes: Number($("web-service-php-header-limit").value || 65536),
          stderr_log_bytes: Number($("web-service-php-stderr-limit").value || 0),
          custom_params: parseFastCgiParams($("web-service-php-custom-params").value),
          php_values: $("web-service-php-handler").value === "php_fpm" ? parsePhpValues($("web-service-php-values").value) : {},
          php_admin_values: $("web-service-php-handler").value === "php_fpm" ? parsePhpValues($("web-service-php-admin-values").value) : {}
        }
      };
      validatePhpCustomData(item.php.custom_params, item.php.php_values, item.php.php_admin_values);
      if ((phpEnabled || item.php_profile_id && (envelope.config.php_fpm_profiles || []).find(profile => profile.id === item.php_profile_id)?.php?.enabled) && item.symlink_policy !== "deny") throw new Error(t("webServicePhpSymlinkConflict"));
      const next = structuredClone(envelope.config.web_services || []);
      const duplicate = next.find(service => service.id === item.id && service.id !== editing);
      if (duplicate) { toast(t("webServiceDuplicate"), true); return; }
      const position = next.findIndex(service => service.id === editing);
      if (position >= 0) next[position] = item; else next.push(item);
      if (await saveSection("web-services", next)) { dirty = false; clearEditor(); render(); }
    } catch (error) {
      toast(error.message, true);
    }
  });

  initTabs();
  form.addEventListener("input", () => { dirty = true; });
  form.addEventListener("change", () => { dirty = true; });
  $("web-service-root").addEventListener("input", syncRootPermissions);
  $("web-service-root").addEventListener("change", syncRootPermissions);
  $("web-service-php-enabled").addEventListener("change", syncPhp);
  $("web-service-php-handler").addEventListener("change", () => {
    const kind = $("web-service-php-handler").value;
    const extensions = $("web-service-php-extensions");
    if (kind !== "php_fpm" && extensions.value.trim().toLowerCase() === "php") {
      extensions.value = kind === "fcgiwrap" ? "cgi" : "fcgi";
    } else if (kind === "php_fpm" && ["cgi", "fcgi"].includes(extensions.value.trim().toLowerCase())) {
      extensions.value = "php";
    }
    const endpoint = $("web-service-php-endpoint");
    if (kind === "fcgiwrap" && endpoint.value === "unix:/run/php/php-fpm.sock") {
      endpoint.value = "unix:/run/fcgiwrap.socket";
    }
    if (kind === "php_fpm" && endpoint.value === "unix:/run/fcgiwrap.socket") {
      endpoint.value = "unix:/run/php/php-fpm.sock";
    }
    syncPhp();
  });
  $("web-service-php-profile").addEventListener("change", syncPhp);
  $("web-service-php-profiles").addEventListener("click", () => openProfiles());
  $("web-service-php-profile-edit").addEventListener("click", () => openProfiles($("web-service-php-profile").value));
  $("web-service-php-profiles-open").addEventListener("click", () => openProfiles());
  $("php-fpm-profiles-close").addEventListener("click", () => $("php-fpm-profiles-dialog").close());
  $("php-fpm-profiles-dialog").addEventListener("close", () => { if (dialog.open) syncPhp(); });
  $("php-fpm-profile-add").addEventListener("click", () => renderProfiles(true));
  $("php-fpm-profiles-help").addEventListener("click", () => $("php-help-dialog").showModal());
  $("web-service-compression").addEventListener("change", syncCompression);
  $("web-service-precompressed").addEventListener("change", syncPrecompressed);
  $("web-service-htaccess-enabled").addEventListener("change", syncHtaccess);
  $("web-service-preset").addEventListener("change", presetChanged);
  $("web-service-preset-apply").addEventListener("click", applyPreset);
  $("web-service-htaccess-help").addEventListener("click", () => { const help = $("htaccess-help-dialog"); if (!help.open) help.showModal(); });
  $("htaccess-help-close").addEventListener("click", () => $("htaccess-help-dialog").close());
  $("web-service-php-help").addEventListener("click", () => { const help = $("php-help-dialog"); if (!help.open) help.showModal(); });
  $("php-help-close").addEventListener("click", () => $("php-help-dialog").close());
  $("web-service-new").addEventListener("click", () => { window.rustProxyDrafts.prepare(); open(); });
  $("web-service-close").addEventListener("click", closeEditor);
  $("web-service-reset").addEventListener("click", async () => { if (!dirty || await appConfirm(t("vhUnsaved"), { danger: true, confirmLabel: t("discardAction") })) clearEditor(); });
  $("web-service-search").addEventListener("input", render);
  dialog.addEventListener("cancel", event => { event.preventDefault(); closeEditor(); });
  window.rustProxyDrafts.register("web-server", { labelKey: "webServer", isOpen: () => dialog.open, isDirty: () => dirty, suspend: suspendDraft, restore: restoreDraft, close: clearEditor });
  window.rustProxyWebServer = { render, renderLive, reset() { clearEditor(); serviceHistory.clear(); serviceLast.clear(); } };
  if (envelope) render();
})();
