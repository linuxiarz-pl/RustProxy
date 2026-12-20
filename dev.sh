#!/usr/bin/env bash
set -euo pipefail
ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd)"
cd "$ROOT"
umask 077
if [[ -f .env ]]; then
    set -a
    source .env
    set +a
fi
if ! command -v cargo >/dev/null 2>&1 && [[ -x "$HOME/.cargo/bin/cargo" ]]; then
    export PATH="$HOME/.cargo/bin:$PATH"
fi
RUSTPROXY_VERSION="$(python3 scripts/version.py)"
mode="${1:-run}"
if [[ $# -gt 0 ]]; then shift; fi
case "$mode" in
    help|-h|--help)
        cat <<HELP
RustProxy ${RUSTPROXY_VERSION}
  ./dev.sh                    Build and start proxy + local panel
  ./dev.sh run [serve flags]   Same, with extra server options
  ./dev.sh admin setup-token   Generate/print a one-time setup capability before first login
  ./dev.sh admin init --username NAME
                              Create the sole administrator (hidden password prompt)
  ./dev.sh admin reset-password
                              Recover the password and revoke all existing sessions
  ./dev.sh admin logout-all    Revoke sessions without changing the password
  ./dev.sh admin status        Show administrator setup status
  ./dev.sh tls generate --name app --hosts app.localhost,alias.localhost
                              Create a named self-signed certificate (no overwrite)
  ./dev.sh tls import --name app --cert fullchain.pem --key privkey.pem
                              Validate and import a PEM pair (private key mode 600)
  ./dev.sh tls deploy --id app --cert /etc/letsencrypt/live/app/fullchain.pem --key /etc/letsencrypt/live/app/privkey.pem
                              Deploy an externally issued pair to an existing manual certificate id
  ./dev.sh tls reload          Re-read and hot-apply configured certificate files without changing config revision
  ./dev.sh config reload      Revalidate the current runtime configuration
  ./dev.sh doctor             Check core source files and show available build tools
  ./dev.sh token               Compatibility alias for admin setup-token
  ./dev.sh config get          Export the running desired config as JSON
  ./dev.sh config apply FILE   Validate, persist and hot-apply a JSON document
  ./dev.sh config validate FILE
                              Validate only; works without a running server
  ./dev.sh backup DIRECTORY    Back up SQLite and configured certificates using Python 3
  ./dev.sh acme --doctor       Check local Certbot availability without network access
  ./dev.sh acme --cert-dir DIR Read provider request JSON from stdin; stage PEM files
  ./dev.sh test                Check all Rust targets and run Rust tests
  ./dev.sh build               Build the development binary only
  ./dev.sh release             Build an optimized binary (target/release/rust-proxy)
  ./dev.sh release-pgo [--features mimalloc] [--duration S]
                              Profile-guided release build (builds twice and trains with
                              traffic, about 20 minutes); installs the result as
                              target/release/rust-proxy. Needs wrk, openssl, curl
  ./dev.sh fmt                 Format Rust sources with rustfmt
  ./dev.sh check               Cargo check for all targets

Defaults: HTTP 127.0.0.1:8080, HTTPS 127.0.0.1:8443, panel 127.0.0.1:9090.
The optional diagnostic origin uses 127.0.0.1:9000 and is OFF by default.
Set RUST_PROXY_TLS=0 to disable the TLS listener. Default certificate is self-signed.
Set RUST_PROXY_DEMO=1 to explicitly start a diagnostic origin and seed a NEW database.
Configuration options: .env.example, README.md, docs/API.md, ./dev.sh run --help.
HELP
        exit 0 ;;
    run|admin|token|config|tls|doctor|backup|test|build|release|release-pgo|fmt|check|acme) ;;
    *) printf 'Unknown command: %s. Use ./dev.sh help\n' "$mode" >&2; exit 2 ;;
esac
if [[ "$mode" == "backup" ]]; then
    exec python3 tools/legacy/backup.py --data-dir "${RUST_PROXY_DATA_DIR:-$ROOT/data}" "$@"
fi
if ! command -v python3 >/dev/null 2>&1; then
    printf 'Python 3.10+ is required for build assets.\n' >&2
    exit 127
fi
python3 -c 'import sys; sys.exit(0 if sys.version_info >= (3, 10) else "Python 3.10+ is required.")'
if [[ "$mode" == "doctor" ]]; then
    python3 scripts/preflight.py
    printf 'Core source files: OK\n'
    for tool in cargo rustc cc python3; do
        printf '%s: ' "$tool"
        command -v "$tool" || printf 'NOT FOUND\n'
    done
    exit 0
fi
if [[ "$mode" == "acme" ]]; then exec python3 scripts/runtime/acme_provider.py "$@"; fi
python3 scripts/preflight.py
if ! command -v cargo >/dev/null 2>&1; then
    cat >&2 <<'MISSING'
Rust/Cargo is not installed or not in PATH.
Install the stable Rust toolchain using https://rustup.rs, then open a new terminal.
Linux also needs a C compiler/linker (for example: build-essential or gcc).
macOS: install the Xcode command line tools. Windows: use WSL2 + Bash.
This script does not install system software or run sudo automatically.
MISSING
    exit 127
fi
ensure_rust_toolchain() {
    # Cargo.toml rust-version is the minimum compiler; dependency updates can raise it.
    local required installed
    required="$(python3 -c 'import tomllib; print(tomllib.load(open("Cargo.toml","rb"))["package"].get("rust-version",""))')"
    [[ -n "$required" ]] || return 0
    installed="$(rustc --version 2>/dev/null | awk '$1 == "rustc" { sub(/-.*/, "", $2); print $2; exit }')"
    if [[ -n "$installed" ]] && python3 scripts/rust_version_at_least.py "$installed" "$required"; then
        return 0
    fi
    printf 'Rust %s is older than the required %s.\n' "${installed:-?}" "$required" >&2
    if ! command -v rustup >/dev/null 2>&1; then
        printf 'Update Rust to %s or newer (rustup is not installed; see https://rustup.rs).\n' "$required" >&2
        exit 1
    fi
    printf 'Running: rustup update stable\n' >&2
    rustup update stable
    installed="$(rustc --version 2>/dev/null | awk '$1 == "rustc" { sub(/-.*/, "", $2); print $2; exit }')"
    if [[ -z "$installed" ]] || ! python3 scripts/rust_version_at_least.py "$installed" "$required"; then
        printf 'Rust is still %s after rustup update stable; %s is required. Check rust-toolchain.toml and rustup default.\n' "${installed:-?}" "$required" >&2
        exit 1
    fi
    printf 'Rust updated to %s.\n' "$installed" >&2
}
if [[ "$mode" != "fmt" && "${RUST_PROXY_SKIP_TOOLCHAIN_CHECK:-0}" != "1" ]]; then
    ensure_rust_toolchain
fi
export RUST_PROXY_DATA_DIR="${RUST_PROXY_DATA_DIR:-$ROOT/data}"
export RUST_PROXY_PROXY_LISTEN="${RUST_PROXY_PROXY_LISTEN:-127.0.0.1:8080}"
export RUST_PROXY_ADMIN_LISTEN="${RUST_PROXY_ADMIN_LISTEN:-127.0.0.1:9090}"
if [[ "${RUST_PROXY_TLS:-1}" == "1" ]]; then
    export RUST_PROXY_TLS_LISTEN="${RUST_PROXY_TLS_LISTEN:-127.0.0.1:8443}"
else
    unset RUST_PROXY_TLS_LISTEN
fi
export RUST_PROXY_DEMO_LISTEN="${RUST_PROXY_DEMO_LISTEN:-127.0.0.1:9000}"
export RUST_LOG="${RUST_LOG:-rust_proxy=info,warn}"
export CARGO_TARGET_DIR="${CARGO_TARGET_DIR:-$ROOT/target}"
if [[ "$CARGO_TARGET_DIR" != /* ]]; then export CARGO_TARGET_DIR="$ROOT/$CARGO_TARGET_DIR"; fi
if [[ "$mode" == "fmt" ]]; then exec cargo fmt --all "$@"; fi
if [[ ! -f Cargo.lock ]]; then
    printf 'Resolving dependencies once; creating Cargo.lock (keep it for future builds).\n' >&2
    cargo generate-lockfile
fi
case "$mode" in
    check) exec cargo check --locked --all-targets "$@" ;;
    release) exec cargo build --locked --release "$@" ;;
    release-pgo)
        # Instrumented build, training run, profile merge, final build (tools/pgo/build.sh).
        if command -v rustup >/dev/null 2>&1 && ! rustup component list --installed 2>/dev/null | grep -q '^llvm-tools'; then
            printf 'Running: rustup component add llvm-tools-preview\n' >&2
            rustup component add llvm-tools-preview
        fi
        export PGO_DIR="${PGO_DIR:-$CARGO_TARGET_DIR/pgo}"
        exec tools/pgo/build.sh --out "$CARGO_TARGET_DIR/release/rust-proxy" "$@" ;;
esac
if [[ "$mode" == "test" ]]; then
    printf 'Checking all Rust targets before tests...\n' >&2
    cargo check --locked --all-targets
fi
printf "Building RustProxy %s...\n" "$RUSTPROXY_VERSION" >&2
cargo build --locked
BIN="$CARGO_TARGET_DIR/debug/rust-proxy"
case "$mode" in
    build) printf 'Binary: %s\n' "$BIN" ;;
    token) exec "$BIN" token "$@" ;;
    admin) exec "$BIN" admin "$@" ;;
    config) exec "$BIN" config "$@" ;;
    tls) exec "$BIN" tls "$@" ;;
    test)
        cargo test --locked --all-targets ;;
    run)
        args=(serve)
        if [[ "${RUST_PROXY_DEMO:-0}" == "1" ]]; then args+=(--demo); fi
        exec "$BIN" "${args[@]}" "$@" ;;
esac
