(() => {
  "use strict";
  const HISTORY = 60;
  const history = { sampled: null, cpu: [], process: [], rx: [], tx: [] };
  let latest = null;
  const known = value => value !== null && value !== undefined && value !== "" && Number.isFinite(Number(value));
  const na = () => t("unavailable");
  const size = value => known(value) ? bytes(Number(value)) : na();
  const count = value => known(value) ? Number(value).toLocaleString(locale()) : na();
  const percent = value => known(value) ? `${Number(value).toLocaleString(locale(), { maximumFractionDigits: 1 })}%` : na();
  const ratio = (part, whole) => known(part) && known(whole) && Number(whole) > 0 ? Math.max(0, Math.min(100, Number(part) / Number(whole) * 100)) : 0;
  const rate = value => known(value) ? `${bytes(Number(value))}/s` : na();
  const setText = (id, value) => { const node = $(id); if (node) node.textContent = value ?? na(); };
  const setMeter = (id, value) => {
    const node = $(id); if (!node) return;
    node.style.width = `${Math.max(0, Math.min(100, value))}%`;
    node.classList.toggle("is-high", value >= 90);
  };
  const push = (list, value) => { list.push(known(value) ? Number(value) : 0); if (list.length > HISTORY) list.shift(); };
  const points = (values, max) => {
    if (values.length < 2) return "0,58 300,58";
    const top = Math.max(max || 0, ...values, 1e-9);
    return values.map((value, index) => `${(index / (values.length - 1) * 300).toFixed(1)},${(58 - value / top * 52).toFixed(1)}`).join(" ");
  };
  const shared = name => {
    try {
      const value = { cpu: () => systemSamples, process: () => processCpuSamples, rx: () => networkRxSamples, tx: () => networkTxSamples }[name]();
      return Array.isArray(value) ? value : [];
    } catch { return []; }
  };
  const series = name => { const own = history[name], overview = shared(name); return overview.length > own.length ? overview.slice(-HISTORY) : own; };
  const setLine = (id, values, max) => { const node = $(id); if (node) node.setAttribute("points", points(values, max)); };

  function record(system) {
    const sampled = system.sampled_at_ms ?? null;
    if (sampled === null || sampled === history.sampled) return;
    history.sampled = sampled;
    push(history.cpu, system.cpu_percent);
    push(history.process, system.process_cpu_percent);
    push(history.rx, system.network_rx_bytes_per_second);
    push(history.tx, system.network_tx_bytes_per_second);
  }

  function liveState() {
    const options = window.rustProxyRefresh?.current?.() || {};
    return options.live_enabled !== false && Number(options.system_info_seconds) > 0;
  }

  function renderHost(status, runtime, system) {
    setText("system-info-title", runtime.operating_system || t("systemInformation"));
    const environment = system.environment ? `${t("systemInfoEnvironment")}: ${system.environment}. ` : "";
    setText("system-info-help", `${environment}${t("systemInformationHelp")}`);
    const live = liveState(), pill = $("system-info-live");
    if (pill) { pill.textContent = t(live ? "systemInfoLive" : "systemInfoManual"); pill.classList.toggle("live", live); }
    const note = $("system-info-refresh-note"); if (note) note.hidden = live;
    const age = known(system.sampled_at_ms) ? Math.max(0, Math.round((Date.now() - Number(system.sampled_at_ms)) / 1000)) : null;
    setText("system-info-sample-age", age === null ? "-" : t("systemInfoSampledAgo").replace("{seconds}", String(age)));
    setText("runtime-architecture", runtime.architecture || na());
    setText("runtime-kernel-version", runtime.kernel_version || na());
    setText("runtime-logical-cpus", count(system.logical_cpus));
    setText("system-info-ram-total", size(system.memory_total_bytes));
    setText("system-info-swap", known(system.system_swap_total_bytes) && Number(system.system_swap_total_bytes) > 0
      ? `${size(system.system_swap_used_bytes)} / ${size(system.system_swap_total_bytes)}` : t("systemInfoNone"));
    setText("runtime-system-uptime", known(system.system_uptime_seconds) ? uptime(Number(system.system_uptime_seconds)) : na());
    const started = Number(system.process_start_time_seconds), sampled = Number(system.sampled_at_ms);
    setText("system-info-process-uptime", known(system.process_start_time_seconds) && known(system.sampled_at_ms) ? uptime(sampled / 1000 - started) : na());
    setText("system-info-version", status.version ? `v${status.version}` : "-");
  }

  function renderTiles(system, memory) {
    setText("runtime-cpu-usage", percent(system.cpu_percent));
    setText("system-info-cpu-note", known(system.logical_cpus) ? t("systemInfoCores").replace("{count}", count(system.logical_cpus)) : na());
    setLine("system-info-cpu-line", series("cpu"), 100);
    setText("system-info-process-cpu", percent(system.process_cpu_percent));
    setLine("system-info-process-cpu-line", series("process"));
    const load = Array.isArray(system.load_average) ? system.load_average : [];
    setText("system-info-load", load.length ? fmt(load[0], 2) : na());
    setText("system-info-load-note", load.length > 2 ? `5 min ${fmt(load[1], 2)} · 15 min ${fmt(load[2], 2)}` : t("systemInfoLoadUnavailable"));
    setMeter("system-info-load-meter", load.length ? ratio(load[0], system.logical_cpus) : 0);
    setText("runtime-system-memory", size(system.memory_used_bytes));
    const rss = memory.process_rss_bytes ?? system.process_rss_bytes;
    setText("system-info-memory-note", `${t("systemInfoOf")} ${size(system.memory_total_bytes)} · RustProxy ${ratio(rss, system.memory_used_bytes).toFixed(0)}%`);
    setMeter("system-info-memory-meter", ratio(system.memory_used_bytes, system.memory_total_bytes));
    setText("system-info-fds", count(system.open_fds));
    setText("system-info-fds-note", t("systemInfoFdsNote").replace("{limit}", count(system.max_fds)).replace("{count}", count(system.process_threads)));
    setMeter("system-info-fds-meter", ratio(system.open_fds, system.max_fds));
  }

  function renderProcess(system, memory) {
    const rss = Number(memory.process_rss_bytes ?? system.process_rss_bytes) || 0;
    setText("system-info-rss", size(memory.process_rss_bytes ?? system.process_rss_bytes));
    const split = $("system-info-rss-split");
    if (split) {
      const parts = { h: memory.cache_hot_bytes, t: memory.cache_transient_bytes, a: system.process_rss_anon_bytes, f: system.process_rss_file_bytes };
      for (const [name, value] of Object.entries(parts)) { const node = split.querySelector(`.${name}`); if (node) node.style.width = `${ratio(value, rss)}%`; }
    }
    setText("system-info-legend-hot", size(memory.cache_hot_bytes));
    setText("system-info-legend-transient", size(memory.cache_transient_bytes));
    setText("system-info-legend-anon", size(system.process_rss_anon_bytes));
    setText("system-info-legend-file", size(system.process_rss_file_bytes));
    setText("system-info-hot", `${size(memory.cache_hot_bytes)} / ${size(memory.cache_hot_limit_bytes)}`);
    setMeter("system-info-hot-meter", ratio(memory.cache_hot_bytes, memory.cache_hot_limit_bytes));
    setText("system-info-transient", `${size(memory.cache_transient_bytes)} / ${size(memory.cache_transient_limit_bytes)}`);
    setMeter("system-info-transient-meter", ratio(memory.cache_transient_bytes, memory.cache_transient_limit_bytes));
    setText("system-info-transforms", known(memory.transform_max_inflight) ? `${count(memory.transform_inflight)}/${count(memory.transform_max_inflight)} · ${size(memory.transform_budget_bytes)}` : na());
    setMeter("system-info-transforms-meter", ratio(memory.transform_reserved_bytes, memory.transform_budget_bytes));
    setText("system-info-started", known(system.process_start_time_seconds) ? formatDateTime(Number(system.process_start_time_seconds) * 1000) : na());
    setText("system-info-virtual", size(system.process_virtual_memory_bytes));
    setText("system-info-process-swap", size(system.process_swap_bytes));
    setText("system-info-io", known(system.process_read_bytes) || known(system.process_write_bytes) ? `${size(system.process_read_bytes)} / ${size(system.process_write_bytes)}` : na());
    setText("system-info-cgroup", known(system.cgroup_memory_max_bytes) ? `${size(system.cgroup_memory_current_bytes)} / ${size(system.cgroup_memory_max_bytes)}` : t("systemInfoNoLimit"));
  }

  function renderNetwork(system) {
    setText("system-info-network-rate", known(system.network_rx_bytes_per_second) ? `↓ ${rate(system.network_rx_bytes_per_second)} · ↑ ${rate(system.network_tx_bytes_per_second)}` : na());
    const interfaces = Array.isArray(system.network_interfaces) ? system.network_interfaces : [];
    const active = interfaces.filter(item => Number(item.rx_bytes) > 0 || Number(item.tx_bytes) > 0);
    const idle = interfaces.filter(item => !active.includes(item));
    const body = $("system-info-network-rows");
    if (body) {
      const rows = active.map(item => {
        const row = document.createElement("tr"), name = document.createElement("td"), code = document.createElement("code");
        code.textContent = item.name; name.append(code);
        const cells = [rate(item.rx_bytes_per_second), rate(item.tx_bytes_per_second), `${size(item.rx_bytes)} / ${size(item.tx_bytes)}`].map(value => { const cell = document.createElement("td"); cell.textContent = value; return cell; });
        row.append(name, ...cells); return row;
      });
      if (!rows.length) { const row = document.createElement("tr"), cell = document.createElement("td"); cell.colSpan = 4; cell.className = "fine"; cell.textContent = t("systemInfoNoInterfaces"); row.append(cell); rows.push(row); }
      body.replaceChildren(...rows);
    }
    const details = $("system-info-network-idle");
    if (details) {
      details.hidden = !idle.length;
      setText("system-info-network-idle-summary", t("systemInfoIdleInterfaces").replace("{count}", String(idle.length)));
      setText("system-info-network-idle-list", idle.map(item => item.name).join(", "));
    }
    const rx = series("rx"), tx = series("tx"), max = Math.max(...rx, ...tx, 1);
    setLine("system-info-rx-line", rx, max);
    setLine("system-info-tx-line", tx, max);
    setText("system-info-network-history-value", known(system.network_rx_bytes_per_second) ? `${rate(system.network_rx_bytes_per_second)} / ${rate(system.network_tx_bytes_per_second)}` : na());
  }

  function renderToolchain(runtime) {
    const certificate = runtime.certificate_runtime || {};
    const mode = certificate.status === "unavailable" ? t("certificateRuntimeUnavailable")
      : certificate.status === "ready" && certificate.mode === "managed" ? t("certificateRuntimeManaged")
        : certificate.status === "ready" && certificate.mode === "system" ? t("certificateRuntimeSystem") : t("certificateRuntimePreparing");
    const pill = $("runtime-acme-mode");
    if (pill) { pill.textContent = mode; pill.classList.toggle("live", certificate.status === "ready"); }
    for (const [tool, version] of [["python", "python_version"], ["pip", "pip_version"], ["certbot", "certbot_version"]]) {
      const flag = certificate[tool];
      setText(`runtime-${tool}`, flag === true ? (certificate[version] || t("runtimeAvailable")) : flag === false ? t("runtimeUnavailable") : na());
      const chip = $(`system-info-${tool}-chip`);
      if (chip) { chip.classList.toggle("is-ready", flag === true); chip.classList.toggle("is-missing", flag === false); }
    }
    setText("runtime-acme-status", certificate.message ? t(certificate.message) : na());
    setText("runtime-acme-directory", certificate.managed_directory || na());
  }

  function renderSources(runtime) {
    const list = $("runtime-statistics-source"); if (!list) return;
    const sources = String(runtime.statistics_source || "").split("+").map(item => item.trim()).filter(Boolean);
    list.replaceChildren(...(sources.length ? sources : [na()]).map(source => {
      const chip = document.createElement("div"), label = document.createElement("dt"), value = document.createElement("dd");
      chip.className = "pr-chip"; label.textContent = t("systemInfoSource"); value.textContent = source;
      chip.append(label, value); return chip;
    }));
  }

  function render(status) {
    latest = status || {};
    const runtime = latest.runtime || {}, system = latest.system || {}, memory = latest.memory_accounting || {};
    record(system);
    renderHost(latest, runtime, system);
    renderTiles(system, memory);
    renderProcess(system, memory);
    renderNetwork(system);
    renderToolchain(runtime);
    setText("runtime-data-directory", runtime.data_directory || na());
    setText("runtime-database-path", runtime.database_path || na());
    renderSources(runtime);
  }

  function diagnostics() {
    const status = latest || {}, runtime = status.runtime || {}, system = status.system || {}, memory = status.memory_accounting || {};
    const certificate = runtime.certificate_runtime || {};
    const load = Array.isArray(system.load_average) ? system.load_average.map(value => fmt(value, 2)).join(" / ") : na();
    const interfaces = (system.network_interfaces || []).map(item => `  ${item.name}: rx ${size(item.rx_bytes)} (${rate(item.rx_bytes_per_second)}), tx ${size(item.tx_bytes)} (${rate(item.tx_bytes_per_second)})`);
    return [
      `RustProxy ${status.version || ""}`.trim(),
      `Generated: ${new Date().toISOString()}`,
      "",
      "[host]",
      `os: ${runtime.operating_system || na()}`,
      `platform: ${runtime.platform || na()} · environment: ${system.environment || na()}`,
      `kernel: ${runtime.kernel_version || na()} · arch: ${runtime.architecture || na()}`,
      `cpus: ${count(system.logical_cpus)} · cpu: ${percent(system.cpu_percent)} · load: ${load}`,
      `memory: ${size(system.memory_used_bytes)} / ${size(system.memory_total_bytes)} · swap: ${size(system.system_swap_used_bytes)} / ${size(system.system_swap_total_bytes)}`,
      `uptime: ${known(system.system_uptime_seconds) ? uptime(Number(system.system_uptime_seconds)) : na()}`,
      "",
      "[process]",
      `cpu: ${percent(system.process_cpu_percent)} · threads: ${count(system.process_threads)} · fds: ${count(system.open_fds)} / ${count(system.max_fds)}`,
      `rss: ${size(memory.process_rss_bytes ?? system.process_rss_bytes)} (anon ${size(system.process_rss_anon_bytes)}, file ${size(system.process_rss_file_bytes)})`,
      `hot cache: ${size(memory.cache_hot_bytes)} / ${size(memory.cache_hot_limit_bytes)} · transient: ${size(memory.cache_transient_bytes)} / ${size(memory.cache_transient_limit_bytes)}`,
      `transforms: ${count(memory.transform_inflight)} / ${count(memory.transform_max_inflight)} · budget ${size(memory.transform_budget_bytes)}`,
      `cgroup: ${size(system.cgroup_memory_current_bytes)} / ${size(system.cgroup_memory_max_bytes)}`,
      `started: ${known(system.process_start_time_seconds) ? new Date(Number(system.process_start_time_seconds) * 1000).toISOString() : na()}`,
      "",
      "[network]",
      ...(interfaces.length ? interfaces : [`  ${na()}`]),
      "",
      "[certificates]",
      `status: ${certificate.status || na()} · mode: ${certificate.mode || na()}`,
      `python: ${certificate.python_version || na()} · pip: ${certificate.pip_version || na()} · certbot: ${certificate.certbot_version || na()}`,
      "",
      "[paths]",
      `data: ${runtime.data_directory || na()}`,
      `database: ${runtime.database_path || na()}`,
      `acme: ${certificate.managed_directory || na()}`,
      `sources: ${runtime.statistics_source || na()}`
    ].join("\n");
  }

  async function copyText(value) {
    try { await navigator.clipboard.writeText(value); return true; }
    catch {
      const area = document.createElement("textarea");
      area.value = value; area.setAttribute("readonly", ""); area.className = "system-info-clipboard";
      document.body.append(area); area.select();
      const copied = document.execCommand("copy"); area.remove(); return copied;
    }
  }

  $("system-info-copy")?.addEventListener("click", async () => {
    if (await copyText(diagnostics())) toast(t("copied")); else toast(t("systemInfoCopyFailed"), true);
  });
  document.querySelectorAll("#settings-page-system-info [data-copy-from]").forEach(button => {
    button.addEventListener("click", async () => {
      const value = $(button.dataset.copyFrom)?.textContent || "";
      if (!value || value === na()) return;
      if (await copyText(value)) toast(t("copied")); else toast(t("systemInfoCopyFailed"), true);
    });
  });

  window.rustProxySystemInfo = { render, diagnostics };
})();
