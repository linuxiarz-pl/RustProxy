#!/usr/bin/env python3
"""Simulated Chromium regression for unified subdued metric/chart titles.

Tests computed CSS in the assembled panel DOM; not a live Rust server.
"""
from pathlib import Path
from panel_html import render_admin_index
from playwright.sync_api import sync_playwright

ROOT = Path(__file__).resolve().parents[2]
HTML = render_admin_index(ROOT)
CSS = (ROOT / 'src/admin/web/style.css').read_text(encoding='utf-8')

CHECK = r'''({theme, density}) => {
    document.documentElement.dataset.theme = theme;
    document.documentElement.dataset.dashboardDensity = density;
    const grid = document.getElementById('dashboard-overview-grid');
    const probe = document.createElement('span');
    probe.style.color = 'var(--muted)';
    document.body.append(probe);
    const expected = getComputedStyle(probe).color;
    probe.style.color = 'var(--text)';
    const primary = getComputedStyle(probe).color;
    probe.remove();

    const color = node => getComputedStyle(node).color;
    const cards = [...grid.children].filter(node => node.hasAttribute('data-dashboard-widget'));
    const titles = cards.map(card => {
        let node;
        if (card.classList.contains('stat')) node = card.querySelector(':scope > span:first-child');
        else if (card.matches('.system-card,.connection-card')) node = card.querySelector('.overview-chart-heading');
        else node = card.querySelector('.mini-heading > h3') || card.querySelector('.card-heading h2');
        return [card.dataset.dashboardWidget, node];
    });
    const otherSelectors = [
        '#panel-cache .stats-grid .stat > span:first-child',
        '#panel-transform .stats-grid .stat > span:first-child',
        '#panel-traffic .stat > span:first-child',
        '#panel-cache > .card .card-heading h2',
        '#panel-transform > .card .card-heading h2',
        '.traffic-chart-card > h3.subheading',
        '.function-live-chart-heading > strong',
        '.mini-live-chart-head > span:first-child',
        '.vhost-chart-head > span:first-child',
        '.vhost-live-metric > span',
    ];
    // Include dynamically rendered Vhost/Streams chart and Vhost metric titles.
    const container = document.getElementById('panel-vhosts');
    const fixture = document.createElement('div');
    fixture.innerHTML = `<div class="vhost-chart"><div class="vhost-chart-head">
       <span class="small-label">Connections history</span><span class="fine">42/s</span>
       </div></div><div class="vhost-live-metric"><span>Requests</span><strong>42</strong></div>`;
    container.append(fixture);
    const otherTitles = otherSelectors.flatMap(selector => [...document.querySelectorAll(selector)]
        .map(node => [selector, node]));
    const errors = [...titles, ...otherTitles].flatMap(([name, node]) => {
        if (!node) return [`${name} missing title`];
        if (color(node) !== expected) return [`${name}: ${color(node)} != ${expected} (${node.textContent.trim().slice(0, 35)})`];
        return [];
    });
    const numeric = [
        document.querySelector('#system-cpu'),
        document.querySelector('#panel-overview .system-card .card-heading h2'),
        document.querySelector('#panel-overview .connection-card .card-heading h2'),
        document.querySelector('[data-dashboard-widget="requests"] > strong'),
        fixture.querySelector('.vhost-live-metric strong'),
    ].map(node => ({node: node && node.outerHTML.slice(0, 80), color: node && color(node)}));
    fixture.remove();
    return {expected, primary, count: titles.length, otherCount: otherTitles.length,
            errors, numeric};
}'''

with sync_playwright() as playwright:
    browser = playwright.chromium.launch(headless=True, executable_path='/usr/bin/chromium', args=['--no-sandbox'])
    for width in (320, 768, 1440):
        page = browser.new_page(viewport={'width': width, 'height': 900})
        page.set_content(HTML.replace('/assets/app___RUSTPROXY_ASSET_ID__.js', '')
                             .replace('/assets/style___RUSTPROXY_ASSET_ID__.css', ''))
        page.add_style_tag(content=CSS)
        for theme in ('dark', 'light', 'ultra_dark'):
            for density in ('normal', 'compact', 'ultra'):
                result = page.evaluate(CHECK, {'theme': theme, 'density': density})
                descriptor = width, theme, density
                assert result['count'] == 78, (descriptor, result['count'])
                assert result['otherCount'] >= 35, (descriptor, result['otherCount'])
                assert result['primary'] != result['expected'], (descriptor, result)
                assert not result['errors'], (descriptor, result['errors'][:25])
                assert all(item['color'] == result['primary'] for item in result['numeric']), (descriptor, result['numeric'])
        print(f'PASS muted titles, primary numeric readings at {width}px (3 themes, 3 densities)')
        page.close()
    browser.close()
print('PASS subdued metric/chart title CSS (simulated Chromium, no Rust runtime)')
