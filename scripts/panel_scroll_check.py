#!/usr/bin/env python3
"""Detect panel scroll jumps in WebKit (Safari engine) on a phone viewport.

Opens every panel and Settings tab of a running RustProxy admin panel, scrolls to
35% and 80% of the page and watches window.scrollY through several status refreshes.
Any movement without user input is reported and the script exits with status 1.

Requirements: pip install playwright && python3 -m playwright install webkit
Usage: RP_URL=http://127.0.0.1:9090 RP_USER=admin RP_PASSWORD=... python3 scripts/panel_scroll_check.py [seconds]
"""
import os
import sys

from playwright.sync_api import sync_playwright

URL = os.environ.get("RP_URL", "http://127.0.0.1:9090/")
USER = os.environ.get("RP_USER", "admin")
PASSWORD = os.environ.get("RP_PASSWORD")
SECONDS = float(sys.argv[1]) if len(sys.argv) > 1 else 8
DEVICE = os.environ.get("RP_DEVICE", "iPhone 15 Pro")


def main() -> int:
    if not PASSWORD:
        print("Set RP_PASSWORD", file=sys.stderr)
        return 2
    failures = []
    with sync_playwright() as p:
        browser = p.webkit.launch()
        page = browser.new_context(**p.devices[DEVICE]).new_page()
        page.goto(URL)
        page.wait_for_selector("#password")
        page.fill("#username", USER)
        page.fill("#password", PASSWORD)
        page.click("#login-submit")
        page.wait_for_timeout(3000)
        panels = page.evaluate("[...new Set([...document.querySelectorAll('[data-panel]')].map(x => x.dataset.panel))]")
        tabs = page.evaluate("[...document.querySelectorAll('[data-settings-tab]')].map(x => x.dataset.settingsTab)")
        targets = [(panel, None) for panel in panels if panel != "settings"] + [("settings", tab) for tab in tabs]
        for panel, tab in targets:
            page.evaluate("p => [...document.querySelectorAll('[data-panel]')].find(x => x.dataset.panel === p)?.click()", panel)
            page.wait_for_timeout(700)
            if tab:
                page.evaluate("t => document.querySelector(`[data-settings-tab=\"${t}\"]`)?.click()", tab)
                page.wait_for_timeout(700)
            height = page.evaluate("document.scrollingElement.scrollHeight - innerHeight")
            for fraction in (0.35, 0.8):
                target = int(height * fraction)
                if target < 50:
                    continue
                page.evaluate("y => scrollTo(0, y)", target)
                page.wait_for_timeout(200)
                start = page.evaluate("scrollY")
                seen = set()
                for _ in range(int(SECONDS * 2)):
                    page.wait_for_timeout(500)
                    seen.add(round(page.evaluate("scrollY")))
                moved = max(abs(value - start) for value in seen)
                name = f"{panel}/{tab}" if tab else panel
                status = "ok" if moved <= 2 else f"JUMP {moved}px"
                print(f"{name:32} y={round(start):6} {status}", flush=True)
                if moved > 2:
                    failures.append(name)
        browser.close()
    if failures:
        print("Scroll jumps:", ", ".join(sorted(set(failures))))
        return 1
    print("No scroll jumps.")
    return 0


if __name__ == "__main__":
    sys.exit(main())
