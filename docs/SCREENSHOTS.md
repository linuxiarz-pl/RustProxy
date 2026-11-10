# Screenshots

A tour of the RustProxy administration panel. The panel runs on the separate administration listener (by default `http://127.0.0.1:9090`) and is available in English and Polish, with light and dark themes.

The screenshots show demo data with the dark theme, 90% interface scale, SVG interface icons, the collapsed left menu and the colour-blind safe chart palette.

## Sign-in

Local administrator sign-in. The first account is created with a one-time setup token; there is no default password.

![Sign-in](images/login.png)

## Overview dashboard

Live requests per second, bandwidth, status codes, cache hit ratio, protocol mix, system resources and backend health. Cards can be rearranged, resized, hidden and saved as presets.

![Overview dashboard](images/overview.png)

The Backends card lists every backend with request rate, HTTP status classes, latency trend, p95/p99, health probe, cache HIT ratio with cache/origin bytes, traffic and the last event. Columns can be chosen under **Columns**.

![Backends card](images/overview-backends.png)

## Vhosts

Every published domain with its listeners, backends, health, request rate and security options. The editor groups frontend, backends, balancing, security, cache and custom locations.

![Vhost list](images/vhosts.png)

![Vhost editor](images/vhost-editor.png)

## Web Server

Reusable Web Services for static sites and PHP applications, with presets, delivery options and generated filesystem permission commands.

![Web Server](images/web-server.png)

## Certificates

Certificate inventory with expiry, covered hostnames, assigned Vhosts and managed ACME renewal.

![Certificates](images/certificates.png)

## Traffic

Per-Vhost traffic analytics: top paths, clients, user agents, countries, methods and status codes.

![Traffic analytics](images/traffic.png)

## Cache

HOT and COLD cache usage, hit ratio, stored objects and purge/ban tools.

![Cache](images/cache.png)

## Logs

Live and stored request logs with filters, search syntax and record details.

![Logs](images/logs.png)

## Settings

Listeners, TLS policy, security, logging, cache, compression, monitoring, administration and appearance.

![Settings](images/settings.png)

## Documentation and API

The built-in Reader with all guides, and an interactive OpenAPI reference powered by Swagger UI. Both work offline and use the administrator session.

![Documentation Reader](images/documentation.png)

![API reference](images/api.png)

## About

Version, author, license summary and project links.

![About](images/about.png)
