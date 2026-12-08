"use strict";
(() => {
  const MAX_IDS = 32, ID_PATTERN = /^[A-Za-z0-9_-]{1,64}$/;
  let certificateApiState = null, certificateApiLoading = false;
  let certificateApiEditingKey = null, certificateApiPicker = null;
  function certificateApiCredentials() {
    const values = certificateApiState?.credentials;
    if (Array.isArray(values)) return values;
    if (certificateApiState?.configured && certificateApiState?.key_id) return [{ key_id: certificateApiState.key_id, comment: "", created_at: certificateApiState.created_at, last_used_at: certificateApiState.last_used_at }];
    return [];
  }
  const storedCertificates = () => envelope?.config?.tls?.certificates || [];
  const certificateById = id => storedCertificates().find(cert => cert.id === id);
  function certificateHosts(cert) {
    const inventory = typeof certificateInventory !== "undefined" && certificateInventory instanceof Map ? certificateInventory.get(cert.id) : null;
    const names = inventory?.covered_hosts?.length ? inventory.covered_hosts : cert.covered_hosts?.length ? cert.covered_hosts : cert.hosts || [];
    return names.map(String);
  }
  function pickerItems() {
    return storedCertificates().map(cert => {
      const names = certificateHosts(cert), managed = !!cert.issuer;
      return {
        id: cert.id, title: cert.id,
        detail: `${names.slice(0, 4).join(", ")}${names.length > 4 ? ` +${names.length - 4}` : ""}${managed ? ` / ${t("certificateApiManagedReloadOnly")}` : ""}`,
        search: names.join(" "), badge: managed ? "ACME" : "", badgeClass: "is-allow",
      };
    });
  }
  function createPicker(selected) {
    const host = $("certificate-api-certificates");
    certificateApiPicker = window.rustProxyChoicePicker.create({
      className: "certificate-api-picker", selected, items: pickerItems(), limit: MAX_IDS, unknownDetail: "certificateApiCertificateNew",
      labels: { choose: "certificateApiPickerChoose", selected: "certificateApiPickerSelected", none: "certificateApiPickerNone", search: "certificateApiPickerSearch", addHint: "certificateApiPickerAddHint", empty: "certificateApiPickerEmpty" },
      custom: raw => {
        const id = String(raw || "").trim(); if (!id) return null;
        if (id === "*") throw new Error(t("certificateApiWildcardNotAllowed"));
        if (!ID_PATTERN.test(id)) throw new Error(t("certificateApiCertificateIdInvalid").replace("{id}", id));
        return { id, title: id, detail: certificateById(id) ? "" : t("certificateApiCertificateNew") };
      },
    });
    certificateApiPicker.addEventListener("choicechange", syncCertificateHelp);
    certificateApiPicker.addEventListener("choicechange", certificateApiExample);
    host.replaceChildren(certificateApiPicker);
  }
  const selectedIds = () => certificateApiPicker?.read?.() || [];
  const deployMode = () => $("certificate-api-allow-deploy").checked;
  function syncCertificateHelp() {
    const deploy = deployMode(), managed = selectedIds().filter(id => certificateById(id)?.issuer);
    let text = t(deploy ? "certificateApiCertificatesDeployHelp" : "certificateApiCertificatesReloadHelp");
    if (deploy && managed.length) text += ` ${t("certificateApiManagedWarning").replace("{ids}", managed.join(", "))}`;
    $("certificate-api-certificates-help").textContent = text;
  }
  function clearCertificateApiSecret() {
    $("certificate-api-secret").textContent = "";
    $("certificate-api-secret-wrap").hidden = true;
  }
  function showCertificateApiSecret(token, keyId) {
    $("certificate-api-secret").textContent = token;
    $("certificate-api-secret-title").textContent = t("certificateApiSecretTitle").replace("{key}", keyId || "");
    $("certificate-api-secret-wrap").hidden = !token;
    if (token) $("certificate-api-secret-wrap").scrollIntoView?.({ block: "nearest", behavior: "smooth" });
  }
  function closeEditor() {
    certificateApiEditingKey = null;
    const form = $("certificate-api-form");
    form.hidden = true;
    $("certificate-api-card").insertBefore(form, $("certificate-api-credentials"));
    $("certificate-api-new").disabled = false;
    certificateApiExample();
  }
  function openEditor(credential = null) {
    clearCertificateApiSecret();
    certificateApiEditingKey = credential?.key_id || null;
    const editing = !!credential, form = $("certificate-api-form");
    $("certificate-api-editor-title").textContent = editing ? t("certificateApiEditTitle").replace("{key}", credential.key_id) : t("certificateApiNewTitle");
    $("certificate-api-key-id").value = credential?.key_id || "";
    $("certificate-api-key-id").readOnly = editing;
    $("certificate-api-key-id").closest("label").hidden = editing;
    $("certificate-api-comment").value = credential?.comment || "";
    $("certificate-api-allow-deploy").checked = !!credential?.allow_deploy;
    $("certificate-api-mode-reload").checked = !credential?.allow_deploy;
    $("certificate-api-token").value = "";
    $("certificate-api-token-field").hidden = editing;
    $("certificate-api-token-field").open = false;
    $("certificate-api-edit-note").hidden = !editing;
    const ids = credential?.certificate_ids || [], legacy = ids.includes("*");
    $("certificate-api-legacy-note").textContent = legacy ? t("certificateApiLegacyWildcard") : "";
    $("certificate-api-legacy-note").hidden = !legacy;
    createPicker(ids.filter(id => id !== "*"));
    syncCertificateHelp();
    $("certificate-api-save").textContent = t(editing ? "certificateApiSave" : "certificateApiCreate");
    const anchor = editing ? $("certificate-api-credentials").querySelector(`[data-key-id="${CSS.escape(credential.key_id)}"]`) : null;
    if (anchor) anchor.append(form); else $("certificate-api-card").insertBefore(form, $("certificate-api-credentials"));
    form.hidden = false;
    $("certificate-api-new").disabled = !editing;
    certificateApiExample();
    form.scrollIntoView?.({ block: "nearest", behavior: "smooth" });
    (editing ? $("certificate-api-comment") : $("certificate-api-key-id")).focus?.();
  }
  function setCertificateApiCredential(credential) {
    if (!certificateApiState) return;
    const entries = certificateApiCredentials();
    certificateApiState.credentials = entries.some(item => item.key_id === credential.key_id)
      ? entries.map(item => item.key_id === credential.key_id ? credential : item)
      : [...entries, credential];
    certificateApiState.configured = certificateApiState.credentials.length > 0;
  }
  function certificateApiExample() {
    const editing = !$("certificate-api-form").hidden;
    const current = certificateApiCredentials()[0];
    const key = (editing && $("certificate-api-key-id").value.trim()) || current?.key_id || "opnsense-acme";
    const ids = editing ? selectedIds() : (current?.certificate_ids || []).filter(id => id !== "*");
    const selected = ids[0] || "CERTIFICATE_ID", deploy = editing ? deployMode() : !!current?.allow_deploy;
    const reload = `curl --fail --show-error --request POST \\
  --header "Authorization: Bearer $RUSTPROXY_CERT_TOKEN" \\
  --header 'X-RustProxy-Certificate-Key: ${key}' \\
  ${location.origin}/api/certificates/${selected}/reload`;
    $("certificate-api-curl").textContent = deploy ? `${reload}

curl --fail --show-error --request POST \\
  --header "Authorization: Bearer $RUSTPROXY_CERT_TOKEN" \\
  --header 'X-RustProxy-Certificate-Key: ${key}' \\
  --header 'Content-Type: application/json' \\
  --data '{"certificate_id":"${selected}","cert_pem":"…","key_pem":"…"}' \\
  ${location.origin}/api/certificates/deploy` : reload;
  }
  function certificateChip(id) {
    const cert = certificateById(id), chip = el("span", id, `certificate-api-chip${cert ? "" : " is-new"}${cert?.issuer ? " is-managed" : ""}`);
    chip.title = id === "*" ? t("certificateApiLegacyWildcardShort") : cert ? certificateHosts(cert).join(", ") || id : t("certificateApiCertificateNew");
    return chip;
  }
  function renderCertificateApi() {
    const state = certificateApiState, target = $("certificate-api-credentials");
    if (!state) { $("certificate-api-status").textContent = t("certificateApiUnknown"); if (target) target.replaceChildren(); certificateApiExample(); return; }
    const credentials = certificateApiCredentials(), max = Number(state.max_credentials) || 32;
    $("certificate-api-status").textContent = credentials.length
      ? t("certificateApiConfiguredCount").replace("{count}", credentials.length).replace("{max}", max)
      : t("certificateApiEmpty");
    $("certificate-api-revoke-all").disabled = !credentials.length;
    $("certificate-api-new").disabled = credentials.length >= max || ($("certificate-api-form").hidden === false && !certificateApiEditingKey);
    const form = $("certificate-api-form"), editingForm = !form.hidden && certificateApiEditingKey;
    const scrolled = [...form.querySelectorAll("*")].filter(node => node.scrollTop > 0).map(node => [node, node.scrollTop]);
    const focused = form.contains(document.activeElement) ? document.activeElement : null;
    if (editingForm) $("certificate-api-card").insertBefore(form, target);
    target.replaceChildren();
    for (const credential of credentials) {
      const container = el("div", undefined, "certificate-api-credential-item"); container.dataset.keyId = credential.key_id;
      const row = el("div", undefined, "certificate-api-credential-row");
      const info = el("div", undefined, "certificate-api-credential-info");
      const title = el("div", undefined, "certificate-api-credential-title");
      title.append(el("b", credential.key_id || "-", "mono"));
      title.append(el("span", t(credential.allow_deploy ? "certificateApiScopeDeployReload" : "certificateApiScopeReloadOnly"), `pill ${credential.allow_deploy ? "warn" : "live"}`));
      if (credential.comment) title.append(el("span", credential.comment, "fine"));
      const chips = el("div", undefined, "certificate-api-chips");
      const ids = Array.isArray(credential.certificate_ids) ? credential.certificate_ids : [];
      if (ids.length) ids.forEach(id => chips.append(certificateChip(id))); else chips.append(el("span", "-", "fine"));
      const created = credential.created_at ? formatDateTime(Number(credential.created_at) * 1000) : "-";
      const lastUsed = credential.last_used_at ? formatDateTime(Number(credential.last_used_at) * 1000) : t("certificateApiNeverUsed");
      info.append(title, chips, el("span", `${t("certificateApiCreatedAt")}: ${created} / ${t("certificateApiLastUsed")}: ${lastUsed}`, "fine"));
      if (ids.includes("*")) info.append(el("span", t("certificateApiLegacyWildcardShort"), "fine certificate-api-legacy"));
      const actions = el("div", undefined, "certificate-api-row-actions");
      const path = `/api/certificate-api/${encodeURIComponent(credential.key_id)}`;
      const edit = action(t("certificateApiEdit"), async () => {
        if (certificateApiEditingKey === credential.key_id && !$("certificate-api-form").hidden) { closeEditor(); return; }
        edit.disabled = true;
        try {
          const data = await api(path);
          setCertificateApiCredential(data.credential);
          renderCertificateApi();
          openEditor(data.credential);
        } catch (error) { toast(error.message, true); edit.disabled = false; }
      });
      const regenerate = action(t("certificateApiRegenerate"), async () => {
        if (!await appConfirm(t("certificateApiRegenerateConfirm").replace("{key}", credential.key_id), { danger: true })) return;
        regenerate.disabled = true;
        try {
          const data = await api(`${path}/regenerate`, { method: "POST" });
          setCertificateApiCredential(data.credential);
          closeEditor(); renderCertificateApi();
          showCertificateApiSecret(data.token || "", credential.key_id);
          toast(t("certificateApiRegenerated"));
        } catch (error) { toast(error.message, true); regenerate.disabled = false; }
      });
      const remove = action(t("certificateApiRevoke"), async () => {
        if (!await appConfirm(t("certificateApiRevokeOneConfirm").replace("{key}", credential.key_id), { danger: true })) return;
        remove.disabled = true;
        try {
          await api(path, { method: "DELETE" });
          certificateApiState.credentials = certificateApiCredentials().filter(value => value.key_id !== credential.key_id);
          certificateApiState.configured = certificateApiState.credentials.length > 0;
          if (certificateApiEditingKey === credential.key_id) closeEditor();
          clearCertificateApiSecret(); renderCertificateApi(); toast(t("certificateApiRevoked"));
        } catch (error) { toast(error.message, true); remove.disabled = false; }
      });
      remove.classList.add("danger");
      actions.append(edit, regenerate, remove);
      row.append(info, actions);
      container.append(row);
      target.append(container);
      if (editingForm && certificateApiEditingKey === credential.key_id) container.append(form);
    }
    for (const [node, top] of scrolled) node.scrollTop = top;
    if (focused && document.activeElement !== focused) focused.focus({ preventScroll: true });
    certificateApiExample();
  }
  async function loadCertificateApi(force = false) {
    if (!authenticated || certificateApiLoading || (certificateApiState && !force)) return;
    certificateApiLoading = true;
    try { certificateApiState = await api("/api/certificate-api"); renderCertificateApi(); }
    catch (error) { $("certificate-api-status").textContent = error.message; }
    finally { certificateApiLoading = false; }
  }
  $("certificate-api-form").addEventListener("submit", async event => {
    event.preventDefault();
    const button = $("certificate-api-save");
    button.disabled = true;
    try {
      const keyId = $("certificate-api-key-id").value.trim();
      const comment = $("certificate-api-comment").value.trim();
      const certificateIds = selectedIds();
      const pickerNode = $("certificate-api-certificates");
      if (!certificateApiEditingKey && keyId && !/^[A-Za-z0-9_-]{3,64}$/.test(keyId)) throw fieldError($("certificate-api-key-id"), t("certificate_api.invalid_key_id"));
      if (!certificateIds.length) throw fieldError(pickerNode, t("certificateApiCertificateIdsRequired"));
      if (certificateIds.length > MAX_IDS) throw fieldError(pickerNode, t("certificateApiCertificateIdsTooMany"));
      const allowDeploy = deployMode();
      if (certificateApiEditingKey) {
        const result = await api(`/api/certificate-api/${encodeURIComponent(certificateApiEditingKey)}`, {
          method: "PATCH", body: JSON.stringify({ comment, certificate_ids: certificateIds, allow_deploy: allowDeploy })
        });
        setCertificateApiCredential(result.credential);
        closeEditor(); renderCertificateApi();
        toast(t("certificateApiSaved"));
      } else {
        const token = $("certificate-api-token").value.trim();
        const result = await api("/api/certificate-api", {
          method: "PUT", body: JSON.stringify({ key_id: keyId || null, token: token || null, comment, certificate_ids: certificateIds, allow_deploy: allowDeploy })
        });
        certificateApiState = { ...result }; delete certificateApiState.token; delete certificateApiState.credential;
        closeEditor(); renderCertificateApi();
        showCertificateApiSecret(result.token || "", result.credential?.key_id || keyId);
        toast(t("certificateApiRotated"));
      }
    } catch (error) { showFieldError(error, $("certificate-api-form")); toast(error.message, true); }
    finally { button.disabled = false; }
  });
  $("certificate-api-new").addEventListener("click", () => openEditor(null));
  $("certificate-api-cancel-edit").addEventListener("click", () => { closeEditor(); renderCertificateApi(); });
  $("certificate-api-secret-copy").addEventListener("click", async () => {
    const value = $("certificate-api-secret").textContent;
    try { await navigator.clipboard.writeText(value); toast(t("copied")); }
    catch { const range = document.createRange(); range.selectNodeContents($("certificate-api-secret")); const selection = getSelection(); selection.removeAllRanges(); selection.addRange(range); }
  });
  $("certificate-api-revoke-all").addEventListener("click", async () => {
    if (!await appConfirm(t("certificateApiRevokeAllConfirm"), { danger: true })) return;
    const button = $("certificate-api-revoke-all"); button.disabled = true;
    try {
      await api("/api/certificate-api", { method: "DELETE" });
      certificateApiState = { configured: false, credentials: [], max_credentials: certificateApiState?.max_credentials || 32, scopes: certificateApiState?.scopes || [] };
      closeEditor(); clearCertificateApiSecret(); renderCertificateApi(); toast(t("certificateApiRevoked"));
    } catch (error) { toast(error.message, true); }
    finally { button.disabled = false; }
  });
  $("certificate-api-key-id").addEventListener("input", certificateApiExample);
  for (const id of ["certificate-api-allow-deploy", "certificate-api-mode-reload"]) $(id).addEventListener("change", () => { syncCertificateHelp(); certificateApiExample(); });
  window.rustProxyCertificateApi = {
    render: renderCertificateApi,
    load: loadCertificateApi,
    reset() {
      certificateApiState = null;
      certificateApiLoading = false;
      closeEditor();
      clearCertificateApiSecret();
      $("certificate-api-credentials").replaceChildren();
    }
  };
  renderCertificateApi();
})();
