# Installation, updates and first start

Use maintained packages whenever possible. For custom installations, use the scripts included with this source version; do not combine parts of different releases.

## Supported entry points

| Installation | Recommended starting point |
| --- | --- |
| Linux DEB/RPM (RustProxy server) | <https://re.linuxiarz.pl/>; two variants, `rustproxy` and `rustproxy-mimalloc`, see [Package variants](#package-variants-rustproxy-and-rustproxy-mimalloc) |
| Docker host discovery agent (independent DEB/RPM)po | `sudo apt install rustproxy-docker-agent` or `sudo dnf install rustproxy-docker-agent`; see [Docker discovery](DOCKER_DISCOVERY.md) |
| FreeBSD 15 package | <https://repo.linuxiarz.pl/>, `pkg install rustproxy security/py-certbot`; see [ACME prerequisites](#acme-prerequisites) |
| OPNsense plugin | <https://rustproxy-opn.linuxiarz.pl/> |
| Debian 13+ source bootstrap | `install-debian13.sh` from the project repository |
| Manual Linux/systemd install | Compile the application; use `install.sh` and `update.sh` |
| OCI container | Included `Dockerfile`; see [Docker / OCI container](#docker--oci-container) |

Package/plugin instructions and maintenance policies are maintained separately from the source archive. The optional Docker agent is packaged independently of RustProxy's main service for **Linux amd64/x86_64 only**, not FreeBSD pkg. On a Docker host, the agent can also be installed manually from `docker-agent/install.sh`; the installer and packages preserve existing tokens and TLS keys. See [Docker discovery](DOCKER_DISCOVERY.md) and [agent operations](../docker-agent/README.md).

## Package variants: rustproxy and rustproxy-mimalloc

Since 0.53.0 the Linux repository (DEB, RPM, SUSE and Arch) publishes two packages of the same RustProxy version, both built with profile guidance (PGO, see [Performance](PERFORMANCE.md#profile-guided-build-pgo-0530)):

| Package | Memory allocator | Choose it when |
| --- | --- | --- |
| `rustproxy` | system allocator (glibc) | the default for almost every server: lowest memory use, same speed in the standard scenarios |
| `rustproxy-mimalloc` | [mimalloc](https://github.com/microsoft/mimalloc), compiled in (`--features mimalloc`) | the HOT cache holds many objects that are replaced constantly and the server has at least 30% RAM headroom (about 25% more memory, much higher throughput under cache turnover; see [Memory allocator](PERFORMANCE.md#memory-allocator)) |

Both install the same service (`rustproxy.service`), user, `/etc/rustproxy` and `/var/lib/rustproxy`, so they **conflict** and only one can be installed. Switching keeps the configuration and data; the package manager removes the other variant and the service restarts on the new binary:

```bash
sudo apt install rustproxy-mimalloc      # or: sudo dnf install ... / sudo zypper install ... / sudo pacman -S ...
sudo apt install rustproxy               # back to the system allocator
```

On a mimalloc build `memory_allocator` in `GET /api/status` is `null`, because the glibc statistics do not exist there. The OPNsense and FreeBSD packages have only the default allocator.

## Debian 13+ source bootstrap

Review the remote script before execution. On a managed installation, `auto` selects install or update from `/opt/rustproxy/install.json`.

```bash
# Initial install or existing managed update
wget -qO- https://git.linuxiarz.pl/gru/RustProxy/raw/branch/master/install-debian13.sh | bash

# Explicit managed update
wget -qO- https://git.linuxiarz.pl/gru/RustProxy/raw/branch/master/install-debian13.sh | bash -s -- update

# Without the profile-guided build (quick plain build, no wrk installation), install or update
wget -qO- https://git.linuxiarz.pl/gru/RustProxy/raw/branch/master/install-debian13.sh | RUSTPROXY_PGO=0 bash
wget -qO- https://git.linuxiarz.pl/gru/RustProxy/raw/branch/master/install-debian13.sh | RUSTPROXY_PGO=0 bash -s -- update
```

`RUSTPROXY_PGO=0` has to be set for the `bash` that runs the script (right before `bash`, as above; with `sudo` write `sudo RUSTPROXY_PGO=0 bash`, because `sudo` drops the environment of the calling shell). It applies to both install and update; the default is `1` (PGO). Use it on small servers, where the default single build job makes the two builds of the PGO build very slow, or when the training run cannot use the local ports 18081, 18444, 19101 and 19444.

The script installs dependencies (including `wrk`), builds as an unprivileged build user, then uses the local deployment scripts. Since 0.53.0 the build is profile-guided by default (`tools/pgo/build.sh`: instrumented build, training run on 127.0.0.1, optimised build), so it compiles twice and takes about 20 minutes on 6 cores, much longer with the default single build job on a small server. If the PGO build fails, the script falls back to the plain `cargo build --release --locked`; set `RUSTPROXY_PGO=0` to skip PGO (and the `wrk` installation) from the start. Run it only on Debian 13+ and with access to its required repositories. Installing from a moving `master` branch does **not** pin a specific audited release; use a reviewed commit when reproducibility matters.

## Build from the source

The minimum Rust version is declared in `Cargo.toml` (`rust-version`); `rust-toolchain.toml` selects the `stable` channel. Use Cargo, a C compiler/linker, Bash and Python 3 (Python 3.11+ is advisable for project checks). Run as a normal build user:

```bash
bash dev.sh doctor
bash dev.sh check
bash dev.sh test
bash dev.sh release
```

Since 0.51.1 `dev.sh` compares `rustc` with `rust-version` in `Cargo.toml` before building and runs `rustup update stable` automatically when the installed compiler is older (set `RUST_PROXY_SKIP_TOOLCHAIN_CHECK=1` to skip). `update.sh` refuses a binary whose `--version` differs from the source tree, so a forgotten or failed `dev.sh release` after `git pull` cannot install the previous build again.

For a profile-guided build, like the one used for the packages, run `bash dev.sh release-pgo` instead (add `--features mimalloc` for the mimalloc variant). It builds an instrumented binary, trains it with local traffic, rebuilds with the profile and installs the result as `target/release/rust-proxy`, so `update.sh` picks it up. It needs `wrk`, `openssl` and `curl` (and optionally `h2load`), installs the `llvm-tools-preview` rustup component when it is missing, and takes about 20 minutes on 6 cores because it compiles twice. The binary behaves exactly like a normal release build and is about 50-80% faster per core on the request path (see [Performance](PERFORMANCE.md#profile-guided-build-pgo-0530)).

`dev.sh release` builds the application; it is not equivalent to a successful production rollout. Cargo dependencies must be available to the build environment; Swagger UI 5.33.1 is vendored in `third_party/swagger-ui-5.33.1/` and needs no download (set `SWAGGER_UI_DOWNLOAD_URL` or `SWAGGER_UI_ARCHIVE_SHA256` to build from an explicit archive instead). An example systemd unit is in `deploy/`.

For a first Linux/systemd installation:

```bash
bash install.sh --plan --binary target/release/rust-proxy
sudo bash install.sh --binary target/release/rust-proxy
```

Use `--plan` to inspect changes first. The installer refuses existing unmanaged/nonempty state rather than overwriting it. Common options include `--prefix`, `--data-dir`, `--http`, `--https`, `--no-https`, `--admin`, `--allow-remote-admin` and `--no-start` (see `install.sh --help`).

## Building on FreeBSD (with PGO)

The FreeBSD package (`rustproxy`) and the OPNsense plugin (`os-rustproxy`) are cross-compiled on Linux. A profile-guided (PGO) build has to run the instrumented binary for its training, which is not possible in a cross build, so **those packages are not PGO builds**. To get the profile-guided speed-up (see [Performance](PERFORMANCE.md#profile-guided-build-pgo-0530)), build the binary on a FreeBSD machine and install it over the package binary. The figures in the Performance guide were measured on Linux; they have not been measured on FreeBSD, and this procedure has not been tested there, so check it on a test machine first.

Requirements:

```sh
pkg install bash python3 git curl openssl wrk-luajit      # wrk is the port benchmarks/wrk; build it from ports if there is no package for your release
pkg install nghttp2                                       # optional: h2load, used for the HTTP/2 part of the training
```

Install Rust with [rustup](https://rustup.rs) (`rustup component add llvm-tools-preview` adds `llvm-profdata`; `dev.sh release-pgo` does this itself). If you use the system `rust` package instead, it may not ship `llvm-profdata`: then install an `llvm` package with the same LLVM major version as `rustc -vV` reports and make sure `llvm-profdata` is in `PATH`; a profile from a different LLVM version can be rejected. The build needs Rust at least as new as `rust-version` in `Cargo.toml`, `bash` (not `/bin/sh`) and a C compiler (the base `clang` is enough).

Build (about 20 minutes on 6 cores; the training run uses `127.0.0.1` ports 18081, 18444, 19101 and 19444):

| Variant | Command | Result |
| --- | --- | --- |
| PGO, system allocator (like package `rustproxy`) | `bash dev.sh release-pgo` | `target/release/rust-proxy` |
| PGO, mimalloc (like package `rustproxy-mimalloc`) | `bash dev.sh release-pgo --features mimalloc` | `target/release/rust-proxy` |
| PGO, shorter training | `bash dev.sh release-pgo --duration 5` | `target/release/rust-proxy` |
| PGO, without `dev.sh` | `tools/pgo/build.sh --features mimalloc --out /tmp/rust-proxy` | the file given by `--out` |
| no PGO (plain release build) | `bash dev.sh release` | `target/release/rust-proxy` |

```sh
git clone https://git.linuxiarz.pl/gru/RustProxy.git && cd RustProxy
bash dev.sh release-pgo
target/release/rust-proxy --version
```

Install the result over the package binary (`rustproxy` package: the binary is `/usr/local/sbin/rust-proxy`, the service is `rustproxy`, enabled with `rustproxy_enable="YES"` in `/etc/rc.conf`):

```sh
service rustproxy stop
install -m 0555 target/release/rust-proxy /usr/local/sbin/rust-proxy
service rustproxy start
```

Notes:

- Build on the same FreeBSD major version as the machine that runs the binary (a binary built on FreeBSD 15 is for FreeBSD 15 and later 15.x releases).
- The next `pkg upgrade` of `rustproxy` (or an OPNsense update of the plugin) replaces the binary with the non-PGO one, and `pkg check -s` reports the changed checksum. Repeat the installation after upgrading, or `pkg lock rustproxy` to hold the package. On OPNsense the binary is at the same path; restart the service the usual way after replacing it.
- Configuration and data are not touched; the behavior is the same as with the package binary.
- Choose the mimalloc variant only for the cache workload described in [Memory allocator](PERFORMANCE.md#memory-allocator).

## Defaults and administrator setup

For the standard managed Linux installation:

| Item | Default |
| --- | --- |
| HTTP frontend | `0.0.0.0:80` |
| HTTPS frontend | `0.0.0.0:443` with an initially self-signed certificate |
| Administration | `127.0.0.1:9090`, HTTP on loopback |
| Installation | `/opt/rustproxy/current/` |
| Private data | `/var/lib/rustproxy` |
| Service account | `rustproxy` |

The first installation has no predefined administrator and no application Vhosts. Obtain the one-time setup token locally:

```bash
sudo -u rustproxy /opt/rustproxy/current/rust-proxy \
  --data-dir /var/lib/rustproxy admin setup-token
```

Use the setup page, or initialize the account interactively using `admin init`. To access loopback administration from another machine, tunnel over SSH:

```bash
ssh -L 9090:127.0.0.1:9090 operator@server
```

Then visit `http://127.0.0.1:9090` on your workstation. For a directly reachable administration listener, configure **Settings / Administration / HTTPS** and a suitable certificate, restrict the network, save and restart. Do not publish unauthenticated or plain-HTTP administration over the Internet. Public frontend HTTPS and administration HTTPS are separate.

### Listeners and networking

- Assign a trusted public certificate to the relevant hosts before exposing them.
- Configure DNS to reach the intended public listener; check IPv4/IPv6 and firewall rules.
- HTTP/3 needs UDP on the HTTPS port as well as TCP for normal HTTPS.
- Listener bindings supplied explicitly via service arguments/systemd are locked against panel changes. Public, HTTP/3 and stream listener changes apply live; the administration listener, administration TLS and the Prometheus exporter listener take effect after a restart.
- Ports below 1024 need the appropriate OS privileges/capability; use the installed service model rather than running the whole application as root.

## Linux DEB/RPM: read-only access to external paths

Linux packages and the maintained manual service template use `ProtectHome=read-only` rather than
`ProtectHome=true`. This makes document roots under `/home`, `/var/www` and
`/srv` readable if the service account has **ordinary Unix group or ACL
permissions**. `ProtectSystem=strict` remains enabled: the service cannot
modify these files merely because a group or ACL permits it. No systemd
drop-in or extra `ReadOnlyPaths=` entry is needed to **read** site content or
an external certificate. This also applies when paths are stored in the panel.

The panel generates Linux permission commands from the actual
paths you enter: below the two external certificate/key fields, and directly
below a Web Server's document root. The commands target the standard
`rustproxy` account and resolve symlink targets when run. Review them and run
them as an administrator on the server; the panel never executes them.
Install your distribution's `acl` package for `setfacl`. If you use a different
service identity, set **Service user** under **Options and help** to that account before
copying. This field changes only the commands, not the process identity.
No command can replace
the certificate trusted-owner checks or bypass systemd/SELinux/AppArmor
restrictions.

The service runs as the unprivileged `rustproxy` user. To use a dedicated web
group, give that group directory traversal and file read permissions on the
site, then add RustProxy to it:

```bash
sudo usermod -aG web-readers rustproxy   # use an existing narrow site group
sudo systemctl restart rustproxy       # renew the service process's group list
```

Alternatively, to expose only `/home/alice/public_html` (install `acl` to get
`setfacl`), grant traversal of the private home and read/traversal of the site:

```bash
sudo setfacl -m u:rustproxy:--x /home/alice
sudo setfacl -R -m u:rustproxy:r-X /home/alice/public_html
sudo -u rustproxy test -r /home/alice/public_html/index.html && echo readable
sudo systemctl restart rustproxy
```

Use appropriate **default ACLs** or group ownership on directories where the
deployment process creates new files. Never expose the entire home directory
or use world-writable permissions to work around access errors. The
`sudo -u` check tests Unix permissions on the host, not the effective systemd
mount namespace.

External PEM files have **additional application security checks**. The
certificate/key and every real ancestor directory must be owned by root or
the RustProxy service user, and ancestors cannot be group/world-writable;
private keys cannot be world-readable. For Certbot files at
`/etc/letsencrypt/live/example.com`, for example:

```bash
sudo setfacl -m u:rustproxy:--x /etc/letsencrypt /etc/letsencrypt/live \
  /etc/letsencrypt/live/example.com /etc/letsencrypt/archive \
  /etc/letsencrypt/archive/example.com
sudo setfacl -m u:rustproxy:r-- "$(readlink -f /etc/letsencrypt/live/example.com/fullchain.pem)"
sudo setfacl -m u:rustproxy:r-- "$(readlink -f /etc/letsencrypt/live/example.com/privkey.pem)"
sudo systemctl reload rustproxy
```

Apply the file ACL again when a renewal replaces the symlink's target, then
reload. Arbitrary user-owned parent directories (for example `/home/alice`)
are suitable for static websites but **not** for external keys under the
current trusted-path validation. Use root-owned certificate storage instead.
Keep all key access narrow and read-only.

After granting certificate read access, return to the form and use
**Read names from certificate**. The editor reads the public certificate's
DNS SAN entries into the legacy SNI field; this does not read the private key
or save the certificate. Manual name edits are preserved by background reads.
See [Certificates](CERTIFICATES.md#permission-commands-and-automatic-sni-names).

An absolute COLD cache directory outside `/var/lib/rustproxy` (Settings / Cache / COLD) also needs its own `ReadWritePaths=` drop-in and ownership by the service account; see [Cache](CACHE.md#cold-directory-on-another-disk-since-0510) and [deploy/README](../deploy/README.md#cold-cache-on-another-disk).

To diagnose unresolved errors, run `systemctl cat rustproxy` and
`systemctl show rustproxy -p ProtectHome -p ProtectSystem -p User -p Group`,
check parent permissions with `namei -l /path/to/file`, and examine
`journalctl -u rustproxy`. A legacy whole-unit file in
`/etc/systemd/system/rustproxy.service` takes precedence over the packaged
unit and is **not** automatically removed by an upgrade. On SELinux/AppArmor
hosts, additional mandatory access-control policy may be required; POSIX ACLs
cannot bypass it. See [Web Server](WEB_SERVER.md) and
[Certificates](CERTIFICATES.md).

**Write access is intentionally different.** An app that needs to upload or
modify files under an arbitrary document root needs a separately planned
writable location/policy; group membership alone does not bypass the read-only
systemd mount. Keep mutable data isolated from served files.

## Optional systemd JSON configuration

This is **optional**. Without `--config`, RustProxy keeps its active configuration in `/var/lib/rustproxy/config.sqlite3` (SQLite). With `--config`, panel/API saves and history restores write `/etc/rustproxy/config.json` atomically; SQLite still contains history, administrator state and audit entries. In **Settings / Manual config** you can see which mode and path are active.

1. First export your existing, validated **full configuration** (do not start with `{}` on an established host). On the running instance with administration reachable at `127.0.0.1:9090`, use a privileged shell with `set -o pipefail`:

   ```bash
   sudo install -d -o root -g root -m 0700 /etc/rustproxy
   sudo install -o root -g root -m 0600 /dev/null /etc/rustproxy/config.json
   sudo -u rustproxy /usr/bin/rust-proxy --data-dir /var/lib/rustproxy \
     --admin-listen 127.0.0.1:9090 config get | sudo tee /etc/rustproxy/config.json >/dev/null
   ```

   If the installed binary is at `/opt/rustproxy/current/rust-proxy`, use that path in **both** commands and the override. The export requires an existing initialized administrator. You may instead use **Settings / Manual config / Export JSON**, then install that file securely with `sudo install -o root -g root -m 0600 exported.json /etc/rustproxy/config.json`.

2. Keep the directory and initial file owned by `root`, allow only the RustProxy service identity through **named POSIX ACLs** (install the `acl` package first, e.g. `sudo apt-get install acl` on Debian, to obtain `setfacl`/`getfacl`). The directory needs `rwx` for atomic create/rename; the original JSON needs `rw` for startup and backup tools. `root` retains ownership until the first atomic panel save, after which the new `0600` file is normally owned by `rustproxy`:

   ```bash
   sudo chown root:root /etc/rustproxy /etc/rustproxy/config.json
   sudo chmod 0700 /etc/rustproxy
   sudo chmod 0600 /etc/rustproxy/config.json
   sudo setfacl -m u:rustproxy:rwx /etc/rustproxy
   sudo setfacl -m u:rustproxy:rw- /etc/rustproxy/config.json
   sudo getfacl /etc/rustproxy /etc/rustproxy/config.json
   sudo -u rustproxy test -r /etc/rustproxy/config.json
   sudo -u rustproxy test -w /etc/rustproxy
   ```

   Never make `/etc/rustproxy` world-writable. RustProxy checks that `--config` is an existing absolute **regular non-symlink** file. The parent directory must be on a filesystem that supports atomic rename. Restoring a file as root may require reapplying its named ACL; atomic saves generate a new owner-only `0600` file.

3. Edit the systemd drop-in with `sudo systemctl edit rustproxy` and add the following example (the binary path must match your installation):

   ```ini
   [Service]
   ExecStart=
   ExecStart=/usr/bin/rust-proxy --data-dir /var/lib/rustproxy --admin-listen 0.0.0.0:9090 serve --proxy-listen 0.0.0.0:80 --tls-listen 0.0.0.0:443 --allow-remote-admin --config /etc/rustproxy/config.json
   ReadWritePaths=/etc/rustproxy
   ```

   `ReadWritePaths=` is needed when the unit has `ProtectSystem=strict`; it does **not** grant Unix file permissions, hence the ACLs above. An existing `ExecReload` can remain; it reloads through the local control API. Keep the existing unit's sandboxing, state/log writable paths, network capabilities and runtime user. Do not expose the example's `0.0.0.0:9090` admin listener over plaintext on an untrusted network: enable administration HTTPS and strict network controls first, or use the safer `127.0.0.1:9090` binding without `--allow-remote-admin`.

4. Verify and restart during a maintenance window:

   ```bash
   sudo systemctl daemon-reload
   sudo systemctl cat rustproxy
   sudo systemd-analyze verify rustproxy.service
   sudo systemctl restart rustproxy
   sudo systemctl status rustproxy
   sudo journalctl -u rustproxy -n 60 --no-pager
   ```

   Confirm in **Settings / Manual config** that the source is **JSON file** and the path is `/etc/rustproxy/config.json`. Save a harmless edit and confirm that the file is rewritten and readable by `rustproxy`; check that a revision appears in SQLite. To import a deliberate external file edit without restarting, run `sudo systemctl reload rustproxy` (if the unit has `ExecReload`) or `rust-proxy --data-dir /var/lib/rustproxy --admin-listen 127.0.0.1:9090 config reload`. The file is not watched automatically. An incompatible external edit must fail validation rather than silently overwrite the live configuration.

To run without the panel at all, configured only from that file, see [Headless mode](HEADLESS.md).

For the alternate environment-variable method, set `RUST_PROXY_CONFIG=/etc/rustproxy/config.json` in the service's protected EnvironmentFile. Do not set **both** unrelated config paths. See [Configuration](CONFIGURATION.md) and the [deployment example](../deploy/README.md).

## Docker / OCI container

The included `Dockerfile` compiles RustProxy in a Rust build image and runs it on Debian as the unprivileged `rustproxy` account (UID 10001). The image contains Python, Certbot and DNS plugins for certificate automation. The main container does **not** need the Docker socket.

```bash
docker build -t rustproxy:latest .
docker volume create rustproxy-data
docker run -d --name rustproxy \
  -p 8080:8080 \
  -v rustproxy-data:/var/lib/rustproxy \
  rustproxy:latest
docker exec rustproxy rust-proxy admin setup-token
```

Inside the image the HTTP frontend binds `0.0.0.0:8080` and administration binds `127.0.0.1:9090`, so publishing port 9090 alone does not expose the panel. (Images before 0.56.2 listened on all addresses over plain HTTP.) For remote administration, enable administration HTTPS with a certificate and an explicit non-loopback listener first, and restrict access with firewall rules.

- Mount `/var/lib/rustproxy` persistently: it holds SQLite, private keys, certificate profiles and the optional COLD cache.
- To keep COLD on another disk, mount it as a separate volume (for example `-v /mnt/disk2/rustproxy-cold:/cold`), make it writable for the image user and set the COLD path to `/cold/rustproxy` in the panel; see [Cache](CACHE.md#cold-directory-on-another-disk-since-0510).
- Publish the HTTP/HTTPS TCP ports you use, and the matching **UDP** port when HTTP/3 is enabled.
- The image runs without root; map low host ports with port forwarding or deliberate capabilities.
- To discover containers on other hosts, install the separate [Docker agent](DOCKER_DISCOVERY.md).
- Upgrade by building a new image, keeping the volume and taking an encrypted backup first.

## Managed update

Test the new build first. Then execute:

```bash
bash update.sh --plan --binary target/release/rust-proxy
sudo bash update.sh --binary target/release/rust-proxy
```

Managed updates preserve the saved configuration, create a private backup, switch releases and attempt rollback on failed startup/health checks. **They interrupt traffic and are not a substitute for a separate off-host backup.** Keep your backup password and test a restore on a separate installation. Source-tree/unmanaged migrations require the dedicated stopped upgrade path: see [Migration](MIGRATION.md).

### Update from source in one step

```bash
sudo bash safe-update.sh --check   # state, free space and what would be deleted; changes nothing
sudo bash safe-update.sh           # git pull, PGO build, update
```

The script runs in the source tree of a managed installation and stops before it changes the service if something is wrong:

1. It checks that the stored configuration database is complete.
2. It runs `git pull --ff-only` (`--no-pull` skips this). Local changes to tracked files stop the script.
3. It deletes only what can be recreated: `target/pgo`, `target/debug` and copies of the cache in old backups. Then it checks the free space: about 4 GB for the build, plus twice the size of the data without cache for a backup and a rollback.
4. It builds while the service keeps running. `--no-pgo` makes an ordinary release build, `--features mimalloc` selects features.
5. It runs `update.sh`. Options after `--` are passed on, for example `-- --skip-geoip`.

**Do not delete `/opt/rustproxy/backups` before an update.** After a failed update it can hold the only complete copy of the configuration, accounts and private keys. `update.sh` keeps the three newest backups by itself. Backups do not contain the COLD cache, so after a rollback the cache starts empty.

## ACME prerequisites

The managed certificate service can create a private Python/Certbot environment in the data directory; a usable system Certbot may be used as fallback. DNS-01 providers need credentials and appropriate permissions. HTTP-01 needs incoming public TCP `80`. On systems without an available Python/Certbot runtime, PEM import and external certificate references can still be used. See [Certificates](CERTIFICATES.md).

**FreeBSD:** install RustProxy together with Certbot: `pkg install rustproxy security/py-certbot`. Certbot is not a dependency of the package, because `pkg` would need its exact name, which contains the Python version. For DNS-01 add the plugin package of your DNS provider. If you install Certbot later, restart RustProxy. The commands are also shown after installation and by `pkg info -D rustproxy`. Details: [Certbot on FreeBSD](CERTIFICATES.md#certbot-on-freebsd).

## After installation

Verify `systemctl status rustproxy` and `journalctl -u rustproxy` (managed systemd), the panel login, frontend certificates, first Vhost, real backend response, access policies, optional QUIC, current logs and a full backup/restore test. For error diagnosis, consult [Troubleshooting](TROUBLESHOOTING.md).
