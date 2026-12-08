window.rustProxyAlerts = (() => {
    const KEYS = {
        certificate_expired: "alertCertificateExpired",
        certificate_expiring: "alertCertificateExpiring",
        certificate_renewal_failed: "alertCertificateRenewalFailed",
        acme_runtime: "alertAcmeRuntime",
        file_descriptors_high: "alertFileDescriptorsHigh",
        geoip_missing: "alertGeoipMissing",
        prometheus_exposed: "alertPrometheusExposed",
        update_available: "alertUpdateAvailable",
    };
    const LINKS = {
        certificate_expired: "/tls", certificate_expiring: "/tls", certificate_renewal_failed: "/tls",
        acme_runtime: "/settings?tab=system-info", file_descriptors_high: "/settings?tab=system-info", geoip_missing: "/settings?tab=geoip",
        prometheus_exposed: "/settings?tab=prometheus", update_available: "/settings?tab=alerts",
    };
    function text(alert) {
        const key = KEYS[alert.kind];
        if (!key) return `${alert.kind}: ${alert.subject || ""}`;
        return t(key).replace("{subject}", alert.subject || "-").replace("{value}", alert.value ?? "-").replace("{threshold}", alert.threshold ?? "-").replace("{message}", alert.message || "-");
    }
    const list = status => Array.isArray(status?.alerts) ? status.alerts : null;
    function check(status) {
        const alerts = list(status);
        if (!alerts) return null;
        const important = alerts.filter(alert => alert.severity !== "info");
        const extra = details(status);
        if (!important.length) return { level: "ok", label: t("appHealthAlerts"), detail: t("appHealthAlertsNone"), extra };
        return { level: important.some(alert => alert.severity === "error") ? "error" : "warning", label: t("appHealthAlerts"), detail: t("alertsTitle").replace("{count}", important.length), extra };
    }
    let seen = null;
    function notify(status) {
        const alerts = list(status);
        if (!alerts) return;
        if (envelope?.config?.alerts?.notifications === false) { seen = new Set(alerts.map(alert => alert.key)); return; }
        const keys = new Set(alerts.map(alert => alert.key));
        if (seen === null) {
            seen = keys;
            const important = alerts.filter(alert => alert.severity !== "info");
            if (important.length) toast(t("alertsTitle").replace("{count}", important.length), important.some(alert => alert.severity === "error"));
            return;
        }
        for (const alert of alerts) if (!seen.has(alert.key) && alert.severity !== "info") toast(text(alert), alert.severity === "error");
        seen = keys;
    }
    function details(status) {
        const alerts = list(status) || [];
        if (!alerts.length) return null;
        const box = el("ul", undefined, "app-alert-list");
        for (const alert of alerts) {
            const item = el("li", undefined, `is-${alert.severity}`);
            item.append(el("span", alert.severity === "error" ? "!" : alert.severity === "info" ? "i" : "!", "app-alert-icon"), el("span", text(alert)));
            const link = LINKS[alert.kind];
            if (link) { const anchor = el("a", t("alertOpen")); anchor.href = link; item.append(anchor); }
            box.append(item);
        }
        return box;
    }
    return { text, check, notify, details, reset() { seen = null; } };
})();
