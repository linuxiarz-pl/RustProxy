#!/usr/bin/env bash
# Pull, build and update an installed RustProxy without filling the disk.
#
#   sudo bash safe-update.sh [--no-pull] [--no-pgo] [--check] [--features LIST] [-- UPDATE_OPTIONS]
#
# The running service is not touched until the new binary is built and there is room for the
# update and a rollback. Backups are never removed before a successful update; update.sh then
# keeps the newest ones. Only files that can be recreated are deleted to make room: Cargo
# build output of this source tree and the COLD cache copies inside old backups.
#
#   --check      show the state and the space needed, change nothing
#   --no-pull    build the current source tree
#   --no-pgo     ordinary release build (faster, less space, slower binary)
#   --features   Cargo features, for example mimalloc
set -euo pipefail

ROOT="$(cd -- "$(dirname -- "${BASH_SOURCE[0]}")" && pwd -P)"
PREFIX="${RUSTPROXY_PREFIX:-/opt/rustproxy}"
SERVICE=rustproxy.service
PULL=1 PGO=1 CHECK=0 FEATURES=""
ORIGINAL=("$@")
while (($#)); do
    case "$1" in
        --no-pull) PULL=0 ;;
        --no-pgo) PGO=0 ;;
        --check) CHECK=1 ;;
        --features) FEATURES="${2:?--features needs a list}"; shift ;;
        -h|--help) sed -n '2,15p' "${BASH_SOURCE[0]}"; exit 0 ;;
        --) shift; break ;;
        *) printf 'Unknown option: %s (see --help)\n' "$1" >&2; exit 2 ;;
    esac
    shift
done

say() { printf '\n== %s\n' "$*"; }
die() { printf '\nERROR: %s\n' "$*" >&2; exit 1; }
free_mb() { df -Pm -- "$1" | awk 'NR == 2 { print $4 }'; }

cd "$ROOT"
[[ $EUID -eq 0 ]] || die "run as root"
for tool in python3 flock git df; do command -v "$tool" >/dev/null || die "missing tool: $tool"; done
[[ -f Cargo.toml && -f update.sh && ! -L target ]] || die "$ROOT is not a usable RustProxy source tree"
[[ -f "$PREFIX/install.json" && -L "$PREFIX/current" ]] || die "no managed installation in $PREFIX"
DATA="$(python3 -c 'import json,sys; print(json.load(open(sys.argv[1]))["data_dir"])' "$PREFIX/install.json")"
[[ "$DATA" == /*/* && -d "$DATA" && ! -L "$DATA" ]] || die "unexpected data directory: $DATA"

if [[ -z "${RUSTPROXY_SAFE_UPDATE_LOCKED:-}" ]]; then
    exec 9>/run/lock/rustproxy-safe-update.lock
    flock -n 9 || die "another safe-update.sh is running"
    export RUSTPROXY_SAFE_UPDATE_LOCKED=1
fi

say "Installed data"
# A broken installation must be repaired first: an update would back up the broken state.
python3 - "$DATA/config.sqlite3" <<'PY' || die "$DATA is damaged or incomplete. Do not delete $PREFIX/backups; restore the newest backup first."
import sqlite3, sys
try:
    db = sqlite3.connect(f"file:{sys.argv[1]}?mode=ro", uri=True, timeout=10)
    if db.execute("PRAGMA quick_check").fetchone()[0] != "ok":
        sys.exit("config.sqlite3 failed its integrity check")
    row = db.execute("SELECT revision FROM configuration WHERE id = 1").fetchone()
    if row is None:
        sys.exit("config.sqlite3 holds no configuration")
    print(f"configuration revision {row[0]}, database intact")
except sqlite3.Error as error:
    sys.exit(f"config.sqlite3: {error}")
PY
WAS_ACTIVE=0
if systemctl is-active --quiet "$SERVICE"; then WAS_ACTIVE=1; fi
((WAS_ACTIVE)) || printf 'NOTE: %s is not running now.\n' "$SERVICE"

# Data without the parts that are not backed up. Twice: one backup, one possible restore.
data_mb="$(du -sm --exclude="$DATA/cache" --exclude="$DATA/acme-python*" -- "$DATA" | cut -f1)"
if ((PGO)); then build_mb=4000; else build_mb=2500; fi
update_mb=$((data_mb * 2 + 600))

old_caches() {
    [[ -d "$PREFIX/backups" && ! -L "$PREFIX/backups" ]] || return 0
    find "$PREFIX/backups" -mindepth 3 -maxdepth 3 -type d -path '*/before-*/data/cache' -print0
}
clean_builds() {
    [[ -d target ]] || return 0
    if command -v pgrep >/dev/null && pgrep -x 'cargo|rustc' >/dev/null; then
        die "a Cargo build is running; wait until it ends"
    fi
    rm -rf -- "$ROOT/target/pgo" "$ROOT/target/debug"
}

say "Disk space"
printf 'Free: %s MB for the build, %s MB for %s\n' "$(free_mb "$ROOT")" "$(free_mb "$PREFIX")" "$PREFIX"
printf 'Needed: about %s MB for the build and %s MB for backup and rollback\n' "$build_mb" "$update_mb"
if ((CHECK)); then
    printf 'Would be deleted first:\n'
    { old_caches; find "$ROOT/target" -mindepth 1 -maxdepth 1 -type d \( -name pgo -o -name debug \) -print0 2>/dev/null || true; } |
        xargs -0r du -sh --
    exit 0
fi

if ((PULL)); then
    say "Source"
    [[ -z "$(git status --porcelain --untracked-files=no)" ]] || die "the source tree has local changes; commit or discard them, or use --no-pull"
    before="$(git rev-parse HEAD)"
    git pull --ff-only
    if [[ "$(git rev-parse HEAD)" != "$before" ]]; then
        # Continue with the script that belongs to the new source.
        exec bash "$ROOT/safe-update.sh" --no-pull "${ORIGINAL[@]}"
    fi
fi

say "Making room"
clean_builds
while IFS= read -r -d '' dir; do
    printf 'Removing cache copy from backup: %s\n' "$dir"
    rm -rf -- "$dir"
done < <(old_caches)
printf 'Free: %s MB\n' "$(free_mb "$ROOT")"

same_fs=0
if [[ "$(stat -c %d "$ROOT")" == "$(stat -c %d "$PREFIX")" ]]; then same_fs=1; fi
need=$build_mb
if ((same_fs)); then need=$((build_mb + update_mb)); fi
if (($(free_mb "$ROOT") < need || $(free_mb "$PREFIX") < update_mb)); then
    printf '\nLargest directories:\n' >&2
    du -xm --max-depth=3 /var /opt /root /home 2>/dev/null | sort -rn | head -12 >&2 || true
    die "not enough disk space: about $need MB needed, $(free_mb "$ROOT") MB free. Nothing was changed in the running installation."
fi

say "Build ($(git rev-parse --short HEAD 2>/dev/null || echo source), service keeps running)"
cleanup_build() { rm -rf -- "$ROOT/target/pgo"; }
trap cleanup_build EXIT
args=()
if [[ -n "$FEATURES" ]]; then args+=(--features "$FEATURES"); fi
if ((PGO)); then
    CARGO_INCREMENTAL=0 nice -n 10 bash dev.sh release-pgo --low-disk ${args[@]+"${args[@]}"}
else
    CARGO_INCREMENTAL=0 nice -n 10 bash dev.sh release ${args[@]+"${args[@]}"}
fi
cleanup_build
[[ -x target/release/rust-proxy ]] || die "the build produced no binary"
target/release/rust-proxy --version

(($(free_mb "$PREFIX") >= update_mb)) || die "only $(free_mb "$PREFIX") MB left after the build, $update_mb MB needed. The running installation was not changed."

say "Update"
bash update.sh "$@"

say "Result"
"$PREFIX/current/rust-proxy" --version
if ((WAS_ACTIVE)); then
    systemctl is-active --quiet "$SERVICE" || die "$SERVICE is not running; see: journalctl -u rustproxy"
fi
printf 'Service: %s\n' "$(systemctl is-active "$SERVICE" || true)"
df -h -- "$PREFIX" | cat
