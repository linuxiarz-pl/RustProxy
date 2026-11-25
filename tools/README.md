# Developer tools

These files are not required by the running RustProxy proxy process.

- [VCL fixtures](dev/fixtures/vcl_regression/README.md) contain source examples
  and importer snapshots for regression investigation.
- `legacy/backup.py` retains the SQLite snapshot helper used by offline tests.
  Operator backups use `rust-proxy backup create`; see [Backup and recovery](../docs/BACKUP.md).

Run `./dev.sh check` and `./dev.sh test` for Rust validation.
`python3 scripts/preflight.py` checks that the four core source/build files exist.
