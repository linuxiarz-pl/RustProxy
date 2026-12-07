# Administration tests

The administration module's behavioral and HTTP/API tests live in this directory.

- `mod.rs` contains shared fixtures (`fixture`, `fixture_with_config`,
  `fixture_with_metrics_dir`, `fixture_with_certificate_storage`, `request`,
  and `json_body`) and declares the feature-specific test modules.
- Place new tests in the relevant feature module and use `use super::*;`
  to access the fixtures and administration API functions.
- Prefer checks of HTTP behavior, security properties and JSON contracts to
  assertions matching minified CSS/JavaScript source bytes.
- Keep truly module-local unit tests next to their implementation (for example,
  `src/admin/documentation/tests.rs` and `src/admin/public/tests.rs`).

Run `cargo test --lib admin::tests` for this suite or `./dev.sh test` for
all project tests. For new `include_str!` references, remember that source
paths are resolved relative to each test file in this directory.
