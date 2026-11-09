// Collapsible left menu. On wide screens (above 1300 px) the account preference
// sidebar_collapsed shows the menu as a narrow rail (logo, section numbers or icons,
// status dot). Between 851 and 1300 px the menu is always a rail and the toggle
// opens it temporarily as an overlay (closed by choosing a section, clicking
// outside or Esc). At 850 px and below the existing mobile menu is used.
window.rustProxySidebar = (() => {
    const root = document.documentElement;
    const sidebar = document.querySelector(".sidebar");
    const toggle = document.getElementById("sidebar-collapse-toggle");
    if (!sidebar || !toggle) return { applyPreference() { }, refresh() { } };
    const desktop = window.matchMedia("(min-width: 851px)");
    const rail = window.matchMedia("(min-width: 851px) and (max-width: 1300px)");
    const label = key => (typeof t === "function" ? t(key) : key);
    let preferred = false, peek = false;

    function render() {
        if (!desktop.matches || !rail.matches) peek = false;
        const collapsed = desktop.matches && (rail.matches ? !peek : preferred);
        root.classList.toggle("sidebar-collapsed", collapsed);
        root.classList.toggle("sidebar-peek", peek);
        const key = collapsed ? "sidebarExpand" : "sidebarCollapse";
        toggle.setAttribute("aria-expanded", String(!collapsed));
        toggle.setAttribute("aria-label", label(key));
        toggle.title = label(key);
        toggle.querySelector(".sidebar-collapse-label").textContent = label(key);
        toggle.querySelector(".sidebar-collapse-icon").textContent = collapsed ? "»" : "«";
        for (const nav of sidebar.querySelectorAll(".nav")) {
            if (collapsed) nav.title = nav.querySelector("b")?.textContent.replace(/\s+/g, " ").trim() || "";
            else nav.removeAttribute("title");
        }
    }
    function setPeek(open) {
        if (peek === open) return;
        peek = open;
        render();
    }
    toggle.addEventListener("click", event => {
        event.stopPropagation();
        if (rail.matches) { setPeek(!peek); return; }
        preferred = !preferred;
        render();
        window.rustProxyPreferences?.update?.({ sidebar_collapsed: preferred })?.catch?.(() => { });
    });
    sidebar.querySelectorAll(".nav, .brand").forEach(item => item.addEventListener("click", () => setPeek(false)));
    document.addEventListener("click", event => { if (peek && !sidebar.contains(event.target)) setPeek(false); });
    document.addEventListener("keydown", event => { if (event.key === "Escape" && peek) { setPeek(false); toggle.focus(); } });
    desktop.addEventListener?.("change", render);
    rail.addEventListener?.("change", render);
    render();
    return {
        applyPreference(value) { preferred = value === true; render(); },
        refresh: render,
    };
})();
