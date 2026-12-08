# Administration panel tour

A text tour of the RustProxy administration panel. The panel runs on the separate administration listener (by default `http://127.0.0.1:9090`) and is available in English and Polish, with light and dark themes.

The earlier screenshots were removed because they showed accent bars and decoration no longer present in version 0.47.3. Capture fresh screenshots from a running panel before publishing new UI images.

## Sign-in

Local administrator sign-in. The first account is created with a one-time setup token; there is no default password.

## Overview dashboard

Live requests per second, bandwidth, status codes, cache hit ratio, protocol mix, system resources and backend health. Cards can be rearranged, resized, hidden and saved as presets.

The Backends card lists every backend with request rate, HTTP status classes, latency trend, p95/p99, health probe, cache HIT ratio with cache/origin bytes, traffic and the last event. Columns can be chosen under **Columns**.

## Vhosts

Every published domain with its listeners, backends, health, request rate and security options. The editor groups frontend, backends, balancing, security, cache and custom locations.

## Web Server

Reusable Web Services for static sites and PHP applications, with presets, delivery options and generated filesystem permission commands.

## Certificates

Certificate inventory with summary tiles, search and filters (all, expiring, assigned, unassigned), days left and usage per certificate. An expanded certificate shows where it is used, Vhosts, redirects, 404 hosts, Docker vhosts and Docker agents, with hostname coverage, together with its details, renewal status and files.

## Traffic

Per-Vhost traffic analytics with summary tiles and ranked lists: countries, User-Agents and client IPs (Clients tab), paths, routes, methods and status codes (Requests), cache and volume (Delivery).

## Cache

HOT and COLD cache usage, hit ratio, stored objects and purge/ban tools.

## Logs

Live and stored request logs with filters, search syntax and record details.

## Settings

Grouped settings tabs: Appearance; listeners, HTTP connections and Docker agents; rules and headers, cache, response transformation, client identity and default responses; logging, GeoIP, Prometheus and alerts; security, administration and system information; TLS policy and the certificate API.

## Documentation and API

The built-in Reader with all guides, and an interactive OpenAPI reference powered by Swagger UI. Both work offline and use the administrator session.

## About

Version, author, license summary and project links.

