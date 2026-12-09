"""Synthetic, deterministic RustProxy panel fixtures. No production data is used."""
from __future__ import annotations

from datetime import datetime, timezone
from copy import deepcopy
import json
from pathlib import Path

ROOT = Path(__file__).resolve().parents[2]


def vhost(identifier, host, backends, *, cert="wildcard-demo", enabled=True, cache=True):
    return {
        "id": identifier, "enabled": enabled, "frontend": {"hosts": [host], "listener_ids": ["public-https", "public-http"]},
        "certificate_id": cert, "backends": [
            {"id": f"{identifier}-{i+1}", "url": url, "enabled": True, "weight": 100, "preserve_host": True}
            for i, url in enumerate(backends)
        ],
        "load_balancing": {"algorithm": "round_robin", "health_check": {"mode": "http", "path": "/health", "interval_ms": 5000, "timeout_ms": 2000, "fall": 2, "rise": 2}},
        "routes": [{"id": "main", "enabled": True, "path_prefix": "/"}],
        "cache": {"enabled": cache, "default_ttl_seconds": 180, "max_ttl_seconds": 3600},
        "compression": {"gzip": True, "br": True},
    }


CONFIG = {
    "vhosts": [
        vhost("shop", "shop.example.test", ["http://10.2.0.11:8080", "http://10.2.0.12:8080"]),
        vhost("api", "api.example.test", ["http://10.2.0.21:3000", "http://10.2.0.22:3000"], cache=False),
        vhost("dashboard", "dash.example.test", ["http://10.2.0.31:4000"], cache=False),
        vhost("media", "cdn.example.test", ["http://10.2.0.41:8080"], cache=True),
    ],
    "listeners": {"endpoints": [
        {"id": "public-http", "name": "HTTP :80", "scope": "public", "enabled": True, "binding": {"address": "0.0.0.0:80", "tls": False, "http2": False}},
        {"id": "public-https", "name": "HTTPS :443", "scope": "public", "enabled": True, "binding": {"address": "0.0.0.0:443", "tls": True, "http2": True}},
    ]},
    "tls": {"default_certificate": "wildcard-demo", "certificates": [
        {"id": "wildcard-demo", "hosts": ["*.example.test", "example.test"], "covered_hosts": ["*.example.test", "example.test"], "cert_file": "wildcard-demo.pem", "key_file": "wildcard-demo.key", "issuer": None},
        {"id": "api-demo", "hosts": ["api.example.test"], "covered_hosts": ["api.example.test"], "cert_file": "api-demo.pem", "key_file": "api-demo.key", "issuer": None},
        {"id": "staging-demo", "hosts": ["staging.example.test"], "covered_hosts": ["staging.example.test"], "cert_file": "staging-demo.pem", "key_file": "staging-demo.key", "issuer": None},
    ]},
    "web_services": [
        {"id": "landing", "name": "Landing / static", "enabled": True, "document_root": "/srv/www/landing/public", "mode": "static", "index_files": ["index.html"], "try_files": ["$uri", "$uri/", "/index.html"]},
        {"id": "portal", "name": "Customer portal", "enabled": True, "document_root": "/srv/www/portal/public", "mode": "static", "index_files": ["index.html"]},
    ],
    "redirects": [
        {"id": "redirect-www", "enabled": True, "frontend": {"hosts": ["www.example.test"], "listener_ids": ["public-https"]}, "destination": "https://example.test/", "status": 301, "certificate_id": "wildcard-demo"},
        {"id": "redirect-legacy", "enabled": True, "frontend": {"hosts": ["old.example.test"], "listener_ids": ["public-http"]}, "destination": "https://shop.example.test/", "status": 301},
    ],
    "not_found_hosts": [
        {"id": "missing", "enabled": True, "frontend": {"hosts": ["missing.example.test"], "listener_ids": ["public-https"]}, "certificate_id": "wildcard-demo"},
    ],
    "streams": [
        {"id": "postgres", "name": "PostgreSQL", "enabled": True, "protocol": "tcp", "listen": "0.0.0.0:5432", "backends": [{"id": "db-primary", "address": "10.2.1.10:5432", "enabled": True}]},
        {"id": "dns", "name": "DNS relay", "enabled": True, "protocol": "udp", "listen": "0.0.0.0:5353", "backends": [{"id": "dns-primary", "address": "10.2.1.20:53", "enabled": True}]},
    ],
    "acl_profiles": [
        {"id": "admin-only", "name": "Admin IP access", "default": "deny", "rules": [{"action": "allow", "network": "192.0.2.0/24"}]},
        {"id": "public-traffic", "name": "Public traffic", "default": "allow", "rules": [{"action": "deny", "network": "198.51.100.0/24"}]},
    ],
    "docker_agents": {"agents": [
        {"id": "demo-docker", "name": "Demo Docker node", "enabled": True,
         "endpoint": "http://192.0.2.15:9081", "token": "mock-only-invalid-token",
         "domains": ["apps.example.test"], "poll_interval_seconds": 30,
         "listener_ids": ["public-https", "public-http"], "certificate_ids": ["wildcard-demo"],
         "default_target_ip": "192.0.2.15", "assignments": [
             {"service_key": "container:catalog:8080/tcp", "hostname": "catalog",
              "enabled": True, "scheme": "http", "preserve_host": True,
              "force_ssl": True, "websockets": True}
         ]}
    ]},
    "host_policies": [],
    "cache": {"enabled": True, "max_entries": 50000, "max_bytes": 268435456, "default_ttl_seconds": 120, "cold": {"enabled": True, "max_bytes": 10737418240}},
    "transform": {"enabled": True, "max_inflight": 32, "memory_budget_bytes": 134217728},
    "logging": {"enabled": True, "capture_country": True, "capture_user_agent": True, "live_enabled": True, "file": {"enabled": True}},
    "prometheus": {"enabled": True},
    "administration": {"listen": "127.0.0.1:9090", "session_ttl_seconds": 7200},
    "global_security": {},
    "pages": {}, "headers": {}, "forwarding": {}, "geoip": {}, "local_metrics": {"enabled": True, "retention_hours": 720, "sample_seconds": 5,
        "detail": 120, "vhost_enabled": True, "backend_enabled": True,
        "web_enabled": True, "docker_enabled": True},
}

DASHBOARD_DEFAULTS = json.loads((ROOT / "src/admin/web/dashboard-defaults.json").read_text("utf-8"))

PREFS = {
    "dashboard_widgets": DASHBOARD_DEFAULTS["dashboard_widgets"],
    "dashboard_hidden_widgets": DASHBOARD_DEFAULTS["dashboard_hidden_widgets"],
    "overview_samples": DASHBOARD_DEFAULTS.get("overview_samples", 90),
    "theme": "dark", "font": "theme", "language": "en_US", "ui_scale": 90,
    "time_format": "24h", "chart_style": "default", "chart_axes": True, "chart_tooltips": False,
    "interface_icons": False, "logo_animation": False, "stable_dialog_position": True,
    "switch_controls": True, "button_style": "normal", "corner_style": "default", "table_density": "normal",
    "dashboard_density": "compact", "dashboard_auto_fit": True, "sidebar_collapsed": False,
    "refresh": {"live_enabled": True, "overview_seconds": 3, "traffic_seconds": 5, "cache_seconds": 5, "system_info_seconds": 60},
}


def metrics(tick=0):
    t = int(tick)
    return {
        "requests": 4281692 + 95 * t, "active": 38 + t % 9, "active_connections": 173 + t % 16,
        "errors": 1812 + t // 5, "bytes_in": 7659231450 + 12700 * t, "bytes_out": 18562009112 + 118300 * t,
        "http1_requests": 852142 + 15 * t, "http2_requests": 3060011 + 68 * t,
        "http3_requests": 369539 + 12 * t, "http2_active_connections": 97,
        "websocket_active": 26, "websocket_total": 24813 + t, "websocket_h1_active": 4,
        "websocket_h2_active": 17, "websocket_h3_active": 5, "tls_handshake_errors": 9,
        "cache_hits": 3119210 + 67 * t, "cache_misses": 510321 + 15 * t,
        "status_2xx": 4131433 + 93*t, "status_3xx": 72100 + t,
        "status_4xx": 75100 + t, "status_5xx": 3059,
    }


def cache_metrics(tick=0):
    return {
        "enabled": True, "entries": 14263, "bytes": 186290181, "used_bytes": 186290181,
        "max_bytes": 268435456, "capacity_bytes": 268435456, "hits": 3119210 + 67*tick,
        "misses": 510321 + 15*tick, "bypasses": 132204 + 4*tick,
        "cold_enabled": True, "cold_entries": 85210, "cold_bytes": 4891237862,
        "cold_limit_bytes": 10737418240, "cold_limit_entries": 300000,
        "evictions": 814, "purges": 28,
    }


def make_status(tick=0, revision=17):
    m = metrics(tick)
    cache = cache_metrics(tick)
    system = {
        "platform": "linux", "environment": "Linux x86_64", "cpu_percent": 21.7,
        "process_cpu_percent": 7.3 + tick % 5, "process_rss_bytes": 416349184,
        "memory_total_bytes": 17179869184, "memory_used_bytes": 9472886784,
        "system_swap_total_bytes": 2147483648, "system_swap_used_bytes": 105906176,
        "load_average": [0.83, 0.74, 0.62], "system_uptime_seconds": 1890500,
        "network_rx_bytes_per_second": 2814000, "network_tx_bytes_per_second": 4763000,
        "open_fds": 187, "max_fds": 1048576, "process_threads": 19,
    }
    pools = [
        {"id": host["id"], "members": [{
            "id": be["id"], "url": be["url"], "status": "healthy", "enabled": True, "active": 3,
            "requests": 18020 + tick*4, "errors": 7, "latency_ms": 14.5+idx*3,
            "bytes_in": 12003404, "bytes_out": 30240010, "http_2xx_total": 17000,
            "http_5xx_total": 4, "timeouts_total": 2, "max_concurrent_requests": 128,
            "health_mode": "http", "last_probe_ms": 12,
        } for idx, be in enumerate(host["backends"])]}
        for host in CONFIG["vhosts"]
    ]
    live = {"sampled_at_ms": 1796817600000 + 1000*tick, **system,
            "network_interfaces": [{"name": "eth0", "rx_bytes_per_second": 2814000, "tx_bytes_per_second": 4763000}]}
    return {
        "version": "0.47.5", "project": "RustProxy", "mode": "standalone", "uptime_seconds": 1298518 + tick,
        "revision": revision, "proxy_listen": "0.0.0.0:80", "admin_listen": "127.0.0.1:9090", "tls_listen": "0.0.0.0:443",
        "vhosts": len(CONFIG["vhosts"]), "backends": 7, "routes": 5, "enabled_routes": 5,
        "redirect_hosts": 2, "not_found_hosts": 1,
        "metrics": m, "cache": cache,
        "listeners": {"active_endpoints": CONFIG["listeners"]["endpoints"], "desired_endpoints": CONFIG["listeners"]["endpoints"], "named_endpoints": CONFIG["listeners"]["endpoints"], "restart_required": False},
        "streams": {"active": CONFIG["streams"], "desired": CONFIG["streams"], "restart_required": False,
            "metrics": {"postgres": {"sessions_total": 5431, "sessions_completed": 5400, "active": 31, "errors": 2, "bytes_in": 168124000, "bytes_out": 241230000}, "dns": {"sessions_total": 9180, "active": 3, "errors": 0, "bytes_in": 1234000, "bytes_out": 2835000}}},
        "backend_pools": pools, "vhost_metrics": {
            v["id"]: {"requests": 1042570+tick*20, "errors": 101, "bytes_in": 121312222, "bytes_out": 875010100, "active": 12} for v in CONFIG["vhosts"]
        },
        "vhost_cache_totals": {}, "backend_pool_domains": {}, "web_server_metrics": {},
        "logging": {"settings": CONFIG["logging"], "sinks": [], "error_file": {}},
        "docker": {"agents": [{"id": "demo-docker", "name": "Demo Docker node", "enabled": True,
                     "ok": True, "services": 1, "published_pool_ids": ["demo-catalog"],
                     "system": {"cpu_count": 4, "cpu_percent": 22.4,
                                "memory_total_bytes": 4294967296, "memory_used_bytes": 1731235840,
                                "load1": 0.6, "network_rx_bytes_per_second": 415000,
                                "network_tx_bytes_per_second": 920000}}],
                   "pools": [], "routes": [], "alerts": []},
        "alerts": [], "geoip": {"loaded": True, "countries": 249, "database": "GeoLite2-Country", "updated_at": 1796600000},
        "software_update": {"update_available": False, "current_version": "0.47.5"},
        "features": {"http1": True, "http2": True, "http3": True, "cache": True, "websocket": True, "local_metrics_history": True, "docker": True, "prometheus_exporter": True},
        "memory_accounting": {"non_cache_rss_bytes": 268435456, "cache_hot_limit_bytes": 268435456, "transform_budget_bytes": 134217728, "process_rss_bytes": 416349184},
        "transform_resources": {"memory_budget_bytes": 134217728, "max_inflight": 32, "memory_used_bytes": 17301504},
        "transform_metrics": {"applied": 189321+tick*8, "cache_hits": 80420+tick*3, "errors": 4},
        "system": system, "runtime": {"uptime_seconds": 1298518, "worker_threads": 8}, "live_system": live,
        "administration": {"active": CONFIG["administration"], "desired": CONFIG["administration"], "restart_required": False},
        "prometheus": {"active": CONFIG["prometheus"], "desired": CONFIG["prometheus"], "restart_required": False},
        "local_metrics": CONFIG["local_metrics"],
    }


def traffic_data(tick=0):
    data = {
        "requests": 4080924+tick*52, "errors": 1242, "response_bytes": 18640021932, "request_bytes": 536140095,
        "mean_duration_ms": 24.9, "countries": [
            {"value": "PL", "count": 1953100}, {"value": "DE", "count": 780900}, {"value": "US", "count": 590700},
            {"value": "FR", "count": 320580}, {"value": "NL", "count": 191440}, {"value": "GB", "count": 118200},
        ],
        "user_agents": [{"value": "Chrome", "count": 1933700}, {"value": "Firefox", "count": 893100}, {"value": "Safari", "count": 690500}, {"value": "curl/8.x", "count": 91500}],
        "client_ips": [{"value": "192.0.2.41", "count": 93200}, {"value": "198.51.100.22", "count": 78200}, {"value": "203.0.113.17", "count": 51220}],
        "paths": [{"value": "/", "count": 911800}, {"value": "/api/v1/catalog", "count": 704100}, {"value": "/assets/app.js", "count": 615300}, {"value": "/products", "count": 201200}],
        "routes": [{"value": "shop / main", "count": 1453000}, {"value": "api / main", "count": 823000}, {"value": "media / main", "count": 520000}],
        "methods": [{"value": "GET", "count": 3010100}, {"value": "POST", "count": 721000}, {"value": "HEAD", "count": 349824}],
        "statuses": [{"value": "2xx", "count": 3821110}, {"value": "3xx", "count": 201981}, {"value": "4xx", "count": 51100}, {"value": "5xx", "count": 6733}],
        "cache": [{"value": "HIT", "count": 2680000}, {"value": "MISS", "count": 897000}, {"value": "BYPASS", "count": 503924}],
    }
    return {"revision": 17, "catalog_version": "mock-v1", "scope": "*", "since": "process_start",
            "settings": {"capture_country": True, "capture_user_agent": True}, "geoip": {"loaded": True},
            "analytics": {"queue_dropped": 0, "data": data},
            "vhosts": [{"id": v["id"], "label": f'{v["id"]} / {v["frontend"]["hosts"][0]}', "hosts": v["frontend"]["hosts"]} for v in CONFIG["vhosts"]]}


def cache_data(tick=0):
    domains = [
        {"domain": "shop.example.test", "host": "shop.example.test", "hot_entries": 8320, "cold_entries": 41790, "hits": 1910300, "misses": 312200, "bypasses": 28100, "hot_bytes": 96000000, "cold_bytes": 3020000000},
        {"domain": "cdn.example.test", "host": "cdn.example.test", "hot_entries": 5943, "cold_entries": 43420, "hits": 1208910, "misses": 198121, "bypasses": 104104, "hot_bytes": 90290181, "cold_bytes": 1871237862},
    ]
    objects = [{"key": f"https://{domain}/assets/{i}.js", "domain": domain, "size_bytes": 1200+i*300,
                "age_seconds": 12+i*3, "ttl_seconds": 180, "tier": "hot", "hits": i*9}
               for domain in ["shop.example.test", "cdn.example.test"] for i in range(1, 5)]
    return {"revision": 17, "catalog_version": "mock-v1", "metrics": cache_metrics(tick),
            "request_outcomes": {"hits": 3119210+tick*67, "misses": 510321+tick*15, "bypasses": 132204+tick*4},
            "dashboard": {"domains": domains, "objects": objects, "matching_objects": len(objects), "total_objects": len(objects)},
            "bans": [], "settings": CONFIG["cache"],
            "vhosts": [{"id": v["id"], "hosts": v["frontend"]["hosts"], "label": v["id"], "settings": v["cache"], "metrics": cache_metrics(tick)} for v in CONFIG["vhosts"]]}


def certificate_inventory(revision=17):
    now = datetime.now(tz=timezone.utc)
    expiring = {"staging-demo": 18}
    certs = []
    for c in CONFIG["tls"]["certificates"]:
        d = expiring.get(c["id"], 74)
        certs.append({**deepcopy(c), "certificate_issuer": "Demo Certificate Authority (synthetic)",
                      "not_after_unix": int(now.timestamp()) + 86400*d, "not_before_unix": int(now.timestamp()) - 86400*15,
                      "days_remaining": d, "key_algorithm": "ECDSA P-256", "expiry_status": "warning" if d < 30 else "valid",
                      "default": c["id"] == "wildcard-demo", "renewal": None,
                      "assigned_vhosts": [{"id": v["id"], "hosts": v["frontend"]["hosts"]} for v in CONFIG["vhosts"] if v.get("certificate_id") == c["id"]]})
    return {"revision": revision, "certificates": certs, "acme": True, "providers": ["http01", "cloudflare", "ovh", "rfc2136"]}


def logs_data(tick=0):
    rows = []
    for index in range(50):
        status = (200, 200, 200, 304, 200, 404, 200, 502)[index % 8]
        vhost = CONFIG["vhosts"][index % len(CONFIG["vhosts"])]["frontend"]["hosts"][0]
        rows.append({"time": 1796817600 + tick - index * 3, "method": ("GET", "POST", "GET")[index % 3],
                     "path": ("/", "/api/v1/products", "/assets/site.css", "/health")[index % 4],
                     "status": status, "vhost": vhost, "host": vhost, "remote_ip": f"192.0.2.{10+index%75}",
                     "client_ip": f"192.0.2.{10+index%75}", "backend": "shop-1", "duration_ms": 12+index%20,
                     "response_bytes": 4120+index*17, "request_bytes": 200+index, "cache_status": "HIT" if index%3 else "MISS", "protocol": "h2"})
    return {"entries": rows, "capacity": 4096, "window": 60, "dropped": 0}


def deep(value):
    return deepcopy(value)

# Screenshot-only observability fixtures. These are deliberately generated from
# TEST-NET domains/IPs and never read live proxy state or external services.
METRIC_PATHS = [
    "/metrics/requests", "/metrics/status_2xx", "/metrics/status_4xx", "/metrics/status_5xx",
    "/metrics/bytes_in", "/metrics/bytes_out", "/metrics/cache_hits", "/metrics/cache_misses",
    "/metrics/http1_requests", "/metrics/http2_requests", "/metrics/http3_requests",
    "/metrics/websocket_total", "/metrics/active_connections", "/metrics/tls_handshake_errors",
    "/cache/hits", "/cache/misses", "/cache/entries", "/cache/bytes", "/cache/cold_bytes",
    "/system/cpu_percent", "/system/process_cpu_percent", "/system/process_rss_bytes",
    "/system/memory_used_bytes", "/system/memory_total_bytes", "/system/open_fds",
    "/live_system/cpu_percent", "/live_system/process_cpu_percent", "/live_system/process_rss_bytes",
    "/live_system/network_rx_bytes_per_second", "/live_system/network_tx_bytes_per_second",
    "/transform_metrics/applied", "/transform_metrics/cache_hits", "/transform_metrics/errors",
]


def metric_value(path, index):
    """Monotonic counters and smoothly varying gauges for local-history charts."""
    import math
    part, name = path.split('/', 2)[1:]
    m = metrics(index * 9)
    status = make_status(index * 9)
    values = status.get(part) or {}
    value = values.get(name, m.get(name, 0))
    if name.endswith('_percent'):
        return round(28.0 + 8.5 * math.sin(index / 5 + len(name) / 7), 2)
    if name.endswith('_per_second'):
        return int(3300000 + 540000 * math.sin(index / 7))
    if name in ('process_rss_bytes', 'memory_used_bytes'):
        return int(value + 8192 * index)
    return value


def metric_history(query):
    """Return API-compatible captured samples with value variation in demo time."""
    import time
    seconds = min(max(int(query.get('seconds', ['3600'])[0]), 60), 86400)
    requested = int(query.get('step', ['0'])[0])
    step = requested or max(5, (seconds + 79) // 80)
    step = max(5, step)
    until = min(int(time.time()), int(query.get('until', [str(int(time.time()))])[0]))
    until = until - until % step
    after = int(query.get('after', ['0'])[0])
    view = query.get('view', ['full'])[0]
    samples = []
    count = min(90, seconds // step)
    for i in range(count):
        at = until - (count - i - 1) * step
        if at <= after: continue
        status = make_status(i * 3)
        # The source UI consumes status.metrics/cache/system/live_system and
        # metrics from the same structural envelope as /api/status.
        if view == 'system':
            value = {'system': status['system'], 'live_system': status['live_system'],
                     'memory_accounting': status['memory_accounting']}
        elif view == 'cache':
            value = {'metrics': status['metrics'], 'cache': status['cache']}
        elif view == 'transform':
            value = {'metrics': status['metrics'], 'transform_metrics': status['transform_metrics'],
                     'transform_resources': status['transform_resources']}
        else:
            value = {k: status[k] for k in ('metrics', 'cache', 'transform_metrics', 'system', 'live_system', 'memory_accounting')}
        samples.append({'at': at, 'status': value})
    return {'seconds': seconds, 'step_seconds': step, 'retention_hours': 720,
            'sampling_interval_seconds': 5, 'detail_points': 90, 'complete': query.get('complete', ['false'])[0] == 'true',
            'complete_before': until - 10, 'samples': samples, 'until': until}


def entity_catalog(kind):
    if kind == 'vhost':
        return [{'id': v['id'], 'label': v['frontend']['hosts'][0], 'hosts': v['frontend']['hosts'], 'docker': False} for v in CONFIG['vhosts']]
    if kind == 'backend':
        return [{'id': b['id'], 'label': f"{v['id']} / {b['url']}", 'hosts': v['frontend']['hosts'], 'docker': False}
                for v in CONFIG['vhosts'] for b in v['backends']]
    if kind == 'web':
        return [{'id': w['id'], 'label': w['name'], 'hosts': [], 'docker': False} for w in CONFIG['web_services']]
    if kind == 'docker':
        return [{'id': 'demo-docker', 'label': 'Mock Docker node', 'hosts': [], 'docker': True}]
    return []


def metric_entities_summary(query):
    import time
    kind = query.get('kind', ['vhost'])[0]
    seconds = int(query.get('seconds', ['86400'])[0])
    now = int(time.time())
    catalog = entity_catalog(kind)
    items = []
    for i, entry in enumerate(catalog):
        count = (137000 - 11000 * i)
        spark = [[now - (23-j)*3600, j*(21 + (i % 5))] for j in range(24)]
        items.append({'id': entry['id'], 'first_at': now - seconds, 'last_at': now,
            'requests': count, 'errors': 17+i*3, 'bytes_in': count*185,
            'bytes_out': count*4780, 'duration_us': count*17500,
            'active': [2, 8, 22, 14], 'latency_ms': [7.6, 16.8, 32.5, 14.1],
            'cpu_percent': [6.8, 17.4, 33.6, 21.1],
            'memory_bytes': [96_000_000, 132_000_000, 202_000_000, 148_000_000],
            'rx_bytes_per_second': [51000, 69000, 99000, 76000],
            'tx_bytes_per_second': [123000, 189000, 278000, 213000], 'spark': spark})
    return {'kind': kind, 'seconds': seconds, 'spark_step_seconds': 3600,
            'collecting': True, 'catalog': catalog, 'items': items}


def metric_entities(query):
    import time
    kind = query.get('kind', ['vhost'])[0]
    seconds = max(60, int(query.get('seconds', ['3600'])[0]))
    catalog = entity_catalog(kind)
    selected = query.get('id', [''])[0]
    step = max(5, int(query.get('step', ['0'])[0]) or seconds // 72)
    now = int(query.get('until', [str(int(time.time()))])[0])
    columns = ['at', 'requests', 'errors', 'bytes_in', 'bytes_out', 'duration_us',
               'active', 'latency_ms', 'cpu_percent', 'memory_bytes', 'rx_bytes_per_second', 'tx_bytes_per_second']
    if not selected:
        return {'kind': kind, 'seconds': seconds, 'step_seconds': step, 'collecting': True,
                'catalog': catalog, 'ids': [item['id'] for item in catalog], 'columns': columns, 'rows': []}
    index = next((i for i, obj in enumerate(catalog) if obj['id'] == selected), 0)
    count = min(74, seconds // step)
    rows = []
    for i in range(count):
        t = now - (count-i-1)*step
        counter = i*(120+index*15)
        rows.append([t, 110000+counter, 17+i//17, 3500000+counter*200, 12500000+counter*2600,
                     7800000+counter*17500, [1, 4+i%4, 10, 5], [6.0, 15.0+i%5, 42.0, 17.5],
                     [5, 12+i%14, 38, 21], [100_000_000, 140_000_000, 193_000_000, 150_000_000],
                     [21000, 40000+i*23, 86000, 58000], [50000, 100000+i*60, 211000, 140000]])
    return {'kind': kind, 'id': selected, 'seconds': seconds, 'step_seconds': step,
            'collecting': True, 'complete': True, 'columns': columns, 'rows': rows,
            'catalog': catalog, 'ids': [obj['id'] for obj in catalog], 'until': now}


def metric_catalog(query):
    seconds = max(60, int(query.get('seconds', ['3600'])[0]))
    return {'seconds': seconds, 'paths': METRIC_PATHS, 'catalog': [*entity_catalog('vhost'), *entity_catalog('backend')]}


def metric_series(query):
    import time
    seconds = max(60, int(query.get('seconds', ['3600'])[0]))
    step = max(5, int(query.get('step', ['0'])[0]) or seconds // 80)
    until = int(query.get('until', [str(int(time.time()))])[0])
    try:
        paths = json.loads(query.get('paths', ['[]'])[0])
    except (ValueError, TypeError):
        paths = []
    paths = [path for path in paths if path in METRIC_PATHS][:64]
    count = min(88, seconds // step)
    rows = [[until - (count-i-1)*step, *(metric_value(path, i) for path in paths)] for i in range(count)]
    return {'seconds': seconds, 'step_seconds': step, 'until': until, 'paths': paths, 'rows': rows}


def metric_storage():
    import time
    now = int(time.time())
    return {'enabled': True, 'available': True, 'status': 'ready', 'database_path': '/mock/metrics.sqlite3',
            'database_bytes': 18_341_093, 'wal_bytes': 740_448, 'shm_bytes': 32_768,
            'total_bytes': 19_114_309, 'sample_interval_seconds': 300,
            'samples': [{'at': now - (47-i)*1800, 'bytes': 15_320_000 + i*80_000 + (i%7)*13000} for i in range(48)],
            'oldest_sample_at': now - 7*86400}
