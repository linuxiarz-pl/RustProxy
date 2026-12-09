#!/usr/bin/env python3
"""Upload captured RustProxy screenshots to Oracle Cloud Infrastructure (OCI) Object Storage.

Supports three credential modes configured via `.env.oci`, `.env.os`, `.env`, or process env:
1. Pre-Authenticated Request URL (`OCI_PAR_URL`)
2. OCI API Signing Key (`OCI_TENANCY_OCID`, `OCI_USER_OCID`, `OCI_FINGERPRINT`, `OCI_KEY_FILE` / `OCI_KEY_CONTENT`)
3. OCI S3-compatible Customer Secret Key (`OCI_S3_ACCESS_KEY_ID`, `OCI_S3_SECRET_ACCESS_KEY`)

Uses only the Python standard library (plus `cryptography` if installed, or `openssl` CLI).
"""
from __future__ import annotations

import base64
from concurrent.futures import ThreadPoolExecutor, as_completed
from dataclasses import dataclass
import datetime as dt
from email.utils import formatdate
import hashlib
import hmac
import json
import os
from pathlib import Path
import re
import subprocess
import sys
import tempfile
from urllib.error import HTTPError
from urllib.parse import quote, urlparse
from urllib.request import Request, urlopen

PAR_RE = re.compile(r'^/p/[^/]+/n/(?P<namespace>[^/]+)/b/(?P<bucket>[^/]+)/o(?:/(?P<prefix>.*))?$')
BUCKET_OCID_REGION_RE = re.compile(r'^ocid1\.bucket\.[^.]+\.(?P<region>[^.]+)\.')
ENV_FILES = ('.env.oci', '.env.os', '.env')


def parse_env_file(path: Path) -> dict[str, str]:
    """Parse KEY=VALUE pairs from a dotenv-style file without executing shell code."""
    values: dict[str, str] = {}
    for raw in path.read_text('utf-8').splitlines():
        line = raw.strip()
        if not line or line.startswith('#'):
            continue
        if line.startswith('export '):
            line = line[7:].strip()
        if '=' not in line:
            continue
        key, val = line.split('=', 1)
        key = key.strip()
        val = val.strip()
        if len(val) >= 2 and val[0] in ('"', "'"):
            quote_char = val[0]
            end_idx = val.find(quote_char, 1)
            if end_idx != -1:
                val = val[1:end_idx]
        elif ' #' in val:
            val = val.split(' #', 1)[0].rstrip()
        if key:
            values[key] = val
    return values


def load_oci_env(root: Path, env_path: Path | None = None) -> dict[str, str]:
    """Load OCI settings from `.env.oci` / `.env.os` / `.env` and process environment."""
    merged: dict[str, str] = {}
    candidates = [env_path] if env_path else [root / name for name in ENV_FILES]
    for candidate in reversed(candidates):
        if candidate and candidate.is_file():
            merged.update(parse_env_file(candidate))
    for key, val in os.environ.items():
        if key.startswith('OCI_') or key in ('AWS_ACCESS_KEY_ID', 'AWS_SECRET_ACCESS_KEY'):
            merged[key] = val
    return merged


def normalize_prefix(prefix: str) -> str:
    """Return a clean object-key prefix ending with `/` (or empty string)."""
    cleaned = prefix.strip().lstrip('/')
    if not cleaned:
        return ''
    return cleaned if cleaned.endswith('/') else f'{cleaned}/'


def infer_region(env: dict[str, str]) -> str:
    """Resolve OCI region from OCI_REGION, OCI_PAR_URL, or OCI_BUCKET_OCID."""
    if env.get('OCI_REGION', '').strip():
        return env['OCI_REGION'].strip()
    par = env.get('OCI_PAR_URL', '').strip()
    if par:
        host = urlparse(par).hostname or ''
        match = re.match(r'^objectstorage\.([^.]+)\.oraclecloud\.com$', host)
        if match:
            return match.group(1)
    ocid = env.get('OCI_BUCKET_OCID', '').strip()
    match = BUCKET_OCID_REGION_RE.match(ocid)
    if match:
        return match.group('region')
    return ''


@dataclass(frozen=True)
class OciConfig:
    mode: str  # 'par' | 'api_key' | 's3'
    region: str
    namespace: str
    bucket: str
    prefix: str
    public_base_url: str
    par_url: str = ''
    tenancy_ocid: str = ''
    compartment_ocid: str = ''
    bucket_ocid: str = ''
    user_ocid: str = ''
    fingerprint: str = ''
    key_file: str = ''
    key_content: str = ''
    key_passphrase: str = ''
    s3_access_key: str = ''
    s3_secret_key: str = ''


def has_oci_credentials(env: dict[str, str]) -> bool:
    """Return True if any complete OCI authentication method is configured."""
    if env.get('OCI_PAR_URL', '').strip():
        return True
    if (env.get('OCI_S3_ACCESS_KEY_ID', '').strip() or env.get('AWS_ACCESS_KEY_ID', '').strip()) and (
        env.get('OCI_S3_SECRET_ACCESS_KEY', '').strip() or env.get('AWS_SECRET_ACCESS_KEY', '').strip()
    ):
        return True
    if env.get('OCI_USER_OCID', '').strip() and env.get('OCI_FINGERPRINT', '').strip() and (
        env.get('OCI_KEY_FILE', '').strip() or env.get('OCI_KEY_CONTENT', '').strip()
    ):
        return True
    return False


def _sign_rsa_sha256(signing_string: bytes, *, key_file: str, key_content: str, passphrase: str) -> bytes:
    """Sign bytes with RSA-SHA256 using `cryptography` when available, or `openssl` CLI."""
    pem_bytes = key_content.replace('\\n', '\n').encode('utf-8') if key_content else Path(key_file).expanduser().read_bytes()
    pass_bytes = passphrase.encode('utf-8') if passphrase else None
    try:
        from cryptography.hazmat.primitives import hashes, serialization
        from cryptography.hazmat.primitives.asymmetric import padding

        private_key = serialization.load_pem_private_key(pem_bytes, password=pass_bytes)
        return private_key.sign(signing_string, padding.PKCS1v15(), hashes.SHA256())
    except ImportError:
        temp_key = None
        try:
            if key_content or not key_file:
                with tempfile.NamedTemporaryFile('wb', delete=False) as handle:
                    handle.write(pem_bytes)
                    temp_key = handle.name
                actual_path = temp_key
            else:
                actual_path = str(Path(key_file).expanduser())
            cmd = ['openssl', 'dgst', '-sha256', '-sign', actual_path]
            stdin_data = signing_string
            if passphrase:
                with tempfile.NamedTemporaryFile('wb', delete=False) as pfile:
                    pfile.write(pass_bytes)
                    pass_path = pfile.name
                cmd.extend(['-passin', f'file:{pass_path}'])
            else:
                pass_path = None
            try:
                proc = subprocess.run(cmd, input=stdin_data, capture_output=True, check=True)
                return proc.stdout
            finally:
                if pass_path and Path(pass_path).exists():
                    Path(pass_path).unlink()
        finally:
            if temp_key and Path(temp_key).exists():
                Path(temp_key).unlink()


def sign_oci_request(
    method: str,
    host: str,
    path_and_query: str,
    body: bytes | None,
    *,
    tenancy_ocid: str,
    user_ocid: str,
    fingerprint: str,
    key_file: str = '',
    key_content: str = '',
    key_passphrase: str = '',
    content_type: str = 'image/png',
    date_header: str | None = None,
) -> dict[str, str]:
    """Build signed HTTP headers for OCI REST API requests (`rsa-sha256`)."""
    date_val = date_header or formatdate(usegmt=True)
    method_upper = method.upper()
    headers = {
        'host': host,
        'date': date_val,
    }
    signed = ['(request-target)', 'date', 'host']
    if body is not None:
        sha_b64 = base64.b64encode(hashlib.sha256(body).digest()).decode('ascii')
        headers['x-content-sha256'] = sha_b64
        headers['content-type'] = content_type
        headers['content-length'] = str(len(body))
        signed.extend(['x-content-sha256', 'content-type', 'content-length'])

    lines = [f'(request-target): {method.lower()} {path_and_query}']
    for name in signed[1:]:
        lines.append(f'{name}: {headers[name]}')
    signing_string = '\n'.join(lines).encode('utf-8')
    sig = _sign_rsa_sha256(signing_string, key_file=key_file, key_content=key_content, passphrase=key_passphrase)
    sig_b64 = base64.b64encode(sig).decode('ascii')
    key_id = f'{tenancy_ocid}/{user_ocid}/{fingerprint}'
    headers['authorization'] = (
        f'Signature version="1",keyId="{key_id}",algorithm="rsa-sha256",'
        f'headers="{" ".join(signed)}",signature="{sig_b64}"'
    )
    return headers


def sign_s3_put_headers(
    host: str,
    canonical_uri: str,
    body: bytes,
    *,
    region: str,
    access_key: str,
    secret_key: str,
    content_type: str = 'image/png',
    now: dt.datetime | None = None,
) -> dict[str, str]:
    """Build AWS Signature Version 4 headers for OCI S3-compatible PUT Object."""
    stamp = now or dt.datetime.now(dt.timezone.utc)
    amz_date = stamp.strftime('%Y%m%dT%H%M%SZ')
    date_stamp = stamp.strftime('%Y%m%d')
    payload_hash = hashlib.sha256(body).hexdigest()
    canonical_headers = (
        f'content-type:{content_type}\n'
        f'host:{host}\n'
        f'x-amz-content-sha256:{payload_hash}\n'
        f'x-amz-date:{amz_date}\n'
    )
    signed_headers = 'content-type;host;x-amz-content-sha256;x-amz-date'
    canonical_request = f'PUT\n{canonical_uri}\n\n{canonical_headers}\n{signed_headers}\n{payload_hash}'
    scope = f'{date_stamp}/{region}/s3/aws4_request'
    string_to_sign = (
        f'AWS4-HMAC-SHA256\n{amz_date}\n{scope}\n'
        f'{hashlib.sha256(canonical_request.encode("utf-8")).hexdigest()}'
    )

    def _hmac(key: bytes, msg: str) -> bytes:
        return hmac.new(key, msg.encode('utf-8'), hashlib.sha256).digest()

    signing_key = _hmac(_hmac(_hmac(_hmac(f'AWS4{secret_key}'.encode('utf-8'), date_stamp), region), 's3'), 'aws4_request')
    signature = hmac.new(signing_key, string_to_sign.encode('utf-8'), hashlib.sha256).hexdigest()
    return {
        'Host': host,
        'Content-Type': content_type,
        'Content-Length': str(len(body)),
        'x-amz-content-sha256': payload_hash,
        'x-amz-date': amz_date,
        'Authorization': f'AWS4-HMAC-SHA256 Credential={access_key}/{scope}, SignedHeaders={signed_headers}, Signature={signature}',
    }


def _http_request(method: str, url: str, headers: dict[str, str], body: bytes | None = None, timeout: int = 30) -> bytes:
    req = Request(url, data=body, method=method, headers=headers)
    try:
        with urlopen(req, timeout=timeout) as resp:
            return resp.read()
    except HTTPError as err:
        detail = err.read().decode('utf-8', errors='replace')
        raise RuntimeError(f'OCI HTTP {err.code} for {method} {url}: {detail}') from err


def resolve_bucket_by_ocid(cfg_values: dict[str, str]) -> str:
    """Resolve bucket name from OCI_BUCKET_OCID using OCI ListBuckets + GetBucket."""
    region = infer_region(cfg_values)
    namespace = cfg_values.get('OCI_NAMESPACE', '').strip()
    compartment = cfg_values.get('OCI_COMPARTMENT_OCID', '').strip() or cfg_values.get('OCI_TENANCY_OCID', '').strip()
    bucket_ocid = cfg_values.get('OCI_BUCKET_OCID', '').strip()
    if not (region and namespace and compartment and bucket_ocid):
        raise ValueError('Missing OCI_REGION, OCI_NAMESPACE, OCI_COMPARTMENT_OCID, or OCI_BUCKET_OCID to resolve bucket name')

    host = f'objectstorage.{region}.oraclecloud.com'
    list_path = f'/n/{quote(namespace, safe="")}/b/?compartmentId={quote(compartment, safe="")}'
    headers = sign_oci_request(
        'GET', host, list_path, None,
        tenancy_ocid=cfg_values['OCI_TENANCY_OCID'].strip(),
        user_ocid=cfg_values['OCI_USER_OCID'].strip(),
        fingerprint=cfg_values['OCI_FINGERPRINT'].strip(),
        key_file=cfg_values.get('OCI_KEY_FILE', '').strip(),
        key_content=cfg_values.get('OCI_KEY_CONTENT', '').strip(),
        key_passphrase=cfg_values.get('OCI_KEY_PASSPHRASE', '').strip(),
    )
    buckets = json.loads(_http_request('GET', f'https://{host}{list_path}', headers).decode('utf-8'))
    for summary in buckets:
        name = summary.get('name')
        if not name:
            continue
        get_path = f'/n/{quote(namespace, safe="")}/b/{quote(name, safe="")}'
        get_headers = sign_oci_request(
            'GET', host, get_path, None,
            tenancy_ocid=cfg_values['OCI_TENANCY_OCID'].strip(),
            user_ocid=cfg_values['OCI_USER_OCID'].strip(),
            fingerprint=cfg_values['OCI_FINGERPRINT'].strip(),
            key_file=cfg_values.get('OCI_KEY_FILE', '').strip(),
            key_content=cfg_values.get('OCI_KEY_CONTENT', '').strip(),
            key_passphrase=cfg_values.get('OCI_KEY_PASSPHRASE', '').strip(),
        )
        detail = json.loads(_http_request('GET', f'https://{host}{get_path}', get_headers).decode('utf-8'))
        if detail.get('id') == bucket_ocid:
            return name
    raise RuntimeError(f'No bucket found with OCID {bucket_ocid} in namespace {namespace}')


def build_oci_config(env: dict[str, str]) -> OciConfig:
    """Validate OCI env variables and build an OciConfig."""
    region = infer_region(env)
    namespace = env.get('OCI_NAMESPACE', '').strip()
    bucket = env.get('OCI_BUCKET', '').strip()
    prefix = normalize_prefix(env.get('OCI_PREFIX', 'screenshots/'))
    par_url = env.get('OCI_PAR_URL', '').strip()
    read_par = env.get('OCI_READ_PAR_URL', '').strip()
    public_override = env.get('OCI_PUBLIC_BASE_URL', '').strip()

    if par_url:
        parsed = urlparse(par_url)
        match = PAR_RE.match(parsed.path)
        if match:
            namespace = namespace or match.group('namespace')
            bucket = bucket or match.group('bucket')
            par_prefix = normalize_prefix(match.group('prefix') or '')
            if par_prefix and 'OCI_PREFIX' not in env:
                prefix = par_prefix
        if not (region and namespace and bucket):
            raise ValueError('Could not determine region, namespace, and bucket from OCI_PAR_URL / OCI_* variables')
        if read_par and read_par.rstrip('/') == par_url.rstrip('/'):
            print(
                'Warning: ignoring OCI_READ_PAR_URL because it matches write-capable OCI_PAR_URL; '
                'using public object URL instead.',
                file=sys.stderr,
            )
            read_par = ''
        base = (public_override or read_par or f'https://objectstorage.{region}.oraclecloud.com/n/{namespace}/b/{bucket}/o').rstrip('/')
        if prefix and not base.endswith('/' + prefix.rstrip('/')):
            public_base = f'{base}/{prefix.rstrip("/")}'
        else:
            public_base = base
        return OciConfig(
            mode='par', region=region, namespace=namespace, bucket=bucket,
            prefix=prefix, public_base_url=public_base, par_url=par_url,
        )

    s3_key = env.get('OCI_S3_ACCESS_KEY_ID', '').strip() or env.get('AWS_ACCESS_KEY_ID', '').strip()
    s3_secret = env.get('OCI_S3_SECRET_ACCESS_KEY', '').strip() or env.get('AWS_SECRET_ACCESS_KEY', '').strip()
    if s3_key and s3_secret:
        if not (region and namespace and bucket):
            raise ValueError('S3 mode requires OCI_REGION, OCI_NAMESPACE, and OCI_BUCKET')
        base = (public_override or read_par or f'https://objectstorage.{region}.oraclecloud.com/n/{namespace}/b/{bucket}/o').rstrip('/')
        public_base = f'{base}/{prefix.rstrip("/")}' if prefix else base
        return OciConfig(
            mode='s3', region=region, namespace=namespace, bucket=bucket,
            prefix=prefix, public_base_url=public_base,
            s3_access_key=s3_key, s3_secret_key=s3_secret,
        )

    user = env.get('OCI_USER_OCID', '').strip()
    fingerprint = env.get('OCI_FINGERPRINT', '').strip()
    key_file = env.get('OCI_KEY_FILE', '').strip()
    key_content = env.get('OCI_KEY_CONTENT', '').strip()
    tenancy = env.get('OCI_TENANCY_OCID', '').strip() or env.get('OCI_COMPARTMENT_OCID', '').strip()
    if user and fingerprint and (key_file or key_content):
        if not (region and namespace and tenancy):
            raise ValueError('OCI API key mode requires OCI_REGION, OCI_NAMESPACE, and OCI_TENANCY_OCID')
        if not bucket:
            bucket = resolve_bucket_by_ocid(env)
        base = (public_override or read_par or f'https://objectstorage.{region}.oraclecloud.com/n/{namespace}/b/{bucket}/o').rstrip('/')
        public_base = f'{base}/{prefix.rstrip("/")}' if prefix else base
        return OciConfig(
            mode='api_key', region=region, namespace=namespace, bucket=bucket,
            prefix=prefix, public_base_url=public_base,
            tenancy_ocid=tenancy,
            compartment_ocid=env.get('OCI_COMPARTMENT_OCID', '').strip() or tenancy,
            bucket_ocid=env.get('OCI_BUCKET_OCID', '').strip(),
            user_ocid=user, fingerprint=fingerprint,
            key_file=key_file, key_content=key_content,
            key_passphrase=env.get('OCI_KEY_PASSPHRASE', '').strip(),
        )

    raise ValueError('No OCI credentials configured in .env.oci, .env.os, .env, or environment variables')


def upload_object(cfg: OciConfig, filename: str, data: bytes, content_type: str = 'image/png') -> str:
    """Upload one object to OCI Object Storage and return its public/index URL."""
    object_name = f'{cfg.prefix}{filename}'
    if cfg.mode == 'par':
        parsed = urlparse(cfg.par_url)
        match = PAR_RE.match(parsed.path)
        par_prefix = normalize_prefix(match.group('prefix') or '') if match else ''
        rel_key = filename if (par_prefix and cfg.prefix == par_prefix) else object_name
        url = f'{cfg.par_url.rstrip("/")}/{quote(rel_key, safe="/")}'
        _http_request('PUT', url, {'Content-Type': content_type, 'Content-Length': str(len(data))}, data)
    elif cfg.mode == 's3':
        host = f'{cfg.namespace}.compat.objectstorage.{cfg.region}.oraclecloud.com'
        canonical_uri = f'/{quote(cfg.bucket, safe="")}/{quote(object_name, safe="/")}'
        headers = sign_s3_put_headers(
            host, canonical_uri, data,
            region=cfg.region, access_key=cfg.s3_access_key, secret_key=cfg.s3_secret_key,
            content_type=content_type,
        )
        _http_request('PUT', f'https://{host}{canonical_uri}', headers, data)
    elif cfg.mode == 'api_key':
        host = f'objectstorage.{cfg.region}.oraclecloud.com'
        path = f'/n/{quote(cfg.namespace, safe="")}/b/{quote(cfg.bucket, safe="")}/o/{quote(object_name, safe="/")}'
        headers = sign_oci_request(
            'PUT', host, path, data,
            tenancy_ocid=cfg.tenancy_ocid, user_ocid=cfg.user_ocid, fingerprint=cfg.fingerprint,
            key_file=cfg.key_file, key_content=cfg.key_content, key_passphrase=cfg.key_passphrase,
            content_type=content_type,
        )
        headers['cache-control'] = 'public, max-age=86400'
        _http_request('PUT', f'https://{host}{path}', headers, data)
    else:
        raise ValueError(f'Unsupported OCI upload mode: {cfg.mode}')

    return f'{cfg.public_base_url.rstrip("/")}/{quote(filename, safe="")}'


def upload_directory(cfg: OciConfig, directory: Path, filenames: list[str], *, workers: int = 8) -> dict[str, str]:
    """Upload all PNG screenshot files in `filenames` concurrently to OCI Object Storage."""
    results: dict[str, str] = {}
    with ThreadPoolExecutor(max_workers=workers) as pool:
        futures = {
            pool.submit(upload_object, cfg, name, (directory / name).read_bytes()): name
            for name in filenames
        }
        for future in as_completed(futures):
            name = futures[future]
            results[name] = future.result()
    return results
