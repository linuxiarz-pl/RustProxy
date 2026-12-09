#!/usr/bin/env python3
"""Loopback-only demo API and *real panel assets* for reproducible UI screenshots.

This never starts RustProxy, forwards traffic or changes any real configuration.
Use `python3 tools/screenshots/mock_server.py --port 8765` and open
http://127.0.0.1:8765/overview. DEMO DATA is synthetic and per-process.
"""
from __future__ import annotations

import argparse
from copy import deepcopy
from http.server import BaseHTTPRequestHandler, ThreadingHTTPServer
import json
from pathlib import Path
import re
import threading
from urllib.parse import urlparse, parse_qs, unquote
import mimetypes
import sys
import time

from fixtures import (
    ROOT, CONFIG, PREFS, make_status, traffic_data, cache_data,
    certificate_inventory, logs_data, metric_history, metric_entities_summary,
    metric_entities, metric_catalog, metric_series, metric_storage,
)

sys.path.insert(0, str(ROOT))
from scripts.build.panel_css import bundle

ROUTER = (ROOT / 'src/admin/router.rs').read_text('utf-8')
APP_PART = ROUTER.split('fn admin_app_javascript()')[1].split('fn admin_vhosts_javascript()')[0]
VHOST_PART = ROUTER.split('fn admin_vhosts_javascript()')[1].split('pub fn router(')[0]
INCLUDES = re.compile(r'include_str!\("(web/[^\"]+)"\)')


def bundle_js():
    vhost_files = INCLUDES.findall(VHOST_PART)
    vhost_js = '\n'.join((ROOT/'src/admin'/file).read_text('utf-8') for file in vhost_files)
    parts = ['"use strict";', 'const ADMIN_DASHBOARD_DEFAULTS = Object.freeze(',
             (ROOT/'src/admin/web/dashboard-defaults.json').read_text('utf-8'), ');']
    started = False
    for row in APP_PART.splitlines():
        if 'include_str!("web/app/overview-samples.js")' in row:
            started = True
        if not started:
            continue
        for file in INCLUDES.findall(row):
            parts.append((ROOT/'src/admin'/file).read_text('utf-8'))
        if '"const ADMIN_DASHBOARD_WIDGET_REGISTRY = Object.freeze("' in row:
            parts.append('const ADMIN_DASHBOARD_WIDGET_REGISTRY = Object.freeze(')
        if '"const ADMIN_DASHBOARD_BUILTIN_PRESETS = Object.freeze("' in row:
            parts.append('const ADMIN_DASHBOARD_BUILTIN_PRESETS = Object.freeze(')
        if 'include_str!("web/dashboard-widgets.json")' in row or 'include_str!("web/dashboard-builtin-presets.json")' in row:
            parts.append(');')
        if 'admin_vhosts_javascript()' in row:
            parts.append('(() => {\n' + vhost_js + '\n})();')
        if '].join(' in row or '].join(' in row.replace(' ', ''):
            break
    return '\n'.join(parts)


def languages():
    data = []
    for path in sorted((ROOT/'langs').glob('*.json')):
        data.append({'id': path.stem, **json.loads(path.read_text('utf-8'))})
    return {'default': 'en_US', 'languages': data}


def documentation_bundle():
    registry = (ROOT/'src/admin/documentation/documents.rs').read_text('utf-8')
    documents = []
    for name, category in re.findall(r'reader_doc!\("([^"]+)",\s*"([^"]+)"\)', registry):
        content = (ROOT/name).read_text('utf-8')
        title = next((line[2:].strip() for line in content.splitlines() if line.startswith('# ')), Path(name).stem)
        documents.append({'path': name, 'title': title, 'category': category, 'content': content})
    return {'documents': documents}


# Build once from the same include order as the Rust router.
ASSETS = {
    '/assets/app.js': ('text/javascript; charset=utf-8', bundle_js().encode()),
    '/assets/style.css': ('text/css; charset=utf-8', bundle()[0].encode()),
    '/assets/langs.json': ('application/json; charset=utf-8', json.dumps(languages()).encode()),
    '/docs/content.json': ('application/json; charset=utf-8', json.dumps(documentation_bundle()).encode()),
    '/docs/openapi.json': ('application/json; charset=utf-8', (ROOT/'src/admin/openapi.json').read_bytes()),
    '/docs/init.js': ('text/javascript; charset=utf-8', (ROOT/'src/admin/web/docs.js').read_bytes()),
    '/docs/style.css': ('text/css; charset=utf-8', (ROOT/'src/admin/web/docs.css').read_bytes()),
    '/docs/swagger-ui-bundle.js': ('text/javascript; charset=utf-8', (ROOT/'third_party/swagger-ui-5.33.1/swagger-ui-bundle.js').read_bytes()),
    '/docs/swagger-ui.css': ('text/css; charset=utf-8', (ROOT/'third_party/swagger-ui-5.33.1/swagger-ui.css').read_bytes()),
    '/docs/licenses.txt': ('text/plain; charset=utf-8', (ROOT/'third_party/swagger-ui-5.33.1/NOTICE').read_bytes()),
}
ASSETS['/favicon.svg'] = ('image/svg+xml', (ROOT/'src/admin/web/favicon.svg').read_bytes())
def panel_index():
    metrics, web_metrics = (ROOT/'src/admin/web/partials/overview-metrics.html').read_text('utf-8').split('<!-- RP_METRICS_SPLIT -->', 1)
    charts, web_charts = (ROOT/'src/admin/web/partials/overview-charts.html').read_text('utf-8').split('<!-- RP_CHARTS_SPLIT -->', 1)
    return ((ROOT/'src/admin/web/index.html').read_text('utf-8')
            .replace('<!-- RP_METRICS_MAIN -->', metrics)
            .replace('<!-- RP_CHARTS_MAIN -->', charts)
            .replace('<!-- RP_METRICS_WEB -->', web_metrics)
            .replace('<!-- RP_CHARTS_WEB -->', web_charts)
            .replace('__RUSTPROXY_ASSET_ID__', 'mock')
            .replace('__RUSTPROXY_VERSION__', '0.47.5'))

INDEX = panel_index()
DOCS = (ROOT/'src/admin/web/docs.html').read_text('utf-8').replace('__RUSTPROXY_ASSET_ID__', 'mock')
FINGERPRINT = re.compile(r'^(.*)_mock\.(js|css)$')


class MockData:
    def __init__(self):
        self.lock = threading.RLock()
        self.config = deepcopy(CONFIG)
        self.prefs = deepcopy(PREFS)
        self.revision = 17
        self.tick = 0
        self.logs = logs_data()
        self.bans = []
        self.presets = {}
        self.views = []
        self.tokens = []
        self.audit = [
            {'time': 1796815500, 'actor': 'demo-admin', 'action': 'config.update', 'detail': 'Updated TLS policy (mock)'},
            {'time': 1796815200, 'actor': 'demo-admin', 'action': 'auth.login', 'detail': 'Signed in (mock)'},
        ]
        self.history = [{'revision': 17-i, 'time': 1796817600-i*86400, 'actor': 'demo-admin', 'action': 'config.update', 'summary': f'Demo configuration revision {17-i}'} for i in range(7)]

    def reply(self, method, url, body):
        parsed = urlparse(url)
        path = unquote(parsed.path)
        q = parse_qs(parsed.query)
        with self.lock:
            if path in ASSETS and ASSETS[path][0].startswith('application/json'):
                return 200, json.loads(ASSETS[path][1].decode('utf-8'))
            if path == '/__mock__/health':
                return 200, {'mock': True, 'version': '0.47.5', 'ui_scale': self.prefs['ui_scale']}
            if path == '/__mock__/reset' and method == 'POST':
                self.__init__()
                return 200, {'reset': True}
            if path == '/api/auth/session' or path == '/api/auth/login':
                return 200, {'username': 'demo-admin', 'csrf_token': 'mock-session-only', 'role': 'admin', 'expires_at': 1999999999}
            if path == '/api/auth/status':
                return 200, {'setup_required': False, 'authenticated': True}
            if path.startswith('/api/auth/'):
                return 200, {'ok': True}
            if path == '/api/preferences':
                if method == 'PUT' and isinstance(body, dict): self.prefs.update(body)
                return 200, deepcopy(self.prefs)
            if path == '/api/config':
                if method == 'PUT' and isinstance(body, dict) and isinstance(body.get('config'), dict):
                    self.config = deepcopy(body['config']); self.revision += 1
                return 200, self.config_reply()
            if path.startswith('/api/config/') and path not in ('/api/config/history', '/api/config/history/restore', '/api/config/reload', '/api/config/geoip/update'):
                key = path.removeprefix('/api/config/').replace('-', '_')
                if method == 'PUT' and isinstance(body, dict):
                    # Respect the real API's section mutation contract.
                    section = {'not_found_hosts': 'not_found_hosts'}.get(key, key)
                    self.config[section] = deepcopy(body.get('value'))
                    self.revision += 1
                    return 200, self.config_reply()
                return 200, {'revision': self.revision, 'value': deepcopy(self.config.get(key))}
            if path == '/api/config/history':
                if q.get('revision'):
                    r = int(q['revision'][0]); return 200, {'revision': {'revision': r, 'time': 1796817600, 'actor': 'demo-admin', 'config': deepcopy(self.config), 'previous_config': deepcopy(self.config)}}
                return 200, {'revisions': deepcopy(self.history)}
            if path == '/api/config/history/restore':
                self.revision += 1; return 200, self.config_reply()
            if path in ('/api/config/reload', '/api/config/geoip/update'):
                return 200, {'ok': True, 'revision': self.revision}
            if path == '/api/status':
                self.tick += 1
                status = make_status(self.tick, self.revision)
                status['vhosts'] = len(self.config.get('vhosts') or [])
                return 200, status
            if path == '/api/system-info':
                s = make_status(self.tick, self.revision)
                return 200, {k: s[k] for k in ('system', 'runtime', 'memory_accounting', 'live_system')}
            if path == '/api/backends':
                s = make_status(self.tick, self.revision)
                return 200, {'pools': s['backend_pools'], 'active_frontends': s['listeners']['active_endpoints'], 'desired_frontends': s['listeners']['desired_endpoints']}
            if path == '/api/traffic':
                return 200, traffic_data(self.tick)
            if path == '/api/cache':
                data = cache_data(self.tick)
                data['bans'] = deepcopy(self.bans)
                return 200, data
            if path == '/api/cache/bans':
                return 200, {'bans': deepcopy(self.bans)}
            if path.startswith('/api/cache/bans/') and method == 'DELETE':
                self.bans = [b for b in self.bans if b.get('id') != path.rsplit('/',1)[1]]
                return 200, {'removed': path.rsplit('/',1)[1], 'bans': deepcopy(self.bans)}
            if path == '/api/cache/purge':
                return 200, {'purged_entries': 54, 'vhost': body.get('vhost') if isinstance(body, dict) else None, 'metrics': cache_data()['metrics']}
            if path == '/api/cache/invalidate':
                ban = {'id': f'ban-{len(self.bans)+1}', 'pattern': body.get('pattern', '*') if isinstance(body, dict) else '*', 'created_at': 1796817600}
                self.bans.append(ban)
                return 200, {'invalidated': 14, 'ban': ban, 'bans': deepcopy(self.bans)}
            if path == '/api/cache/rules/stats':
                return 200, {'rules': [], 'total_hits': 10217, 'total_misses': 2021}
            if path == '/api/cache/rules/targets':
                return 200, {'targets': []}
            if path in ('/api/cache/rules/test', '/api/policy/test'):
                return 200, {'allowed': True, 'matched': [], 'decision': 'allow', 'steps': [], 'trace': [], 'status': 200, 'cacheable': True}
            if path in ('/api/cache/rules/import-vcl', '/api/policy/import-haproxy'):
                return 200, {'rules': [], 'warnings': [], 'imported': 0}
            if path == '/api/cache/cold/cleanup':
                return 202, {'job': {'id': 'cleanup-demo', 'state': 'completed', 'removed_entries': 16}}
            if path.startswith('/api/cache/cold/cleanup/'):
                return 200, {'job': {'id': 'cleanup-demo', 'state': 'completed', 'removed_entries': 16}}
            if path == '/api/certificates':
                return 200, certificate_inventory(self.revision)
            if path == '/api/certificates/inspect':
                return 200, {'valid': True, 'covered_hosts': ['*.example.test'], 'key_algorithm': 'ECDSA P-256', 'certificate_issuer': 'Mock Demo CA'}
            if path == '/api/certificates/upload':
                return 200, {'certificate': {'id': 'uploaded-demo'}, 'staged': True}
            if path.startswith('/api/certificates/') or path.startswith('/api/acme/'):
                return 200, {'ok': True, 'reloaded': True, 'job': {'status': 'completed'}, 'revision': self.revision}
            if path == '/api/acme':
                return 200, {'job': {'status': 'idle'}, 'runtime': {'status': 'ready', 'available': True}, 'providers': ['http01', 'cloudflare', 'ovh', 'rfc2136'], 'renewals': [], 'log_directories': {}}
            if path == '/api/transform':
                return 200, {'enabled': True, 'metrics': {'applied': 189321, 'errors': 4, 'cache_hits': 80420, 'bytes_in': 7643400000, 'bytes_out': 5324100000}, 'resources': {'memory_budget_bytes': 134217728, 'memory_used_bytes': 17301504}, 'config': deepcopy(self.config.get('transform', {}))}
            if path == '/api/logs':
                return 200, deepcopy(self.logs)
            if path == '/api/file-logs':
                return 200, {'sources': [{'id': 'access-main', 'group_id': 'access', 'scope': 'access', 'kind': 'access', 'rotation': 0, 'size': 2823180, 'modified_ms': 1796817600000, 'format': 'json'}]}
            if path == '/api/file-logs/query':
                entries = [{**entry, 'time_ms': entry['time']*1000, 'source': 'access-main', 'event': 'access'} for entry in self.logs['entries']]
                return 200, {'entries': entries, 'total': len(entries), 'offset': 0, 'has_more': False, 'columns': ['time', 'status', 'method', 'path', 'client_ip', 'vhost']}
            if path == '/api/audit':
                return 200, {'entries': deepcopy(self.audit)}
            if path == '/api/alerts':
                return 200, {'alerts': [{'key': 'demo-cert-warning', 'kind': 'certificate_expiring',
                    'severity': 'warning', 'subject': 'staging-demo', 'value': 18,
                    'threshold': 30, 'message': 'Mock certificate expires soon'}], 'docker': []}
            if path == '/api/docker' or path == '/api/docker/refresh':
                return 200, self.docker_reply()
            if path == '/api/docker/test':
                return 200, {'ok': True, 'success': True, 'message': 'Synthetic agent reachable', 'latency_ms': 9}
            if path == '/api/docker/enroll':
                return 200, {'ok': True, 'token': 'mock-enrollment-not-valid', 'expires_at': 1796821200}
            if path.startswith('/api/docker/'):
                return 200, {'ok': True, **self.docker_reply()}
            if path == '/api/tunnels':
                return 200, {'tunnels': [{'id': 'demo-tunnel', 'kind': 'websocket', 'host': 'shop.example.test', 'age_seconds': 44, 'bytes_in': 12130, 'bytes_out': 21230}]}
            if path.startswith('/api/tunnels/'):
                return 200, {'closed': True}
            if path == '/api/dashboard-presets':
                return 200, [{'name': key, **value} for key, value in self.presets.items()]
            if path.startswith('/api/dashboard-presets/'):
                name = path.split('/')[-1]
                if method == 'DELETE': self.presets.pop(name, None)
                elif method == 'PATCH':
                    old = self.presets.pop(name, {})
                    name = (body or {}).get('name', name)
                    self.presets[name] = old
                elif method == 'PUT': self.presets[name] = body if isinstance(body, dict) else {}
                return 200, [{'name': key, **v} for key, v in self.presets.items()]
            if path == '/api/metric-views':
                if method == 'POST':
                    v = {'id': 'abcdefgh', **(body or {})}
                    self.views.append(v)
                    return 200, v
                return 200, {'views': self.views}
            if path.startswith('/api/metric-views/'):
                view_id = path.rsplit('/',1)[1]
                if method == 'DELETE': self.views = [v for v in self.views if v['id'] != view_id]
                if method == 'PUT':
                    for v in self.views:
                        if v['id'] == view_id: v.update(body or {})
                return 200, {'ok': True}
            if path == '/api/metrics/local/storage':
                return 200, metric_storage()
            if path == '/api/metrics/local/history':
                return 200, metric_history(q)
            if path == '/api/metrics/local/catalog':
                return 200, metric_catalog(q)
            if path == '/api/metrics/local/series':
                return 200, metric_series(q)
            if path == '/api/metrics/local/entities/summary':
                return 200, metric_entities_summary(q)
            if path == '/api/metrics/local/entities':
                return 200, metric_entities(q)
            if path == '/api/live-logs':
                return 200, deepcopy(self.logs)
            if path == '/healthz':
                return 200, {'status': 'ok', 'mode': 'mock'}
            if path == '/metrics':
                return 200, {'mock': True, 'requests_total': 4281692}
            if path == '/api/events':
                return 200, {'status': make_status(self.tick, self.revision), 'logs': self.logs}
            if path == '/api/api-tokens':
                if method == 'POST':
                    tok = {'id': f'demo-{len(self.tokens)+1}', 'name': (body or {}).get('name', 'Demo token'), 'created_at': 1796817600, 'token': 'mock-token-not-valid'}
                    self.tokens.append(tok); return 200, tok
                return 200, {'tokens': deepcopy(self.tokens)}
            if path.startswith('/api/api-tokens/'):
                if method == 'DELETE': self.tokens = [tok for tok in self.tokens if tok['id'] != path.rsplit('/', 1)[1]]
                return 200, {'ok': True}
            if path == '/api/prometheus-token':
                return 200, {'enabled': True, 'configured': True, 'token_set': True, 'token': 'mock-token-not-valid' if method == 'POST' else None}
            if path == '/api/certificate-api':
                return 200, {'enabled': True, 'keys': [], 'configured': False}
            if path.startswith('/api/certificate-api/'):
                return 200, {'ok': True, 'key': {'id': path.rsplit('/',1)[-1]}}
            if path == '/api/acl/dns-status':
                return 200, {'refresh_seconds': 60, 'hostnames': []}
            if path == '/api/web-services/htaccess-warnings':
                return 200, {'revision': self.revision, 'services': {}}
            if path == '/api/pages/preview':
                return 200, {'html': '<h1>Mock page preview</h1>', 'status': 200}
            if path == '/api/basic-auth/hash':
                return 200, {'hash': '$2y$mock$not-a-real-password-hash'}
            if path == '/api/metrics' or path == '/api/metrics/json' or path == '/api/metrics/summary':
                return 200, make_status(self.tick)['metrics']
            if path == '/api/policy/stats':
                return 200, {'rules': [], 'requests': 4281692, 'matched': 60233}
            # Missing mocks fail explicitly so a new panel feature cannot silently use real data.
            return 501, {'error': f'mock.unimplemented: {method} {path}'}

    def docker_reply(self):
        service = {'key': 'container:catalog:8080/tcp', 'technical_name': 'catalog',
                   'container_name': 'mock-catalog', 'image': 'demo/catalog:1.0',
                   'private_port': 8080, 'protocol': 'tcp',
                   'bindings': [{'bind_ip': '127.0.0.1', 'public_port': 18080}]}
        return {'observations': [{'agent_id': 'demo-docker', 'ok': True,
                    'checked_at_unix_ms': 1796817600000, 'inventory': {
                        'hostname': 'demo-host', 'agent_version': '0.47.5',
                        'public_ip': '192.0.2.15', 'services': [service],
                        'system': {'runtime': 'docker', 'runtime_version': '28.0',
                            'cpu_count': 4, 'cpu_percent': 22.4, 'load1': 0.61,
                            'memory_total_bytes': 4294967296, 'memory_used_bytes': 1731235840,
                            'network_rx_bytes_per_second': 415000,
                            'network_tx_bytes_per_second': 920000,
                            'uptime_seconds': 432000}}}],
                'pools': [{'id': 'demo-catalog', 'health_mode': 'tcp', 'members': [
                    {'status': 'up', 'requests': 13489, 'errors': 2, 'active': 4,
                     'latency_ms': 18.1, 'last_result': 'healthy'}]}],
                'pool_routes': [{'agent_id': 'demo-docker',
                    'service_key': service['key'], 'pool_id': 'demo-catalog',
                    'hosts': ['catalog.apps.example.test'], 'source': 'manual',
                    'certificate_id': 'wildcard-demo'}],
                'alerts': [], 'label_issues': []}

    def config_reply(self):
        return {'revision': self.revision, 'config': deepcopy(self.config),
                'storage': {'mode': 'sqlite', 'config_path': None, 'database_path': '/mock/config.sqlite3'}}


class Handler(BaseHTTPRequestHandler):
    server_version = 'RustProxy Screenshot Mock/1.0'
    data: MockData

    def log_message(self, fmt, *args):
        if getattr(self.server, 'verbose', False):
            super().log_message(fmt, *args)

    def send_data(self, status, data, mime='application/json; charset=utf-8'):
        payload = json.dumps(data, ensure_ascii=False).encode('utf-8') if mime.startswith('application/json') else data
        self.send_response(status)
        self.send_header('Content-Type', mime)
        self.send_header('Content-Length', str(len(payload)))
        self.send_header('Cache-Control', 'no-store')
        self.send_header('X-RustProxy-Mock', 'synthetic-only')
        self.end_headers()
        self.wfile.write(payload)

    def handle_any(self):
        path = urlparse(self.path).path
        if path.startswith('/api/') or path.startswith('/__mock__/'):
            body = None
            length = min(int(self.headers.get('Content-Length', 0)), 4_000_000)
            if length:
                raw = self.rfile.read(length)
                try: body = json.loads(raw)
                except ValueError: body = {}
            status, data = self.data.reply(self.command, self.path, body)
            self.send_data(status, data)
            return
        if path in ('/docs', '/docs/'):
            self.send_data(200, DOCS.encode(), 'text/html; charset=utf-8')
            return
        if path in ASSETS:
            mime, data = ASSETS[path]
            self.send_data(200, data, mime)
            return
        if path.startswith('/assets/fonts/'):
            font = Path(path).name
            dest = ROOT/'src/admin/web/fonts'/font
            if font.endswith('.woff2') and dest.exists() and dest.is_file():
                self.send_data(200, dest.read_bytes(), 'font/woff2')
                return
        if path.startswith('/assets/') or path.startswith('/docs/'):
            match = FINGERPRINT.match(path)
            if match:
                canonical = match.group(1)+'.'+match.group(2)
                if canonical in ASSETS:
                    mime, data = ASSETS[canonical]
                    self.send_data(200, data, mime)
                    return
        if path == '/' or path in ('/overview', '/vhosts', '/web-server', '/docker-vhosts', '/redirects', '/404-hosts', '/streams', '/acl-profiles', '/tls', '/traffic', '/cache', '/transform', '/settings', '/metrics-history', '/logs', '/logging', '/configuration'):
            self.send_data(200, INDEX.encode(), 'text/html; charset=utf-8')
            return
        self.send_data(404, {'error': 'mock.not_found'})

    def do_GET(self): self.handle_any()
    def do_POST(self): self.handle_any()
    def do_PUT(self): self.handle_any()
    def do_PATCH(self): self.handle_any()
    def do_DELETE(self): self.handle_any()


def start(port=8765, verbose=False):
    server = ThreadingHTTPServer(('127.0.0.1', port), Handler)
    server.verbose = verbose
    Handler.data = MockData()
    return server


def main():
    parser = argparse.ArgumentParser(description=__doc__)
    parser.add_argument('--port', type=int, default=8765)
    parser.add_argument('--verbose', action='store_true')
    args = parser.parse_args()
    server = start(args.port, args.verbose)
    print(f'Synthetic mock panel: http://127.0.0.1:{server.server_port}/overview (localhost only)', flush=True)
    try: server.serve_forever()
    except KeyboardInterrupt: pass
    finally: server.server_close()


if __name__ == '__main__':
    main()
