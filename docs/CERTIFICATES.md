# Certificates, ACME providers and renewal

Certificates are managed under **Certificates**. You can import a PEM pair, reference accessible external certificate files or request a managed ACME certificate. Issuing a certificate does **not** automatically assign it to a Vhost; choose the certificate in the intended frontend/Vhost afterwards.

On Linux, the updated DEB/RPM service allows **read-only** access to
external certificate paths according to the `rustproxy` user's Unix group/
ACL permissions, including paths inside `/home`. A separate safety rule still
requires the actual PEM files and real parent directories to be owned by root
or `rustproxy`; user-owned `/home/alice` is therefore unsuitable as a PEM
ancestor even though it can host a Web Server document root. See
[Installation: external paths](INSTALL.md#linux-debrpm-read-only-access-to-external-paths)
for scoped ACLs and Certbot renewal handling.

**Headless mode (no panel):** since 0.40.0 certificate files and whole directories (Certbot `live/`, acme.sh, flat `name.crt`+`name.key`) can be given in the `"headless"` section of the JSON file or with `--tls-cert-file`/`--tls-cert-dir`, and DV certificates can be issued and renewed automatically (`headless.acme` / `--acme-domains`, or `auto` for every vhost host; HTTP-01 or DNS-01 through the same Certbot worker and providers as the panel). Host names are taken from the certificate SAN. See [Headless mode: HTTPS](HEADLESS.md#https-certificate-files-and-automatic-certificates).

### Certificate file permission command preview
The permissions explanation now appears next to generated read/traversal ACL commands, rather than alongside the path inputs. The **Copy commands** action is offered only after a valid path selection produces a command preview. These commands grant read access to the certificate/private key and traversal of parent directories; they do not grant write permission.

**Live renewal view:** while Certificates is open, the panel polls ACME state and certificate metadata. A completed renewal or key-algorithm replacement updates expiry, active key algorithm, renewal status and the current configuration revision without a browser reload. The renewal enable/disable control checks the latest revision before saving, so a recently renewed certificate is not replaced by stale file paths. No extra TLS configuration save is necessary after renewal.

## Supported certificate methods

| Mode | Requirements |
|---|---|
| **HTTP-01 (Let's Encrypt)** | DNS for every name and a public TCP port **80** reaching a plaintext RustProxy listener; HTTP challenge endpoint is handled by RustProxy. |
| **Cloudflare DNS-01** | A zone-limited `Zone:DNS:Edit` API token and functioning Certbot Cloudflare plugin. |
| **OVH DNS-01** | Correct regional API endpoint plus application key/secret and consumer key scoped to the DNS zone. |
| **RFC2136 DNS-01** | DNS server, TSIG name/secret/algorithm and an update policy restricted to the requested records. |
| **PEM import** | A matching certificate chain and private key, validated before activation. |
| **Existing local files** | Trusted absolute certificate/key paths accessible to the RustProxy service account. Suitable for a separately managed Certbot lineage. |

HTTP-01 cannot create wildcard certificates; use DNS-01. A staging certificate is for testing and is not generally trusted by browsers. Production issuance requires explicit confirmation of the production operation and provider terms.

## First issuance and assignment

1. Open **Certificates / Add certificate** and choose the provider/import method.
2. Enter DNS names and the required contact/provider information. In **Generate (ACME)** and **Import PEM**, the certificate ID is suggested live from the first DNS name (wildcard prefix removed), with a numeric suffix if that ID already exists. The **Change** button next to the ID lets you set it manually. A custom ID stays unchanged when the DNS name changes. Existing-file registration uses the same automatic ID control.
3. For ACME issuance, select the **Certificate key algorithm**: **ECDSA P-256** (default, modern compatibility), **ECDSA P-384** (stronger curve, some older clients incompatible) or **RSA 2048 (SHA-256)** for older clients that need an RSA certificate. "SHA-256" refers to the signing hash; RSA uses a **2048-bit** private key, never a 256-bit one. Certbot receives `--key-type rsa --rsa-key-size 2048` for RSA, or the appropriate ECDSA curve. This is separate from the DNS-01 RFC 2136 *TSIG algorithm*. The **ACME contact email** is on its own full-width row below Certificate ID. For HTTP-01, confirm public DNS and HTTP port 80 reach RustProxy even when a separate public HTTPS port is active. For DNS-01, validate authoritative DNS provider and propagation permissions.
4. Run staging first when testing new credentials/DNS, then confirm production issuance deliberately.
5. Wait for the job result; inspect errors under Certificates and the service logs.
6. Assign the issued/imported certificate to the intended Vhost/listener and verify a real TLS handshake with the public hostname.

Expand a certificate in the Certificates inventory and use **Assign Vhosts** to check/uncheck multiple Vhosts before applying one revisioned Vhost-section save. This updates Vhost certificate mappings, not the PEM files themselves. Verify frontend listener and certificate hostname coverage separately.

The expanded certificate's **Where it is used** lists Vhosts, redirects, 404 hosts, Docker vhosts and the Docker agents that allow the certificate, with hostname coverage and an **Open** link to each editor. Its top edge is aligned with the adjacent **Certificate details** section. Docker vhosts are shown read-only: they take their certificate from the agent's allowed list (**Settings / Docker agents**), so change that list rather than assigning from the certificate. A Docker vhost whose agent uses *Automatic* (or whose selected certificates do not cover its names) is listed under the certificate SNI serves for its hostnames and marked **SNI auto**. The **Assigned** / **Unassigned** filters and the Assignments tile count Docker vhosts too. A certificate ID can be changed in **Edit** while nothing references it; when a Vhost, redirect, 404 host, Docker agent or the default certificate uses it, the ID is locked and the referencing items are listed.

The reserved HTTP-01 challenge path is available only during eligible issuance/renewal work. It is not a generic public file server and does not bypass authentication for unrelated URLs.

## Managed ACME runtime

RustProxy prefers a **private Certbot/Python environment** under the application data directory (typically `/var/lib/rustproxy/acme-python`), with support for the Cloudflare, OVH and RFC2136 plugins. A working system Certbot may be used as fallback; systems without a usable runtime can still import or reference PEM files. The application does not run system-wide `sudo` to install plugins or modify distribution-owned Python packages.

### Updating the managed Certbot

RustProxy does not prescribe a Certbot version: when the managed environment is created, pip installs the newest release that supports the local Python. Later starts keep the environment as it is. To update Certbot, stop the service, move the environment away and start it again; the environment is created anew, which needs access to PyPI. Certificates, ACME accounts and renewal profiles are stored elsewhere and are not affected.

```sh
systemctl stop rustproxy
mv /var/lib/rustproxy/acme-python /var/lib/rustproxy/acme-python.old
systemctl start rustproxy     # delete acme-python.old once the panel shows the new version
```

### Certbot on FreeBSD

On FreeBSD RustProxy uses the packaged Certbot and does not build its own environment, because PyPI has no FreeBSD wheels for some of Certbot's dependencies. Install it together with RustProxy, by origin, which selects the current Python version (without Certbot everything except ACME works):

```sh
pkg install rustproxy security/py-certbot        # HTTP-01
pkg install security/py-certbot-dns-cloudflare   # DNS-01: the plugin of your provider only
pkg install security/py-certbot-dns-ovh
pkg install security/py-certbot-dns-rfc2136
```

The Certbot version is the one in the FreeBSD packages and is updated with `pkg upgrade`. If Certbot was missing when RustProxy started, run `service rustproxy restart` after installing it, because the panel keeps ACME disabled until then; a plugin installed later works without a restart. A managed environment is built only if no system Certbot exists and `rustc` is in the service's `PATH`. The same applies to OPNsense, where certificates can also come from its ACME client plugin (see the [integration](../integrations/opnsense-acme/README.md)).

Provider tokens and TSIG secrets are security credentials: use least privilege, protect files and the data directory, rotate compromised values and restrict backups. ACME DNS credentials may be stored in private provider/Certbot files; do not assume they are stored in the same way as RustProxy administration Secret Store records.

## Automatic renewal

Managed certificates have configurable automatic renewal. RustProxy runs the scheduler while the service is active; this is **not** a separate cron service. Certificate status and next checks are visible in Certificates. The scheduler uses spaced checks and retry/backoff on failure, without automatically forcing a CA reissue on every check.

### Checking now or forcing a renewal

Each managed certificate in **Certificates / Automatic renewal** shows its **current certificate-key algorithm** and these actions:

- **Check now**: runs `certbot renew` for that profile; Certbot decides whether the certificate is due (result `acme.not_due` otherwise). The selected ECDSA curve or RSA 2048 size is passed to Certbot and the issued key algorithm is verified before activation.
- **Force renewal now** (since 0.40.1): runs `certbot renew --force-renewal --new-key`, requesting a new certificate and **new private key with the existing algorithm** even if not due. Use after a key compromise or revocation or when replacing the certificate immediately is necessary. A confirmation warns about CA rate limits. The existing certificate stays active until the replacement validates and deploys; the audit log records `acme.renew_forced`.
- **Validate renewal (dry run)**: tests the challenge against the staging CA and deploys nothing.
- **Change algorithm and reissue**: expand this section below the renewal actions for each managed certificate (closed by default; stays expanded while the live status refreshes), including certificates created before version 0.47.0. Select a **different** ECDSA P-256, ECDSA P-384 or RSA 2048 algorithm and confirm: RustProxy reuses the saved ACME profile and DNS/HTTP validation setup, forces issuance with a **new private key**, checks the new certificate's real key algorithm and RSA key size, then stores the new choice and activates it. No DNS tokens need to be re-entered. The old certificate remains active on failure; a successful migration persists the algorithm for future scheduled and manual renewals. This action is not available for externally managed PEM files. A reissue counts against CA rate limits.

To reissue an existing certificate with the **same algorithm** and a new key, use **Force renewal now**; select P-256/P-384/RSA 2048 in **Change algorithm and reissue** only when switching algorithms. Legacy ACME certificates with no saved algorithm retain their original Certbot lineage settings for ordinary renewal. Do not edit the selected algorithm on the certificate record alone: the replacement certificate and matching private key must first be obtained and verified.

The same is available through the API and the local CLI:

```bash
# API (authenticated administrator session, with Origin/CSRF requirements)
curl -X POST https://admin.example.com/api/acme/renew -H 'content-type: application/json' \
  -d '{"certificate_id":"site","force":true}'
# change P-256 to P-384: force is required; dry_run must be false
curl -X POST https://admin.example.com/api/acme/renew -H 'content-type: application/json' \
  -d '{"certificate_id":"site","force":true,"certificate_key_type":"ecdsa_p384"}'
# switch from ECDSA to RSA 2048 (SHA-256-compatible certificate):
curl -X POST https://admin.example.com/api/acme/renew -H 'content-type: application/json' \
  -d '{"certificate_id":"site","force":true,"certificate_key_type":"rsa_2048"}'
# local CLI on the server (uses the administration listener)
sudo rust-proxy --data-dir /var/lib/rustproxy tls renew --id site --force
```

`force` cannot be combined with `dry_run`. `certificate_key_type` is optional on renewal and may be supplied only together with `force=true` to **change** the installed algorithm; allowed values are `ecdsa_p256`, `ecdsa_p384` and `rsa_2048`. Supplying the current algorithm as a change is rejected (use `force` without a key type for that). Each newly imported ACME certificate stores its key type. After a successful migration the choice is stored per certificate and both normal and forced renewals pass that key type explicitly. Legacy certificates with no setting retain the existing Certbot lineage policy until the operator changes it. The current certificate stays active if Certbot fails or the new pair has the wrong algorithm. Renewal is asynchronous; status and results appear in the panel. This administrator route does **not** accept restricted certificate-only API tokens. Headless mode has its own command, see [Headless: forcing a new certificate](HEADLESS.md#forcing-a-new-certificate-tls-renew---force).

After successful renewal, RustProxy validates the new pair and publishes it to new TLS handshakes without interrupting existing connections. Invalid/rejected material should leave the previous active pair in place. Keep room for archived ACME generations and monitor expiry; this is not an independent external expiry-alert service. **Do not run an overlapping system Certbot timer** against the RustProxy-managed ACME profiles.

## Externally managed Certbot / PEM files

When another service owns the certificate, add a manual certificate with the actual certificate and key paths, for example:

```text
/etc/letsencrypt/live/example.com/fullchain.pem
/etc/letsencrypt/live/example.com/privkey.pem
```

### One vhost, several certificates (SNI selection)

**Settings / TLS policy / Change default certificate** opens the **Certificates / Installed** tab and expands the currently selected default certificate, if any. Select a trusted certificate whose DNS SAN includes the public hostname. In **Certificates**, expand its card, select **Edit**, enable **Default certificate** and save. This changes the TLS fallback for connections without a matching SNI name; it does not override an explicit Vhost certificate or an SNI-matched certificate. With no named default, RustProxy uses the built-in self-signed certificate for `localhost` / `demo.localhost`, which necessarily causes an SSL Labs **M** mismatch when scanned using a different public domain (and is untrusted). Choosing a matching trusted certificate for that public hostname, or assigning it to the correct Vhost/SNI mapping, is required; changing TLS ciphers or the HSTS setting cannot fix a SAN mismatch.

A vhost normally uses one certificate for all of its names. When a single vhost serves domains that have **different** certificates (for example several `autodiscover.<domain>` names, each with its own certificate), leave the vhost certificate on **Global SNI / default certificate**. RustProxy then picks the certificate for every TLS connection by the requested server name (SNI) from the stored certificates whose **SNI names** include it. Wildcard names match one label (`*.example.com` matches `a.example.com`, not `a.b.example.com`). When no SNI name matches, RustProxy also checks the names each stored certificate really covers (its DNS SAN entries), preferring the certificate with the fewest names, before it falls back to the default certificate; so `app.apps.example.com` gets a `*.apps.example.com` certificate even when only `*.example.com` is listed in SNI names.

1. Open **Certificates**, edit the certificate and open **Existing files / advanced**.
2. Check **SNI names**: it is filled automatically from the certificate's SAN entries and can be edited.
3. Repeat for each certificate and keep the vhost on **Global SNI / default certificate**.

While you add host names to a new vhost, the editor selects a stored certificate automatically when one certificate covers every name. When no single certificate does but each name is covered by some stored certificate, it tells you to keep Global SNI. Selecting a certificate explicitly in the vhost overrides the SNI names for that vhost's hosts; if it does not cover them, saving asks whether to force it.


### Permission commands and automatic SNI names

Select **External files (absolute paths)** and enter both paths. A permission-command block is generated **below the certificate and private-key fields** and changes as the paths change. It uses the supplied paths, resolves symlink targets on the server when run, removes group/other write permission on the resolved PEM files and other-user read permission on the private key, then grants traversal of the relevant parent directories and read access to the files for `rustproxy`. Install the Linux `acl` tools if needed and review/run the commands as an administrator on that server. The panel generates commands; it does not execute them or change filesystem ownership.

The paths must be absolute, without `.`/`..` components or control characters, and resolve to existing regular files when the commands run. For a custom deployment, change **Service user** under **Options and help** before copying the commands; the default is `rustproxy`. This field only changes the generated instructions, not RustProxy's process identity or saved configuration.

The existing trusted-path rules still apply: real PEM files and ancestors must be owned by root or the RustProxy service user, ancestors must not be group/world-writable, and a private key must not be world-readable or group/world-writable. ACLs alone do not make an untrusted path acceptable. Container mounts and mandatory access-control rules need matching deployment settings; see [Installation](INSTALL.md#linux-debrpm-read-only-access-to-external-paths).

After a public certificate becomes readable, the editor automatically fills **SNI names** from its DNS Subject Alternative Name (SAN) entries. Wildcard SANs are retained; filenames and a certificate's Common Name are not used to invent DNS names. Inspection applies to managed certificate filenames and external paths, reads only the public PEM, and does not activate or save the certificate. The certificate/key pair is still validated when applied.

Automatic reads preserve manually edited names, intentional clearing and existing saved mappings. Results from an earlier path or form are ignored. Use **Read names from certificate** to retry after fixing filesystem permissions or to deliberately replace the current field with the certificate's names. Prefer explicit certificate assignment in the intended Vhost; auto-filled legacy SNI names do not create Vhosts or replace their assignments.

Keep the original Certbot renewal system and use the RustProxy certificate reload/deploy API or local CLI after rotation. RustProxy resolves relevant symlinks again during reload. The service account must have directory traverse and narrow read permissions to the **current** key file; `ReadOnlyPaths` alone does not grant filesystem permission. Renewal hooks may need to reapply ACLs to replaced target files.

The panel itself can use an external certificate, too. Its listener keeps the certificate loaded at startup, so a renewed file needs a service restart to appear in the panel. `systemctl reload rustproxy` and the other local commands work in both cases (since 0.54.2): at startup the service writes the fingerprint of the certificate it serves to `<data-dir>/admin-tls.sha256`, and the commands accept that certificate and those in `<data-dir>/certs`.

### Restricted certificate API

Create an appropriately scoped credential in **Settings / Certificate API**. Its allowed certificate IDs and action permissions control **reload** or **deploy**; it is not a general administration token. A caller supplies both a Bearer credential and its configured `X-RustProxy-Certificate-Key` ID. Use HTTPS outside local/trusted transport and never store the clear token in the repository. See [Administration API](API.md#restricted-certificate-api-credentials).

The tab lists the existing keys first: permission badge (*reload only* or *deploy + reload*), the allowed certificates as chips (a dashed chip is an ID that is not stored yet), creation and last-use time, and the actions **Edit**, **Regenerate token** and **Revoke token**.

- **New key** opens the editor: Key ID, comment, the permission as two choices, **Reload only** for Certbot/acme.sh hooks that write the PEM files themselves, **Deploy and reload** for automation that uploads certificate and key (for example the [OPNsense ACME client integration](../integrations/opnsense-acme/README.md)), and **Allowed certificates**, chosen in the same searchable picker as elsewhere in the panel (it shows the host names of every stored certificate).
- For deploy keys, type a new ID in the picker and press Enter: the first deploy creates that certificate. Certificates managed by RustProxy ACME are marked *reload only*; a deploy to them is refused (409).
- A custom token is optional (*Custom token*); otherwise a strong token is generated. The token appears once in a highlighted box with **Copy**. **Edit** never changes the token.
- `*` (all certificates) can no longer be saved. Keys migrated from versions before 0.28.2 may still carry `*`; they keep working, are marked in the list, and the editor asks for explicit certificates when the key is edited. Saving an empty list, more than 32 IDs, `*` or an ID with characters other than letters, digits, `-` and `_` is rejected with *Certificate API keys need 1-32 explicit certificate IDs*.
- The collapsible *Usage example (curl)* shows the reload and deploy calls for the key being edited.

## Problems to check

- **HTTP-01 validation fails:** public TCP 80, all A/AAAA DNS answers, Host forwarding and challenge path handling through any CDN/router.
- **DNS-01 fails:** authoritative DNS provider, correct zone, TSIG/API scope and propagation interval.
- **Certificate available but wrong site certificate displayed:** Vhost assignment, listener binding, hostname and restart/reload state.
- **Renewal stops:** Certbot runtime, private profile files, DNS secrets, clock skew, permissions and CA limits.
- **External file reload fails:** rotated symlink targets, certificate/key match, SAN coverage and read permissions.
- **Local commands refuse the administration certificate:** restart the service once so that it writes `<data-dir>/admin-tls.sha256`, and pass the same `--data-dir` as the service.
- **SNI field does not auto-fill:** check the read status below the paths, grant access to the public certificate, then use **Read names from certificate**. A manually edited/cleared field is intentionally preserved until this explicit action; a certificate without DNS SAN entries supplies no names.

Keep a private encrypted application backup and a separate copy of any external certificate/key material. See [Backup and recovery](BACKUP.md) and [Security](SECURITY.md).

## Generate form confirmations

In **Certificates / Generate**, **Sign SOA discovery query** (RFC 2136), **I accept the Let's Encrypt subscriber agreement**, and **I confirm production issuance** use the same on/off switch presentation as other settings when **Settings / Appearance / Show on/off settings as switches** is enabled. The agreement and production confirmations remain required for applicable submissions; changing their appearance does not auto-confirm anything.
