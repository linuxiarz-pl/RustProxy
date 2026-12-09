#!/usr/bin/env python3
"""Capture the real RustProxy admin UI at 90% scale with deterministic mock APIs.

No network service or RustProxy instance is required. Chromium renders the actual
bundled panel HTML, CSS and JavaScript with all API calls intercepted in memory.

    python3 tools/screenshots/capture.py
    python3 tools/screenshots/capture.py --viewport 1600x1000

Requires the Python `playwright` package and Chromium. Output is written to
`docs/images/screenshots/`, with the complete link index at `docs/SCREENSHOTS.md`.
"""
from __future__ import annotations

import argparse
import base64
from collections import Counter
import json
from pathlib import Path
import re
import shutil
import tempfile
import time

try:
    from playwright.sync_api import sync_playwright
except ImportError as exc:
    raise SystemExit('Install screenshot dependencies: python3 -m pip install playwright') from exc

from mock_server import ASSETS, DOCS, INDEX, MockData
from fixtures import ROOT
from oci_upload import build_oci_config, has_oci_credentials, load_oci_env, upload_directory

OUT_DIR = ROOT / 'docs/images/screenshots'
DOC_FILE = ROOT / 'docs/SCREENSHOTS.md'
ROOT_INDEX = ROOT / 'screenshots.md'

MAIN_PANELS = [
    ('overview', 'Overview dashboard', 'dark'),
    ('metrics-history', 'Historical metrics', 'graphite'),
    ('vhosts', 'Virtual hosts', 'ink'),
    ('web-server', 'Web Services', 'pine'),
    ('docker-vhosts', 'Docker virtual hosts', 'oxide'),
    ('redirects', 'Redirects', 'espresso'),
    ('notfound', '404 host responses', 'cream'),
    ('streams', 'TCP and UDP streams', 'concrete'),
    ('acl-profiles', 'IP access profiles', 'phosphor'),
    ('tls', 'Certificates', 'light'),
    ('traffic', 'Traffic analytics', 'mist'),
    ('cache', 'HOT and COLD cache', 'graphite'),
    ('transform', 'Content transformation', 'paper'),
    ('settings', 'Settings and administration', 'dark'),
    ('filelogs', 'Stored access logs', 'graphite'),
]
THEMES = ['dark', 'ultra_dark', 'graphite', 'espresso', 'ink', 'oxide',
          'pine', 'concrete', 'phosphor', 'light', 'cream', 'mist', 'paper']
SETTINGS_TABS = [
    ('appearance', 'Appearance and scaling'), ('listeners', 'Listeners'),
    ('connections', 'HTTP connections and protocols'), ('docker-agents', 'Docker agents'),
    ('policies', 'Policies and headers'), ('cache', 'Cache configuration'),
    ('transform', 'Response transformations'), ('forwarding', 'Client identity and forwarding'),
    ('pages', 'Default/error pages'), ('logging', 'Logging outputs'),
    ('local-metrics', 'Local metrics retention'), ('geoip', 'GeoIP updates'),
    ('prometheus', 'Prometheus'), ('alerts', 'Alert rules'),
    ('security', 'Security'), ('administration', 'Administration and API tokens'),
    ('system-info', 'System information'), ('manual-config', 'Manual JSON configuration'),
    ('tls-policy', 'TLS policy and cipher suites'), ('certificate-api', 'Certificate API'),
]


def inline_panel_html():
    css = ASSETS['/assets/style.css'][1].decode('utf-8')
    def font_data(match):
        path = ROOT/'src/admin/web/fonts'/match.group(1)
        return 'url(data:font/woff2;base64,' + base64.b64encode(path.read_bytes()).decode('ascii') + ')'
    css = re.sub(r'url\(/assets/fonts/([\w-]+\.woff2)\)', font_data, css)
    js = ASSETS['/assets/app.js'][1].decode('utf-8').replace('</script', '<\\/script')
    page = INDEX.replace('<link href="/assets/style_mock.css" rel="stylesheet" />', '<style>' + css + '</style>')
    shim = r'''
        for (const storageName of ['localStorage','sessionStorage']) {
          const data = new Map();
          Object.defineProperty(window, storageName, {configurable:true, value:{
            getItem:key=>data.has(key)?data.get(key):null,
            setItem:(key,value)=>data.set(key,String(value)),
            removeItem:key=>data.delete(key), clear:()=>data.clear()
          }});
        }
        window.EventSource = undefined;
        window.fetch = async (input, init={}) => {
          const url = typeof input === 'string' ? input : input.url;
          const method = init.method || input.method || 'GET';
          const result = await window.mockRequest({url,method,body:init.body || null});
          return new Response(JSON.stringify(result.body), {status:result.status,
            headers:{'Content-Type':'application/json'}});
        };
    '''
    page = page.replace('<script defer="" src="/assets/app_mock.js"></script>', '<script>' + shim + '</script>')
    return page.replace('</body>', '<script>' + js + '</script></body>')


def inline_docs_html():
    page = DOCS
    css = ASSETS['/docs/style.css'][1].decode('utf-8')
    swagger_css = ASSETS['/docs/swagger-ui.css'][1].decode('utf-8')
    js = ASSETS['/docs/init.js'][1].decode('utf-8').replace('</script', '<\\/script')
    swagger_js = ASSETS['/docs/swagger-ui-bundle.js'][1].decode('utf-8').replace('</script', '<\\/script')
    page = re.sub(r'<link[^>]+(?:href="/docs/[^\"]+\.css")[^>]*>', '', page)
    page = re.sub(r'<script[^>]+src="/docs/[^\"]+\.js"[^>]*></script>', '', page)
    page = page.replace('</head>', '<style>' + swagger_css + '</style><style>' + css + '</style></head>')
    shim = r'''
        const localValues = new Map();
        Object.defineProperty(window, 'localStorage', {configurable:true, value:{getItem:k=>localValues.get(k)||null,setItem:(k,v)=>localValues.set(k,String(v)),removeItem:k=>localValues.delete(k)}});
        window.fetch = async (input, init={}) => {
          const url = typeof input === 'string' ? input : input.url;
          const result = await window.mockRequest({url,method:init.method || 'GET',body:init.body || null});
          return new Response(JSON.stringify(result.body),{status:result.status,
            headers:{'Content-Type':'application/json'}});
        };
    '''
    return page.replace('</body>', '<script>' + shim + '</script><script>' + swagger_js + '</script><script>' + js + '</script></body>')

class Capture:
    def __init__(self, page, model, width=1600, height=1000, out_dir=OUT_DIR):
        self.page = page
        self.cdp = page.context.new_cdp_session(page)
        self.model = model
        self.width = width
        self.height = height
        self.out_dir = Path(out_dir)
        self.sections: dict[str, list[tuple[str,str]]] = {}
        self.warnings: list[str] = []
        self.js_errors: list[str] = []
        self.api_errors: Counter = Counter()
        self.page.on('pageerror', lambda e: self.js_errors.append(str(e)))
        self.page.on('console', lambda m: self.js_errors.append(m.text) if m.type == 'error' else None)
        self.page.expose_binding('mockRequest', self.reply)

    def reply(self, source, request):
        body = request.get('body')
        if body:
            try: body = json.loads(body)
            except (TypeError, ValueError): body = {}
        status, response = self.model.reply(request.get('method','GET'), request['url'], body)
        if status >= 400:
            self.api_errors[f'{status} {request.get("method","GET")} {request["url"]}'] += 1
        return {'status': status, 'body': response}

    def wait(self, ms=155):
        self.page.wait_for_timeout(ms)

    def call(self, js, arg=None):
        return self.page.evaluate(js, arg) if arg is not None else self.page.evaluate(js)

    def check_scale(self):
        effective = self.call('getComputedStyle(document.documentElement).getPropertyValue("--ui-scale").trim()')
        if effective != '0.9':
            raise AssertionError(f'Expected native panel scale 90%, found {effective!r}')

    def reset_scroll(self):
        self.call('''() => {
          window.scrollTo(0,0);
          document.querySelectorAll('main, .page, .dialog-body, .vh-form, .vhost-dialog')
            .forEach(el => {if (el.scrollTop) el.scrollTop=0;});
        }''')

    def theme(self, name):
        self.call('(name) => applyAdminTheme(name, false)', name)
        actual = self.call('document.documentElement.dataset.theme')
        if name != actual:
            raise AssertionError(f'Failed to set theme {name}: {actual}')

    def panel(self, name):
        self.call('(name) => setPanel(name, false)', name)
        self.wait(220)
        visible = self.call('(name)=>{const el=document.getElementById("panel-"+name);return el ? !el.hidden : null;}', name)
        if not visible: self.warnings.append(f'Panel {name}: not visible or missing')
        self.reset_scroll()
        return bool(visible)

    def screenshot(self, section, label, name, *, viewport=False):
        self.check_scale()
        self.reset_scroll()
        file = self.out_dir / (name + '.png')
        options = {'path': str(file), 'full_page': not viewport, 'animations': 'disabled', 'caret': 'hide'}
        if not viewport:
            metrics = self.cdp.send('Page.getLayoutMetrics')['cssContentSize']
            options['clip'] = {'x': 0, 'y': 0, 'width': metrics['width'], 'height': metrics['height']}
        self.page.screenshot(**options)
        self.sections.setdefault(section, []).append((label, file.name))
        size = file.stat().st_size/1024
        print(f'{len(self.all_shots()):3d} {section:18s} {file.name:53s} {size:7.0f} KiB', flush=True)

    def all_shots(self):
        return [shot for entries in self.sections.values() for shot in entries]

    def click_visible(self, selector):
        target = self.page.locator(selector).first
        if target.count() and target.is_visible():
            target.click(timeout=5000)
            self.wait()
            return True
        self.warnings.append(f'Control missing/hidden: {selector}')
        return False

    def open_dialog(self, trigger, dialog_id):
        self.close_dialogs()
        if not self.click_visible(trigger): return False
        self.wait()
        actual = self.call('(id)=>!!document.getElementById(id)?.open',dialog_id)
        if not actual: self.warnings.append(f'Dialog not opened: {dialog_id}')
        return bool(actual)

    def close_dialogs(self):
        self.call('''() => document.querySelectorAll('dialog[open]').forEach(dialog=>dialog.close())''')
        self.wait(40)

    def capture_tabs(self, section, prefix, items, *, selector, dialog=None, skipped=None):
        for name, label in items:
            if skipped and name in skipped: continue
            target = selector.format(name=name)
            try:
                if not self.click_visible(target): continue
                if dialog:
                    opened = self.call('(id)=>!!document.getElementById(id)?.open', dialog)
                    if not opened: self.warnings.append(f'{section}/{name}: dialog closed unexpectedly'); break
                self.screenshot(section,label, f'{prefix}-{name}-90',viewport=bool(dialog))
            except Exception as exc:
                self.warnings.append(f'{section}/{name}: {exc}')


def capture_all(s: Capture, include_docs=True):
    s.page.set_content(inline_panel_html(),wait_until='load',timeout=40000)
    s.wait(1200)
    if s.call('document.getElementById("workspace")?.hidden'):
        raise RuntimeError('The real application did not authenticate against mock API')
    s.check_scale()

    s.page.add_style_tag(content='.sidebar { position: static; height: auto; min-height: calc(100vh / var(--ui-scale, 1)); }')

    for name,label,theme in MAIN_PANELS:
        if s.panel(name):
            s.theme(theme)
            s.screenshot('Whole panel',label,f'panel-{name}-{theme}-90')

    s.panel('overview')
    for theme in THEMES:
        s.theme(theme)
        s.screenshot('All themes', theme.replace('_',' ').title(),f'theme-{theme}-overview-90')
    for name,style,theme in [
        ('technical','technical','ink'),('neon','neon','ultra_dark'),
        ('monochrome','monochrome','paper'),('aurora','aurora','mist'),
        ('colorblind','colorblind','light')]:
        s.theme(theme)
        s.call('(name)=>applyAdminChartStyle(name)',style)
        s.screenshot('Chart variants', f'{name.title()} charts ({theme})', f'chart-{name}-{theme}-90')
    s.call('()=>applyAdminChartStyle("default")')

    s.panel('settings')
    s.theme('dark')
    s.capture_tabs('Settings tabs','settings',SETTINGS_TABS,selector='#settings-tab-{name}')

    s.panel('traffic')
    s.theme('light')
    s.capture_tabs('Traffic views', 'traffic', [('overview','Overview'),('clients','Clients and countries'),
        ('requests','Routes, methods and statuses'),('delivery','Cache and delivery')],
        selector='[data-traffic-tab="{name}"]')

    s.panel('metrics-history')
    s.theme('graphite')
    s.capture_tabs('Historical metrics','history', [('objects','Objects'),('proxy','Proxy metrics'),
        ('servers','Server metrics'),('explorer','Explorer')],selector='[data-mh-tab="{name}"]')

    s.panel('tls')
    s.theme('mist')
    s.capture_tabs('Certificates','certificates', [('installed','Installed certificates'),
        ('renewal','Automatic renewal'),('generate','Generate a certificate')],selector='#certificate-tab-{name}')

    s.panel('filelogs')
    s.theme('graphite')
    s.capture_tabs('Stored logs','stored-logs', [('entries','Search log entries'),
        ('counts','Counts and distribution')],selector='#file-log-tab-{name}')

    s.panel('vhosts')
    s.theme('dark')
    if s.call('window.rustProxyVhosts?.edit("shop")'):
        s.wait(300)
        tabs = s.call(r'''() => [...document.querySelectorAll('#vhost-tabs button[data-tab]')].map(e=>[e.dataset.tab,e.textContent.trim().replace(/\s+/g,' ')])''')
        s.capture_tabs('Vhost editor','vhost-editor',tabs,selector='#vhost-tabs [data-tab="{name}"]',dialog='vhost-dialog')
        s.close_dialogs()
    else: s.warnings.append('Vhost editor did not open')

    s.panel('web-server')
    s.theme('pine')
    if s.open_dialog('#web-service-new','web-service-dialog'):
        tabs = s.call('''() => [...document.querySelectorAll('#web-service-tabs button[data-tab]')].map(e=>[e.dataset.tab,e.textContent.trim()])''')
        s.capture_tabs('Web Service editor','web-service-editor',tabs,selector='#web-service-tabs [data-tab="{name}"]',dialog='web-service-dialog')
        s.close_dialogs()

    s.panel('redirects')
    s.theme('espresso')
    if s.call('window.rustProxyRedirects?.edit("redirect-www")'):
        s.wait()
        tabs = s.call('''() => [...document.querySelectorAll('#redirect-tabs button[data-tab]')].map(e=>[e.dataset.tab,e.textContent.trim()])''')
        s.capture_tabs('Redirect editor','redirect-editor',tabs,selector='#redirect-tabs [data-tab="{name}"]',dialog='redirect-dialog')
        s.close_dialogs()
    else: s.warnings.append('Redirect editor did not open')

    s.panel('notfound')
    s.theme('cream')
    if s.call('window.rustProxyNotFound?.edit("missing")'):
        s.wait()
        tabs = s.call('''() => [...document.querySelectorAll('#notfound-tabs button[data-tab]')].map(e=>[e.dataset.tab,e.textContent.trim()])''')
        s.capture_tabs('404 editor','notfound-editor',tabs,selector='#notfound-tabs [data-tab="{name}"]',dialog='notfound-dialog')
        s.close_dialogs()
    else: s.warnings.append('404 host editor did not open')

    for panel,trigger,dialog,prefix,section,theme in [
        ('streams','#stream-new','stream-dialog','stream-editor','Stream editor','concrete'),
        ('acl-profiles','#acl-profile-new','acl-profile-dialog','acl-editor','ACL profile editor','phosphor'),
    ]:
        s.panel(panel)
        s.theme(theme)
        if s.open_dialog(trigger, dialog):
            tabs = s.call('''(id)=>[...document.querySelectorAll('#'+id+' button[data-tab]')]
                 .map(e=>[e.dataset.tab,e.textContent.trim()])''',dialog)
            if tabs:
                s.capture_tabs(section,prefix,tabs,selector=f'#{dialog} [data-tab="{{name}}"]',dialog=dialog)
            else:
                s.screenshot(section, 'Configuration editor',f'{prefix}-general-90',viewport=True)
            s.close_dialogs()

    for panel,trigger,dialog,title,theme,filename in [
        ('overview','#overview-layout-open','overview-presets-dialog','Dashboard layout presets','dark','dialog-dashboard-layout-90'),
        ('cache','#cache-invalidation-open','cache-invalidation-dialog','Cache invalidation','graphite','dialog-cache-invalidation-90'),
        ('cache','#cache-bans-open','cache-bans-dialog','Cache ban rules','graphite','dialog-cache-bans-90'),
        ('overview','#about-open','about-dialog','About RustProxy','dark','dialog-about-90'),
        ('overview','#app-health-open','app-health-dialog','Application health','pine','dialog-app-health-90'),
    ]:
        s.panel(panel)
        s.theme(theme)
        if s.open_dialog(trigger,dialog):
            s.screenshot('Dialogs and tools',title,filename,viewport=True)
            s.close_dialogs()

    s.panel('settings')
    s.theme('light')
    if s.click_visible('#settings-tab-manual-config') and s.open_dialog('#config-history-open','config-history-dialog'):
        s.screenshot('Dialogs and tools','Configuration history','dialog-config-history-90',viewport=True)
        s.close_dialogs()
    if s.click_visible('#settings-tab-security') and s.open_dialog('#security-audit-open','audit-dialog'):
        s.screenshot('Dialogs and tools','Administrator audit','dialog-admin-audit-90',viewport=True)
        s.close_dialogs()
    s.panel('overview')
    s.theme('ink')
    if s.click_visible('#logs-menu summary') and s.open_dialog('#logs-open','logs-dialog'):
        s.screenshot('Dialogs and tools','Live access logs','dialog-live-logs-90',viewport=True)
        s.close_dialogs()

    for theme,style,name in [
        ('paper','square','square-paper'),('graphite','rounded','rounded-graphite'),
    ]:
        s.panel('overview')
        s.theme(theme)
        try: s.call('(style)=>applyAdminCornerStyle(style)', style)
        except Exception as exc: s.warnings.append(f'Corner variant {style}: {exc}')
        s.screenshot('Other layout variants',f'{style.title()} corners / {theme} theme',f'layout-{name}-90')
    s.call('()=>applyAdminCornerStyle("default")')
    s.theme('dark')
    s.call('()=>lock(false)')
    s.wait(120)
    if not s.call('document.getElementById("login")?.hidden'):
        s.screenshot('Authentication','Administrator sign-in', 'sign-in-dark-90',viewport=True)
    else:
        s.warnings.append('Sign-in screen unavailable')

    if include_docs:
        try:
            s.page.set_content(inline_docs_html(),wait_until='load',timeout=60000)
            s.page.add_style_tag(content='html {zoom:0.9}')
            s.call('document.documentElement.style.setProperty("--ui-scale","0.9")')
            s.wait(400)
            account = s.call('document.querySelector("#docs-session").textContent')
            if 'demo-admin' not in account:
                raise RuntimeError(f'Documentation session did not initialize: {account!r}')
            s.screenshot('Offline documentation', 'Documentation Reader', 'docs-reader-90')
            if s.click_visible('#docs-tab-api'):
                s.wait(800)
                s.screenshot('Offline documentation', 'OpenAPI reference', 'docs-openapi-90',viewport=True)
                if s.click_visible('.swagger-ui .opblock-tag'):
                    s.screenshot('Offline documentation', 'OpenAPI operations', 'docs-openapi-operations-90',viewport=True)
        except Exception as exc:
            s.warnings.append(f'Offline Reader/API preview unavailable: {exc}')


def render_docs(s: Capture, width:int, height:int, *, out_dir: Path | None = None, image_base_url: str | None = None):
    target_dir = Path(out_dir) if out_dir is not None else s.out_dir
    doc_base = image_base_url.rstrip('/') if image_base_url else 'images/screenshots'
    root_base = image_base_url.rstrip('/') if image_base_url else 'docs/images/screenshots'
    count = len(s.all_shots())
    lines = [
        '# Administration panel screenshots', '',
        f'{count} browser screenshots of the **real RustProxy 0.47.5 administration UI** using deterministic, synthetic demo responses.',
        '',
        f'- **Scale:** 90% (`ui_scale: 90`) for the panel (native setting); the separate documentation viewer uses browser zoom 90%.',
        f'- **Viewport:** {width} x {height} desktop pixels. Dialog screenshots show the active dialog; page screenshots include the full page.',
        '- **Data:** mock-only Vhosts, Docker agents, certificates, analytics, cache, logs, TLS policy and settings; no production API or secrets.',
        '- **Themes:** all 13 built-in themes plus chart / layout variations. The selected theme is encoded in each image filename.',
        '- **Reproduction:** `python3 -m pip install playwright`, install Chromium, then run `python3 tools/screenshots/capture.py` from the repository root.',
        '- **Limit:** these are browser/UI fixtures, not a functional, integration or performance test of the RustProxy server.',
        '',
        '## Preview', '',
        f'![Overview in dark theme, scale 90%]({doc_base}/theme-dark-overview-90.png)', '',
        f'![Overview in light theme, scale 90%]({doc_base}/theme-light-overview-90.png)', '',
    ]
    for section, items in s.sections.items():
        lines.extend([f'## {section}', ''])
        lines.extend(['| View | Screenshot |', '| --- | --- |'])
        for label,filename in items:
            path = target_dir / filename
            if not path.exists(): raise FileNotFoundError(path)
            lines.append(f'| {label.replace("|","/")} | [{filename}]({doc_base}/{filename}) |')
        lines.append('')
    lines.extend([
        '## Mock API and test data', '',
        '`tools/screenshots/fixtures.py` defines example Vhosts, Web Services, Docker agents,',
        'redirects, 404 handlers, streams, ACL profiles, TLS certificates and analytics.',
        '`tools/screenshots/mock_server.py` handles administrator API requests locally',
        '(including configuration writes, monitoring history and editor actions).',
        'Unimplemented routes deliberately return HTTP 501 instead of falling back to real data.',
        '',
        'Run `python3 tools/screenshots/mock_server.py --port 8765` for an optional',
        'loopback-only demo API and panel. All credentials, hostnames and IP ranges are fabricated;',
        'demo tokens cannot authenticate against any real RustProxy instance.',
        '',
    ])
    doc_text = '\n'.join(lines)
    DOC_FILE.write_text(doc_text, encoding='utf-8')
    root_content = doc_text if image_base_url else doc_text.replace('](images/screenshots/', f']({root_base}/')
    ROOT_INDEX.write_text(root_content, encoding='utf-8')


def main():
    ap = argparse.ArgumentParser(description=__doc__)
    ap.add_argument('--viewport',default='1600x1000',help='Desktop screenshot viewport WxH')
    ap.add_argument('--chromium',default=shutil.which('chromium') or shutil.which('chromium-browser'),help='Chromium executable path')
    ap.add_argument('--skip-docs',action='store_true',help='Do not attempt the separate offline docs preview')
    ap.add_argument('--oci',action='store_true',help='Upload captured PNGs to OCI Object Storage (configured in .env.oci / .env.os / .env)')
    ap.add_argument('--no-oci',action='store_true',help='Keep PNGs locally in docs/images/screenshots/ even if OCI credentials exist')
    ap.add_argument('--keep-local',action='store_true',help='Keep local PNGs in docs/images/screenshots/ after uploading to OCI')
    ap.add_argument('--oci-env',default=None,help='Explicit path to .env.oci / .env.os file')
    args = ap.parse_args()
    if args.oci and args.no_oci:
        raise SystemExit('--oci and --no-oci cannot be used together')
    width,height = map(int,args.viewport.lower().split('x'))
    oci_env = load_oci_env(ROOT, Path(args.oci_env) if args.oci_env else None)
    use_oci = True if args.oci else (False if args.no_oci else has_oci_credentials(oci_env))
    oci_cfg = build_oci_config(oci_env) if use_oci else None

    temp_ctx = tempfile.TemporaryDirectory(prefix='rustproxy-shots-') if (use_oci and not args.keep_local) else None
    capture_dir = Path(temp_ctx.name) if temp_ctx is not None else OUT_DIR
    capture_dir.mkdir(parents=True,exist_ok=True)
    if capture_dir == OUT_DIR:
        for old in OUT_DIR.glob('*.png'): old.unlink()  # No stale/broken docs links.

    model = MockData()
    try:
        with sync_playwright() as pw:
            kwargs = {'headless':True,'args':['--no-sandbox','--disable-dev-shm-usage']}
            if args.chromium: kwargs['executable_path']=args.chromium
            browser = pw.chromium.launch(**kwargs)
            try:
                page = browser.new_page(viewport={'width':width,'height':height},device_scale_factor=1,locale='en-US', reduced_motion='reduce')
                page.set_default_timeout(7000)
                capture = Capture(page,model,width,height,out_dir=capture_dir)
                started=time.monotonic()
                capture_all(capture,include_docs=not args.skip_docs)
                if not capture.all_shots(): raise RuntimeError('No screenshots captured')
                if oci_cfg is not None:
                    filenames = [filename for _, filename in capture.all_shots()]
                    print(f'\nUploading {len(filenames)} screenshots to OCI ({oci_cfg.mode}: {oci_cfg.namespace}/{oci_cfg.bucket}/{oci_cfg.prefix})...', flush=True)
                    upload_directory(oci_cfg, capture_dir, filenames)
                    if not args.keep_local and OUT_DIR.exists():
                        for old in OUT_DIR.glob('*.png'):
                            old.unlink()
                        if not any(OUT_DIR.iterdir()):
                            OUT_DIR.rmdir()
                    render_docs(capture, width, height, out_dir=capture_dir, image_base_url=oci_cfg.public_base_url)
                else:
                    render_docs(capture, width, height, out_dir=capture_dir)
                print(f'\nCaptured {len(capture.all_shots())} images in {time.monotonic()-started:.1f} s',flush=True)
                print(f'Indexes: {DOC_FILE} and {ROOT_INDEX}',flush=True)
                if oci_cfg is not None:
                    print(f'OCI base URL: {oci_cfg.public_base_url}', flush=True)
                if capture.api_errors:
                    print('API issues:',*capture.api_errors.items(),sep='\n - ',flush=True)
                if capture.js_errors:
                    print('JS errors:',*list(dict.fromkeys(capture.js_errors))[:20],sep='\n - ',flush=True)
                if capture.warnings:
                    print('Skipped or unexpected controls:',*capture.warnings,sep='\n - ',flush=True)
            finally:
                browser.close()
    finally:
        if temp_ctx is not None:
            temp_ctx.cleanup()

if __name__ == '__main__':
    main()
