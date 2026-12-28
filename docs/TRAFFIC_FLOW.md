# Traffic flow

This page shows which way a request takes through RustProxy, from the listener to the source of the answer, in the most common variants. Use it to see **where** a setting acts and why a request ended the way the log says.

## Overview

![Clients, listeners, request pipeline, sources and management](images/architecture.svg)

```text
 CLIENT                       RUSTPROXY                                    SOURCE

 HTTP/1.1, HTTPS --+
 HTTP/2 -----------+--> listener --> Vhost --> access --> location --+--> backend pool
 HTTP/3 (QUIC) ----+    TLS, SNI     by host   rules      login      |    HTTP/1.1, HTTP/2, H2C
 WebSocket --------+                                                 |
                                                                     +--> cache (HOT, COLD)
                                                                     |
                                                                     +--> Web Service
                                                                     |    files, PHP-FPM, FastCGI
                                                                     |
                                                                     +--> RustProxy itself
                                                                          redirect, page, error

 TCP, UDP ------------> stream listener --> stream pool --> TCP or UDP backend

 Administrator -------> panel / API listener (127.0.0.1:9090), separate from public traffic
```

| Variant | Path | Source of the answer |
| --- | --- | --- |
| [Simple GET or HEAD, small upload](#1-simple-request-short-path) | Short | Backend |
| [Any other HTTP request](#2-every-other-http-request-general-path) | General | Backend, cache, files or RustProxy |
| [Cached content](#3-cache) | Short for hits in memory, otherwise general | Cache, or backend and then cache |
| [Static file or PHP](#4-web-service-static-files-and-php) | Short for files, general for PHP | Web Service |
| [Upload](#5-upload) | Short up to 64 KiB over HTTP/1.1, otherwise general | Backend |
| [Login required](#6-login) | General | Login provider, then the normal source |
| [WebSocket](#7-websocket) | General, then a tunnel | Backend |
| [Backend failure](#8-backend-failure) | General | Another backend, stale copy, fallback or error |
| [TCP or UDP Stream](#9-tcp-and-udp-streams) | Stream | Backend |

## 1. Simple request: short path

An HTTP/1.1 connection, with or without TLS, starts here. One task handles the request from the first to the last byte.

```text
 client --> read head --> Vhost, IP rules, location --> choose backend --> send request
                                                                               |
 client <-- one write <-- compression, headers <-- read response <-------------+
                |
                +--> statistics, access log
```

Since 0.54.1 small files of a Web Service and hits in the memory cache take the same way, without a backend. A request that needs something else is answered by the general path; the connection then returns here, unless the request had a large body. Since 0.54.1 simple HTTP/2 requests take the short path too; Hyper handles their connection. Since 0.55.0 cache rules (VCL) are evaluated here as well. The conditions are listed in [Performance](PERFORMANCE.md#the-short-request-path).

## 2. Every other HTTP request: general path

HTTP/3 requests always use this path. The steps run in this order; a step that refuses or answers the request ends it, and the answer still gets response headers, statistics and a log entry (except the ACME challenge, which is answered before everything else).

![Order of the steps on the general path](images/traffic-flow.svg)

```text
 request
    |
  1 |  ACME challenge ---------------------------------------------> answer
  2 |  find the Vhost by host name and listener
  3 |  global Content-Type, User-Agent and method rules ----------> 403 / 405
  4 |  real client address (trusted proxies, Cloudflare)
  5 |  Content-Type, User-Agent and method rules of the Vhost ----> 403 / 405
  6 |  global countries, ACL, rate limit --------------------------> 403 / 429
  7 |  Vhost countries, ACL profiles, rate limit ------------------> 403 / 429
  8 |  canonical host and HTTPS redirect --------------------------> 308
  9 |  PURGE / BAN, redirect hosts, 404 hosts ---------------------> answer
 10 |  HTTP policies: pre_route (may rewrite the URL)
 11 |  choose the location
 12 |  location methods, countries, ACL, rate limit ---------------> 403 / 405 / 429
 13 |  Basic Auth, Forward Auth, OIDC -----------------------------> 401 / login page
 14 |  HTTP policies: request
 15 |  source of the location
    |
    +--> fixed page, response or redirect
    +--> Web Service -------------------------------------------- see 4
    +--> backend pool: choose a member --> cache lookup --------- see 3
                                               |
                                               +--> miss or no cache: backend

 response
    |
  1 |  backend response: header rules, HTTP policies: backend_response
  2 |  transformation (minification) and storing in the cache
  3 |  delivery rules, HTTP policies: deliver
  4 |  compression for this client
  5 |  custom and security headers, HTTP policies: after_response
  6 |  statistics, access log
    v
 client
```

Clients on the trusted list of a Vhost skip steps 5, 7 and 12, but not the global rules (step 6) or the login (step 13). Details: [Access](ACCESS.md), [Custom locations](CUSTOM_LOCATIONS.md), [HTTP policy rules](POLICY.md#stages-and-existing-rules).

## 3. Cache

![HIT, STALE, REVALIDATED, MISS and BYPASS](images/cache-flow.svg)

```text
 cache lookup
    |
    +-- not allowed for this request (BYPASS) --> backend --> client
    |
    +-- fresh copy (HIT) -----------------------------------> client
    |
    +-- old copy, still allowed (STALE) --------------------> client
    |                          +--> refresh from the backend in the background
    |
    +-- old copy, must be checked --> backend: changed?
    |                                   +-- 304: keep copy -> client  (REVALIDATED)
    |                                   +-- 200: new copy --> client
    |
    +-- no copy (MISS)
            |
            +-- first request ------> backend --> store if allowed --> client
            +-- same URL meanwhile -> waits for the first one, then reads the copy
```

A cached copy is searched in memory (HOT) and then on disk (COLD, when enabled). The cache also answers while no backend is available, see [Backend failure](#8-backend-failure). Web Services can use the same cache; VCL rules do not apply to them. `X-Cache-Reason` and the `cache_reason` log field name the exact decision. Details: [Cache](CACHE.md).

## 4. Web Service: static files and PHP

```text
 location with a Web Service
    |
    +--> rewrites, .htaccess rules, try_files
            |
            +-- static file --> checks (path, symlinks, protected names)
            |                   --> 200, 206 (range) or 304 --> client
            |
            +-- PHP, CGI, FastCGI --> Unix socket or TCP --> PHP-FPM, fcgiwrap
            |                                                     |
            |                   +---------------------------------+
            |                   +--> normal answer -------------------> client
            |                   +--> X-Accel-Redirect: protected file -> client
            |
            +-- nothing found --> 404 or custom error page
```

Details: [Web Server](WEB_SERVER.md), [FastCGI and CGI](FASTCGI.md).

## 5. Upload

The body is streamed to the backend while the client is still sending it. Since 0.54.1 a body of up to 64 KiB over HTTP/1.1 is sent in one piece when it is complete, or streamed if that takes more than 50 ms.

```text
 client ==== body ====> RustProxy ==== body ====> backend
                            |
    client cancels or       +--> outcome "cancelled", no effect on the backend
    disconnects             |
                            |
    client sends an         +--> 400, outcome "body_error", no effect on the backend
    invalid body            |
                            |
    backend breaks the      +--> 502, backend error: error count, backend log,
    connection                   passive health
```

A request with a body is never repeated on another backend.

## 6. Login

```text
 request --> Basic Auth ------------> password correct? -- no --> 401
        |
        +--> Forward Auth ----------> Tinyauth, Authelia, authentik
        |                               +-- allowed: identity headers --> source
        |                               +-- refused: login page of the provider
        |
        +--> OIDC ------------------> valid session? -- yes ------------> source
                                        +-- no --> provider --> callback --> source
```

Identity headers sent by the client are removed first. When the provider does not answer, the request is refused, not let through. Details: [Access](ACCESS.md).

## 7. WebSocket

```text
 HTTP/1.1  Upgrade --------------+
 HTTP/2    Extended CONNECT -----+--> steps 1-14 --> backend handshake --> tunnel
 HTTP/3    Extended CONNECT -----+                                      <======>
                                                                   until either side
                                                                   closes or it is idle
```

Access rules and login are checked once, before the tunnel opens. The log entry is written when the tunnel closes. Details: [HTTP transport and TLS](TRANSPORT.md).

## 8. Backend failure

No member of the pool is available (all out of service or at their limit):

```text
 cache lookup --> fresh copy, or an old one still allowed (grace) ------> client
        |
        +-------> older copy, if stale-if-error allows it --------------> client
        |
        +-------> error fallback location, if set for 503 --------------> client
        |
        +-------> 503 with Retry-After (or your own error page)
```

No request is sent to a backend in this case, not even a background refresh. When all members are at their limit, the queue time of the backend passes first.

A backend was chosen, but it fails:

```text
 backend: no connection, timeout or a retry status (502, 503, 504)
    |
    +-- GET, HEAD, OPTIONS without a body, and another member available?
    |        yes --> next member (one retry by default) --> client
    |
    +-- no answer at all: 1. stale copy, if stale-if-error allows it
    |                     2. error fallback location, if set for this status
    |                     3. 502 no valid response, 503 no connection, 504 deadline exceeded
    |
    +-- error status:     1. error fallback location, if set for this status
                          2. stale copy, if stale-if-error allows it
                          3. the answer of the backend, or your own error page
```

Every failure counts in the statistics of the member. With passive health enabled, repeated failures take the member out of the pool. It returns after successful active health checks, or after a cooldown when active checks are off.

Details: [Load balancing](LOAD_BALANCING.md), [Error pages](ERROR_PAGES.md).

## 9. TCP and UDP Streams

```text
 TCP client --> stream listener --> [TLS termination] --> choose backend <====> TCP backend
 UDP client --> stream listener --> session per client --> choose backend <====> UDP backend
```

Streams do not use Vhosts, HTTP rules, login or cache. They have their own limits, balancing, health checks and statistics. Details: [TCP/UDP Streams](STREAMS.md).

## Finding a request in the log

| Log field | Question it answers |
| --- | --- |
| `vhost`, `route` | Which Vhost and location handled it (steps 2 and 11) |
| `backend`, `upstream_status` | Which member answered and with what status |
| `cache`, `cache_reason` | What the cache decided |
| `outcome` | `complete`, `cancelled`, `body_error`, `proxy_or_upstream_error` or `websocket_closed` |

See [Logs](LOGS.md) and [Troubleshooting](TROUBLESHOOTING.md).
