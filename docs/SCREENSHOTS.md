# TODO

## Administration panel screenshots

- **Scale:** 90% (`ui_scale: 90`) for the panel (native setting); the separate documentation viewer uses browser zoom 90%.
- **Viewport:** 1600 x 1000 desktop pixels. Dialog screenshots show the active dialog; page screenshots include the full page.
- **Data:** mock-only Vhosts, Docker agents, certificates, analytics, cache, logs, TLS policy and settings; no production API or secrets.
- **Reproduction:** `python3 -m pip install playwright`, install Chromium, then run `python3 tools/screenshots/capture.py` from the repository root.
- **Limit:** these are browser/UI fixtures, not a functional, integration or performance test of the RustProxy server.

## Mock API and test data

`tools/screenshots/fixtures.py` defines example Vhosts, Web Services, Docker agents,
redirects, 404 handlers, streams, ACL profiles, TLS certificates and analytics.
`tools/screenshots/mock_server.py` handles administrator API requests locally
(including configuration writes, monitoring history and editor actions).

Run `python3 tools/screenshots/mock_server.py --port 8765` for an optional
loopback-only demo API and panel. All credentials, hostnames and IP ranges are fabricated;
demo tokens cannot authenticate against any real RustProxy instance.
