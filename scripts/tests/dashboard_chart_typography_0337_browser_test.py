#!/usr/bin/env python3
"""All chart titles and series labels in simulated Chromium (no live Rust server).

Covers Overview, diagnostics, Web Server, Traffic, Cache/Transform, Vhosts,
Streams, and DOM-created chart/legend variants. Preserve localized DOM text.
"""
from pathlib import Path
from panel_html import render_admin_index
from playwright.sync_api import sync_playwright

ROOT = Path(__file__).resolve().parents[2]
HTML = render_admin_index(ROOT)
CSS = (ROOT / 'src/admin/web/style.css').read_text(encoding='utf-8')

CHECK = r'''(settings) => {
    const { density, compactBody, theme } = settings;
    document.documentElement.dataset.dashboardDensity = density;
    document.documentElement.dataset.theme = theme;
    document.body.dataset.density = compactBody ? 'compact' : 'comfortable';

    const titleSelectors = [
        '#panel-overview .overview-wide-chart .card-heading h2',
        '#panel-overview .activity-card .card-heading h2',
        '#panel-overview :is(.system-card, .connection-card) .overview-chart-heading',
        '#panel-overview :is(.stat-chart, .stat-donut) > span:first-child',
        '.mini-live-chart > .mini-live-chart-head > span:first-child',
        '.traffic-chart-card > h3.subheading',
        '.function-live-chart-heading > strong',
        '.vhost-chart-head > span:first-child',
    ];
    const monoSelectors = [
        '.overview-wide-summary', '.overview-wide-legend',
        '.overview-donut-legend', '.www-method-legend', '.stat-chart-legend',
        '.mini-chart-legend', '.connection-legend',
        '.traffic-protocol-legend', '.traffic-chart-legend',
        '.function-live-chart-legend', '.stream-chart-legend',
        '.chart-footer', '.vhost-chart-head > :not(:first-child)',
        '.mini-live-chart-head > b', '.mini-live-chart-head > .mini-live-chart-actions',
        '.network-interface-rate',
        '.function-live-chart-summary > b', '.function-live-chart-heading small',
        '.function-live-chart-samples',
        '#panel-overview .stat-chart > small',
        '#panel-overview .overview-wide-chart > .fine',
        '#panel-overview .www-top-row', '.traffic-bar-row',
        '#panel-overview .system-card .card-heading h2',
        '#panel-overview .system-card .card-heading .meta',
        '#panel-overview .system-card .memory-line',
        '#panel-overview .connection-card .card-heading h2',
    ];
    const legendSelectors = [
        '.overview-wide-legend', '.overview-donut-legend', '.www-ring-legend',
        '.www-method-legend', '.stat-chart-legend', '.mini-chart-legend',
        '.connection-legend', '.traffic-protocol-legend', '.traffic-chart-legend',
        '.function-live-chart-legend', '.stream-chart-legend', '.stream-traffic-legend'
    ];
    const legendNodes = [...document.querySelectorAll(legendSelectors.join(','))];
    const requestLegend = document.querySelector('[data-dashboard-widget="traffic_chart"] .traffic-protocol-legend');
    const referenceLegendSize = getComputedStyle(requestLegend).fontSize;
    const titleNodes = Array.from(document.querySelectorAll(titleSelectors.join(',')));
    const monoNodes = Array.from(document.querySelectorAll(monoSelectors.join(',')));
    const base = document.createElement('div');
    base.style.fontFamily = 'var(--mono)';
    document.body.append(base);
    const mono = getComputedStyle(base).fontFamily;
    base.style.fontFamily = 'var(--sans)';
    const sans = getComputedStyle(base).fontFamily;
    base.remove();

    const titleErrors = titleNodes.flatMap(node => {
        const css = getComputedStyle(node);
        const inOverview = !!node.closest('#panel-overview');
        const isSmallCaption = inOverview && !!node.closest('.mini-live-chart-head');
        const wantedFont = isSmallCaption ? mono : sans;
        const wantedSize = isSmallCaption ? '10px' : '12px';
        const wantedCase = inOverview ? 'none' : 'uppercase';
        const problems = [];
        if (css.fontFamily !== wantedFont) problems.push(`font=${css.fontFamily}`);
        if (css.fontSize !== wantedSize) problems.push(`size=${css.fontSize}`);
        if (css.textTransform !== wantedCase) problems.push(`case=${css.textTransform}`);
        return problems.map(problem => `${node.outerHTML.slice(0, 100)}: ${problem}`);
    });
    const monoErrors = monoNodes.flatMap(node => {
        const all = [node, ...node.querySelectorAll('*')].filter(el => el.tagName.toLowerCase() !== 'svg');
        return all.filter(el => getComputedStyle(el).fontFamily !== mono)
            .map(el => `${el.outerHTML.slice(0, 100)}: ${getComputedStyle(el).fontFamily}`);
    });
    const legendErrors = legendNodes.flatMap(root => {
        const children = [root, ...root.querySelectorAll('span, b, strong, small, li, em')];
        return children.flatMap(node => {
            const style = getComputedStyle(node);
            const issues = [];
            if (style.fontSize !== referenceLegendSize) issues.push(`size=${style.fontSize}`);
            if (style.fontFamily !== mono) issues.push(`font=${style.fontFamily}`);
            return issues.map(issue => `${node.outerHTML.slice(0, 95)} ${issue}`);
        });
    });
    // Keep localized Overview titles in sentence case; other sections retain
    // their independent uppercase chart-heading convention.
    const compression = document.querySelector('[data-dashboard-widget="wide_compression_activity"]');
    const compressionHeading = compression.querySelector('.card-heading h2');
    const compressionLegend = compression.querySelector('.overview-wide-legend');
    const originalTranslation = compressionHeading.textContent.trim() === 'Aktywność kompresji';
    const legendFonts = [...compressionLegend.querySelectorAll('span, b')]
        .map(el => getComputedStyle(el).fontFamily);
    const unrelatedHeading = document.querySelector('#panel-traffic .card-heading h2');
    const numericReading = document.querySelector('#system-cpu');
    return {
        counts: {titles: titleNodes.length, mono: monoNodes.length, legends: legendNodes.length},
        titleErrors, monoErrors, legendErrors, referenceLegendSize, mono, sans,
        originalTranslation, compressionTitleSize: getComputedStyle(compressionHeading).fontSize,
        compressionTitleCase: getComputedStyle(compressionHeading).textTransform,
        compressionLegendIsMono: legendFonts.every(font => font === mono),
        unrelatedTitleSize: getComputedStyle(unrelatedHeading).fontSize,
        numericReadingIsMono: getComputedStyle(numericReading).fontFamily === mono,
    };
}'''

with sync_playwright() as api:
    browser = api.chromium.launch(headless=True, executable_path='/usr/bin/chromium', args=['--no-sandbox'])
    for width in (320, 375, 768, 1440, 1920):
        page = browser.new_page(viewport={'width': width, 'height': 960})
        page.set_content(HTML.replace('/assets/app___RUSTPROXY_ASSET_ID__.js', '')
                             .replace('/assets/style___RUSTPROXY_ASSET_ID__.css', ''))
        page.add_style_tag(content=CSS)
        page.evaluate('''() => {
            // Representative dynamically rendered Vhost/Web Service/Stream charts.
            for (const panel of ['panel-vhosts','panel-web-server','panel-streams']) {
                document.getElementById(panel).insertAdjacentHTML('beforeend', `
                    <div class="vhost-chart"><div class="vhost-chart-head">
                        <span class="small-label">Connection history</span>
                        <span class="fine">42 req/s</span></div>
                        <svg viewBox="0 0 300 54"><path d=""></path></svg>
                        <div class="stream-chart-legend"><span>RX 2 MB/s</span><span>TX 1 MB/s</span></div>
                    </div>`);
            }
            const comp = document.querySelector('[data-dashboard-widget="wide_compression_activity"] .card-heading h2');
            comp.textContent = 'Aktywność kompresji';
            // The traffic renderer inserts these series dynamically.
            document.querySelectorAll('.traffic-chart-legend').forEach(root => {
                root.innerHTML = `<li><span class="traffic-chart-label">GET requests</span><b>12</b></li>`;
            });
            const sample = document.createElement('div');
            sample.innerHTML = `<div class="www-top-row"><span>php-worker</span><b>11/s</b></div>
                <div class="traffic-bar-row"><span class="traffic-bar-label">GET</span><b class="traffic-bar-value">22</b></div>
                <div class="network-interface-rate">100 Mb/s</div>`;
            document.getElementById('panel-overview').append(sample);
        }''')
        for density in ('normal','compact','ultra'):
            for compact_body in (False, True):
                for theme in ('dark', 'light'):
                    result = page.evaluate(CHECK, {'density': density, 'compactBody': compact_body, 'theme': theme})
                    description = (width, density, compact_body, theme)
                    assert result['counts']['titles'] >= 43, (description, result['counts'])
                    assert result['counts']['mono'] >= 90, (description, result['counts'])
                    assert not result['titleErrors'], (description, result['titleErrors'][:10])
                    assert not result['monoErrors'], (description, result['monoErrors'][:10])
                    assert result['counts']['legends'] >= 39, (description, result['counts'])
                    assert result['referenceLegendSize'] == '9px', description
                    assert not result['legendErrors'], (description, result['legendErrors'][:10])
                    assert result['originalTranslation'], description
                    assert result['compressionTitleSize'] == '12px', description
                    assert result['compressionTitleCase'] == 'none', description
                    assert result['compressionLegendIsMono'], description
                    assert result['numericReadingIsMono'], description
                    assert result['unrelatedTitleSize'] != '12px', (description, result['unrelatedTitleSize'])
        print(f'PASS all chart families at {width}px (3 dashboard densities, 2 interface densities, 2 themes)')
        page.close()
    browser.close()
