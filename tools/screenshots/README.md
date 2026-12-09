# Synthetic screenshot lab

This lab renders the **real RustProxy 0.47.5 administration interface**. It is separate
from the Rust server, runs without access to any production administrator, and
provides in-memory **mock responses for every endpoint in the bundled OpenAPI
specification**. It does not open proxy listeners, request certificates, or make
real network connections.

## Capture the panel

Install Python 3.10+, `playwright` and Chromium (the browser binary, not a
RustProxy dependency). From the repository root:

```sh
python3 -m pip install playwright
python3 tools/screenshots/capture.py
```

The script uses the available Chromium binary or Playwright's browser install.
It renders the source HTML, CSS, JS and bundled fonts in an isolated browser page.
All `fetch()` requests are intercepted in memory; no browser can call a real
RustProxy API. Missing API paths return HTTP 501. Pages and modal editors are
opened through actual panel controls, not mock drawings.

Each panel screenshot uses the panel's own **90% interface scale** (`ui_scale: 90`)
and a 1600 x 1000 viewport. The separately styled documentation Reader/OpenAPI
screens are captured at 90% browser zoom. The script regenerates both the image
library (`docs/images/screenshots/`) and indexes (`docs/SCREENSHOTS.md` and the
root `screenshots.md`). The images, metadata and source changes are reproducible.

## Test and optional local server

```sh
python3 -m unittest discover -s tools/screenshots -p 'test_*.py'
python3 tools/screenshots/mock_server.py --port 8765
```

The optional server only binds **127.0.0.1**, is **not authenticated**, and must
not be exposed publicly. It is intended for demonstration and troubleshooting,
never to run on a production network. Example hosts use `.test` names and
TEST-NET IP ranges; tokens are deliberately invalid.

## Scope

Fixtures include Vhosts, backend pools, Web Services, Docker agents and
containers, redirects, 404 hosts, TCP/UDP streams, ACL profiles, TLS inventory,
requests, errors, backend rates, per-object metrics history, cache data, traffic,
live/stored logs, config revisions, alert rules and preferences. CRUD simulation
updates state only in this process and resets on restart. The implementation is
for screenshot/UI coverage, **not integration testing or proof that a proxy
feature works in production**.
