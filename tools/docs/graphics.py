#!/usr/bin/env python3
"""Draws the SVG graphics of the README and the guides into docs/images.

    python3 tools/docs/graphics.py

Needs only the Python standard library. The benchmark figures below are the ones published in
docs/PERFORMANCE.md (tools/bench/compare.sh); change both together.
"""

from html import escape
from pathlib import Path

OUT = Path(__file__).resolve().parents[2] / "docs" / "images"
FONT = "'Segoe UI',Roboto,'Helvetica Neue',Arial,'DejaVu Sans',sans-serif"
INK, MUTED, LINE, PAGE = "#191919", "#5c5c5c", "#8a8a8a", "#ffffff"
# fill, stroke
PLAIN = ("#f4f4f4", "#c4c4c4")
BLUE = ("#e4f0fd", "#257de0")
GREEN = ("#e3f5ec", "#1b8a5a")
ZONE = ("#fafafa", "#d9d9d9")

# proxy HTTP, proxy HTTPS, static HTTP, static HTTPS (requests per second, one CPU core)
RESULTS = {
    "RustProxy 0.54.1": (59976, 54249, 113004, 98949),
    "RustProxy 0.54.0": (57760, 50616, 43392, 39318),
    "HAProxy": (61286, 47789, None, None),
    "Nginx": (55142, 42388, 71714, 52530),
    "lighttpd": (22380, 18291, 162588, 76926),
    "Apache httpd": (20471, 14295, 20327, 15929),
    "Traefik": (15349, 15701, None, None),
    "Envoy": (15698, 14613, None, None),
    "Caddy": (12657, 11134, 16959, 17633),
}
CURRENT, PREVIOUS = "RustProxy 0.54.1", "RustProxy 0.54.0"


class Svg:
    def __init__(self, name, width, height, title, description):
        self.name = name
        self.parts = [
            f'<svg xmlns="http://www.w3.org/2000/svg" width="{width}" height="{height}" '
            f'viewBox="0 0 {width} {height}" role="img" font-family="{FONT}">',
            f"<title>{escape(title)}</title><desc>{escape(description)}</desc>",
            '<defs><marker id="a" viewBox="0 0 10 10" refX="9" refY="5" markerWidth="7" '
            'markerHeight="7" orient="auto-start-reverse">'
            f'<path d="M1 1L9 5L1 9" fill="none" stroke="{LINE}" stroke-width="1.6"/>'
            "</marker></defs>",
            f'<rect x=".5" y=".5" width="{width - 1}" height="{height - 1}" rx="10" '
            f'fill="{PAGE}" stroke="{ZONE[1]}"/>',
        ]
        self.text(28, 38, title, 19, bold=True)

    def text(self, x, y, value, size=13, bold=False, color=INK, anchor="start"):
        weight = ' font-weight="600"' if bold else ""
        self.parts.append(
            f'<text x="{x}" y="{y}" font-size="{size}"{weight} fill="{color}" '
            f'text-anchor="{anchor}">{escape(value)}</text>'
        )

    def zone(self, x, y, w, h, label=""):
        self.parts.append(
            f'<rect x="{x}" y="{y}" width="{w}" height="{h}" rx="10" fill="{ZONE[0]}" '
            f'stroke="{ZONE[1]}"/>'
        )
        if label:
            self.text(x + 16, y + 24, label, 13, bold=True, color=MUTED)

    def box(self, x, y, w, h, title, *lines, style=PLAIN):
        self.parts.append(
            f'<rect x="{x}" y="{y}" width="{w}" height="{h}" rx="7" fill="{style[0]}" '
            f'stroke="{style[1]}"/>'
        )
        top = y + h / 2 - len(lines) * 8.5 + 5
        self.text(x + w / 2, top, title, 14, bold=True, anchor="middle")
        for index, line in enumerate(lines):
            self.text(x + w / 2, top + 17 * (index + 1), line, 12, color=MUTED, anchor="middle")

    def arrow(self, *points, both=False, dashed=False):
        path = "M" + "L".join(f"{x} {y}" for x, y in points)
        extra = ' marker-start="url(#a)"' if both else ""
        extra += ' stroke-dasharray="5 4"' if dashed else ""
        self.parts.append(
            f'<path d="{path}" fill="none" stroke="{LINE}" stroke-width="1.5" '
            f'marker-end="url(#a)"{extra}/>'
        )

    def swatch(self, x, y, color, label, border=None):
        self.parts.append(
            f'<rect x="{x}" y="{y - 10}" width="12" height="12" rx="3" fill="{color}" '
            f'stroke="{border or color}"/>'
        )
        self.text(x + 19, y, label, 12, color=MUTED)

    def save(self):
        (OUT / self.name).write_text("\n".join(self.parts) + "\n</svg>\n", encoding="utf-8")


def architecture():
    s = Svg("architecture.svg", 960, 500, "How RustProxy works",
            "Clients reach listeners, a request pipeline and one of the sources. The panel, "
            "certificates, statistics and Docker discovery belong to the same service.")
    s.zone(210, 60, 510, 412, "RustProxy")
    for y, name, note in ((100, "Browsers, API clients", "HTTP/1.1, HTTP/2, HTTP/3"),
                          (246, "TCP and UDP clients", "any protocol"),
                          (376, "Administrator", "browser, API token")):
        s.box(24, y, 156, 62, name, note)
    s.box(230, 100, 130, 62, "Listeners", "TLS, HTTP/2, QUIC", style=BLUE)
    s.box(390, 100, 150, 122, "Request pipeline", "Vhost and location", "access, login",
          "HTTP policies", "headers, compression", style=BLUE)
    s.box(570, 100, 130, 38, "Load balancing", style=BLUE)
    s.box(570, 146, 130, 34, "Cache", style=BLUE)
    s.box(570, 188, 130, 34, "Web Server", style=BLUE)
    s.box(230, 246, 470, 62, "Streams", "TCP/UDP balancing, TLS termination, limits", style=BLUE)
    s.box(230, 340, 130, 62, "Panel and API", "127.0.0.1:9090", style=GREEN)
    s.box(390, 334, 150, 38, "Configuration", style=GREEN)
    s.box(550, 334, 150, 38, "Certificates", style=GREEN)
    s.box(390, 380, 150, 38, "Statistics, logs", style=GREEN)
    s.box(550, 380, 150, 38, "Docker discovery", style=GREEN)
    s.box(780, 88, 156, 62, "Applications", "HTTP/1.1, HTTP/2, H2C")
    s.box(780, 170, 156, 62, "Files, PHP-FPM", "FastCGI, CGI")
    s.box(780, 246, 156, 62, "TCP/UDP servers", "databases, mail, DNS")
    s.arrow((180, 131), (226, 131))
    s.arrow((360, 131), (386, 131))
    s.arrow((540, 119), (566, 119))
    s.arrow((540, 163), (566, 163))
    s.arrow((540, 205), (566, 205))
    s.arrow((700, 119), (776, 119))
    s.arrow((700, 205), (776, 205))
    s.arrow((180, 277), (226, 277))
    s.arrow((700, 277), (776, 277))
    s.arrow((180, 392), (205, 392), (205, 371), (226, 371))
    s.arrow((360, 371), (386, 371))
    s.swatch(230, 446, BLUE[0], "traffic", BLUE[1])
    s.swatch(300, 446, GREEN[0], "management", GREEN[1])
    s.save()


def request_paths():
    s = Svg("request-paths.svg", 960, 390, "Two request paths, chosen automatically",
            "Simple requests take the short path. All others, and every backend failure, "
            "continue on the general path with everything already read.")
    s.box(24, 158, 130, 62, "Client", "any protocol")
    s.box(190, 158, 160, 62, "Read the request", "is it simple?", style=PLAIN)
    s.zone(400, 60, 536, 132, "Short path: simple GET and HEAD over HTTP/1.1")
    s.box(416, 100, 156, 72, "One task", "route, IP rules,", "limits, balancing", style=BLUE)
    s.box(594, 100, 156, 72, "Source", "backend, small file", "or memory cache")
    s.box(772, 100, 148, 72, "One write", "compression, log,", "statistics", style=BLUE)
    s.zone(400, 236, 536, 130, "General path: every feature")
    s.box(416, 276, 156, 72, "Full pipeline", "login, policies,", "full cache", style=GREEN)
    s.box(594, 276, 156, 72, "Any source", "backend, cache,", "files, PHP, tunnel")
    s.box(772, 276, 148, 72, "Response", "transformation,", "compression, log", style=GREEN)
    s.arrow((154, 189), (186, 189))
    s.arrow((350, 176), (376, 176), (376, 136), (412, 136))
    s.arrow((350, 202), (376, 202), (376, 312), (412, 312))
    for y in (136, 312):
        s.arrow((572, y), (590, y))
        s.arrow((750, y), (768, y))
    s.arrow((672, 172), (672, 272), dashed=True)
    s.text(684, 219, "backend error or retry", 12, color=MUTED)
    s.text(368, 154, "yes", 12, color=MUTED, anchor="end")
    s.text(368, 232, "no", 12, color=MUTED, anchor="end")
    s.save()


def before_after():
    s = Svg("before-after-0540.svg", 960, 520, "What changed in 0.54.0 for a simple request",
            "Seven stages up to 0.53.2 compared with the short path. Blue stages are new.")
    s.text(250, 76, "Up to 0.53.2: 29,807 requests/s", 14, bold=True, anchor="middle")
    s.text(710, 76, "Since 0.54.0: 57,213 requests/s", 14, bold=True, anchor="middle")
    left = [("Hyper server", "reads and parses the request"), ("axum router", "extra layer"),
            ("Full forwarding", "all features, every request"),
            ("Hyper client", "hands over to a separate task"), ("Backend", "HTTP/1.1"),
            ("Response", "several wrappers, own write")]
    right = [("Short path", "direct read, httparse"), None,
             ("Only the needed steps", "route, IP rules, headers, balancing"),
             ("Own HTTP/1 transport", "same task, no hand-over"), ("Backend", "HTTP/1.1"),
             ("Response", "one write, grouped with others")]
    for x, column in ((110, left), (570, right)):
        previous = None
        for index, item in enumerate(column):
            y = 94 + index * 66
            if item is None:
                continue
            style = BLUE if x == 570 and item[0] != "Backend" else PLAIN
            s.box(x, y, 280, 46, item[0], item[1], style=style)
            if previous is not None:
                s.arrow((x + 140, previous + 46), (x + 140, y - 3))
            previous = y
    s.swatch(110, 500, BLUE[0], "new in 0.54.0", BLUE[1])
    s.swatch(230, 500, PLAIN[0], "unchanged or old layout", PLAIN[1])
    s.save()


def general_path():
    s = Svg("traffic-flow.svg", 960, 560, "Order of the steps on the general path",
            "A request passes identification, access rules, routing and login before the source. "
            "Any step can refuse or answer it.")
    rows = [
        ("Identify", [("ACME challenge", "answered at once"), ("Vhost", "host name, listener"),
                      ("Global filters", "Content-Type,", "User-Agent, method"),
                      ("Client address", "trusted proxies,", "Cloudflare")], PLAIN),
        ("Access", [("Vhost filters", "Content-Type,", "User-Agent, method"),
                    ("Global access", "countries, ACL,", "rate limit"),
                    ("Vhost access", "countries, ACL,", "rate limit"),
                    ("Redirects", "canonical host,", "HTTPS, purge")], PLAIN),
        ("Route", [("Policies", "pre_route"), ("Location", "path, conditions"),
                   ("Location access", "countries, ACL,", "rate limit"),
                   ("Login", "Basic, Forward", "Auth, OIDC")], PLAIN),
        ("Source", [("Policies", "request"), ("Fixed answer", "page or redirect"),
                    ("Web Service", "files, PHP,", "FastCGI"),
                    ("Backend pool", "member, cache,", "backend")], BLUE),
        ("Response", [("Backend rules", "policies:", "backend_response"),
                      ("Store", "transformation,", "cache"),
                      ("Deliver", "policies: deliver,", "compression"),
                      ("Finish", "headers, log,", "statistics")], GREEN),
    ]
    for index, (name, boxes, style) in enumerate(rows):
        y = 62 + index * 96
        s.text(28, y + 40, name, 14, bold=True, color=MUTED)
        for column, box in enumerate(boxes):
            x = 124 + column * 206
            s.box(x, y, 178, 70, *box, style=style)
            if column and name != "Source":
                s.arrow((x - 28, y + 35), (x - 4, y + 35))
        if index:
            s.arrow((831, y - 26), (831, y - 13), (213, y - 13), (213, y - 3))
    y = 62 + 3 * 96
    s.arrow((302, y + 35), (326, y + 35))
    s.text(522, y + 40, "or", 12, color=MUTED, anchor="middle")
    s.text(728, y + 40, "or", 12, color=MUTED, anchor="middle")
    s.save()


def cache_flow():
    s = Svg("cache-flow.svg", 960, 440, "What the cache decides",
            "Five outcomes of a cache lookup and whether the backend is contacted.")
    s.box(24, 208, 140, 62, "Cache lookup", "memory, then disk", style=BLUE)
    rows = [
        ("HIT", "fresh copy", "no backend request"),
        ("STALE", "old copy, still allowed", "refreshed in the background"),
        ("REVALIDATED", "old copy, must be checked", "backend answers 304, copy kept"),
        ("MISS", "no copy", "backend, then stored if allowed"),
        ("BYPASS", "caching not allowed here", "backend, not stored"),
    ]
    for index, (name, condition, action) in enumerate(rows):
        y = 62 + index * 74
        s.box(236, y, 200, 54, name, condition, style=GREEN if index < 3 else PLAIN)
        s.box(484, y, 260, 54, "Backend" if index else "No backend", action)
        s.box(792, y, 144, 54, "Client", "copy" if index < 3 else "backend answer")
        s.arrow((164, 239), (200, 239), (200, y + 27), (232, y + 27))
        s.arrow((436, y + 27), (480, y + 27))
        s.arrow((744, y + 27), (788, y + 27))
    s.save()


def cache_lifecycle():
    s = Svg("cache-lifecycle.svg", 960, 330, "Life of a cached object",
            "Fresh until its TTL ends, then grace, then only as a reserve for backend failures.")
    s.text(28, 62, "Example: max-age=600, default grace of 60 seconds, stale-if-error=86400", 13,
           color=MUTED)
    phases = [
        (40, 330, "Fresh", "HIT from memory", "no backend request", GREEN),
        (374, 200, "Grace", "old copy at once", "refresh in the background", BLUE),
        (578, 230, "Reserve", "backend is asked first", "copy only if it fails", PLAIN),
        (812, 108, "Removed", "next request", "is a MISS", ZONE),
    ]
    for x, width, name, first, second, style in phases:
        s.box(x, 92, width, 92, name, first, second, style=style)
    s.arrow((40, 212), (922, 212))
    for x, label in ((40, "stored"), (372, "TTL ends"), (576, "grace ends"), (810, "limit ends")):
        s.parts.append(f'<path d="M{x} 206v12" stroke="{LINE}" stroke-width="1.5"/>')
        s.text(x, 236, label, 13, anchor="start" if x == 40 else "middle")
    s.text(28, 276, "A successful refresh starts the cycle again. PURGE, BAN, a tag or lack of memory "
                    "can remove the object earlier.", 13)
    s.text(28, 300, "With COLD enabled, objects that leave memory can stay on disk and return "
                    "on the next request.", 13)
    s.save()


def bars(name, title, note, panels, height):
    s = Svg(name, 960, height, title, note)
    s.text(28, 60, "Requests per second on one CPU core, 1 KiB response, 64 connections. "
                   "Higher is better.", 13, color=MUTED)
    for panel, (label, column) in enumerate(panels):
        left = 28 + panel * 466
        axis, room = left + 128, 236
        rows = sorted(((v[column], k) for k, v in RESULTS.items() if v[column]), reverse=True)
        top = rows[0][0]
        s.text(left, 96, label, 15, bold=True)
        for index, (value, server) in enumerate(rows):
            y = 112 + index * 30
            color = {CURRENT: "#257de0", PREVIOUS: "#9cc4f2"}.get(server, "#b4b4b4")
            width = value / top * room
            s.text(axis - 10, y + 14, server, 13, bold=server == CURRENT, anchor="end")
            s.parts.append(
                f'<path d="M{axis} {y}h{width - 4:.1f}a4 4 0 0 1 4 4v10a4 4 0 0 1 -4 4'
                f'h-{width - 4:.1f}z" fill="{color}"/>'
            )
            s.text(axis + width + 8, y + 14, f"{value:,}", 13, bold=server == CURRENT)
        s.parts.append(
            f'<path d="M{axis} 106v{len(rows) * 30 + 2}" stroke="{LINE}" stroke-width="1"/>'
        )
    y = height - 22
    s.swatch(28, y, "#257de0", "this release")
    s.swatch(140, y, "#9cc4f2", "previous release")
    s.swatch(276, y, "#b4b4b4", "other servers")
    s.text(932, y, "25 December 2026, tools/bench/compare.sh", 12, color=MUTED, anchor="end")
    s.save()


def main():
    OUT.mkdir(parents=True, exist_ok=True)
    architecture()
    request_paths()
    before_after()
    general_path()
    cache_flow()
    cache_lifecycle()
    bars("performance-proxy.svg", "Reverse proxy performance",
         "RustProxy 0.54.1 is level with Nginx and HAProxy over HTTP and ahead over HTTPS.",
         (("HTTP", 0), ("HTTPS", 1)), 430)
    bars("performance-static.svg", "Static file performance",
         "RustProxy 0.54.1 is behind lighttpd over HTTP and the fastest over HTTPS.",
         (("HTTP", 2), ("HTTPS", 3)), 340)


if __name__ == "__main__":
    main()
