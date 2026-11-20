# Developer and operator tools

These files are not required by the running RustProxy proxy process.

- `dev/` - local mock services and diagnostic traffic/compression helpers.
  - `dev/cache_edge_smoke.py` - black-box cache/VCL edge-case test of the real binary: `local --binary target/release/rust-proxy` (mock origin + headless proxy, 67 checks incl. cross-user leak detection) or read-only `remote --base https://... --static /x.css --page / --cookie '...'` against a vhost with *Expose status* enabled.
- `audit/` - explicit operator audit/probe tools.
- `legacy/` - retained compatibility/release-test helpers; not the supported production workflow.

The removed `checks/` tree is not shipped. Use `./dev.sh check` and `./dev.sh test` for Rust validation; source/upgrade preflight lives in `scripts/preflight.py`.
