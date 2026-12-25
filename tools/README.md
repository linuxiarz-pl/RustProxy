# Developer tools

These files are not required by the running RustProxy proxy process.

- [VCL fixtures](dev/fixtures/vcl_regression/README.md) contain source examples
  and importer snapshots for regression investigation.
- `bench/bench.sh` compares RustProxy with Nginx and HAProxy on one machine
  (see [Performance](../docs/PERFORMANCE.md)); `bench/compare.sh` adds Envoy, Apache, lighttpd,
  Caddy and Traefik; `bench/paths.sh` compares RustProxy builds on uploads, large files, cache
  hits, HTTP/2 and other request types; `bench/cores.sh` measures scaling over CPU cores; `pgo/build.sh` produces a profile-guided
  release binary, about 60-80% faster on the request path (`--features LIST` for a variant such
  as mimalloc, `--out FILE` to copy the result; `./dev.sh release-pgo` wraps it and installs
  `target/release/rust-proxy`).
- `docs/graphics.py` draws the SVG graphics of the README and the guides into `docs/images`;
  the benchmark figures in it must match `docs/PERFORMANCE.md`.
- `legacy/backup.py` retains the SQLite snapshot helper used by offline tests.
  Operator backups use `rust-proxy backup create`; see [Backup and recovery](../docs/BACKUP.md).

Run `./dev.sh check` and `./dev.sh test` for Rust validation.
`python3 scripts/preflight.py` checks that the four core source/build files exist.
