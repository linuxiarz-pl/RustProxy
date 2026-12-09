# Administration panel screenshots

112 browser screenshots of the **real RustProxy 0.47.5 administration UI** using deterministic, synthetic demo responses.

- **Scale:** 90% (`ui_scale: 90`) for the panel (native setting); the separate documentation viewer uses browser zoom 90%.
- **Viewport:** 1600 x 1000 desktop pixels. Dialog screenshots show the active dialog; page screenshots include the full page.
- **Data:** mock-only Vhosts, Docker agents, certificates, analytics, cache, logs, TLS policy and settings; no production API or secrets.
- **Themes:** all 13 built-in themes plus chart / layout variations. The selected theme is encoded in each image filename.
- **Reproduction:** `python3 -m pip install playwright`, install Chromium, then run `python3 tools/screenshots/capture.py` from the repository root.
- **Limit:** these are browser/UI fixtures, not a functional, integration or performance test of the RustProxy server.

## Preview

![Overview in dark theme, scale 90%](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/theme-dark-overview-90.png)

![Overview in light theme, scale 90%](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/theme-light-overview-90.png)

## Whole panel

| View | Screenshot |
| --- | --- |
| Overview dashboard | [panel-overview-dark-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/panel-overview-dark-90.png) |
| Historical metrics | [panel-metrics-history-graphite-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/panel-metrics-history-graphite-90.png) |
| Virtual hosts | [panel-vhosts-ink-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/panel-vhosts-ink-90.png) |
| Web Services | [panel-web-server-pine-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/panel-web-server-pine-90.png) |
| Docker virtual hosts | [panel-docker-vhosts-oxide-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/panel-docker-vhosts-oxide-90.png) |
| Redirects | [panel-redirects-espresso-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/panel-redirects-espresso-90.png) |
| 404 host responses | [panel-notfound-cream-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/panel-notfound-cream-90.png) |
| TCP and UDP streams | [panel-streams-concrete-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/panel-streams-concrete-90.png) |
| IP access profiles | [panel-acl-profiles-phosphor-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/panel-acl-profiles-phosphor-90.png) |
| Certificates | [panel-tls-light-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/panel-tls-light-90.png) |
| Traffic analytics | [panel-traffic-mist-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/panel-traffic-mist-90.png) |
| HOT and COLD cache | [panel-cache-graphite-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/panel-cache-graphite-90.png) |
| Content transformation | [panel-transform-paper-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/panel-transform-paper-90.png) |
| Settings and administration | [panel-settings-dark-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/panel-settings-dark-90.png) |
| Stored access logs | [panel-filelogs-graphite-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/panel-filelogs-graphite-90.png) |

## All themes

| View | Screenshot |
| --- | --- |
| Dark | [theme-dark-overview-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/theme-dark-overview-90.png) |
| Ultra Dark | [theme-ultra_dark-overview-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/theme-ultra_dark-overview-90.png) |
| Graphite | [theme-graphite-overview-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/theme-graphite-overview-90.png) |
| Espresso | [theme-espresso-overview-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/theme-espresso-overview-90.png) |
| Ink | [theme-ink-overview-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/theme-ink-overview-90.png) |
| Oxide | [theme-oxide-overview-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/theme-oxide-overview-90.png) |
| Pine | [theme-pine-overview-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/theme-pine-overview-90.png) |
| Concrete | [theme-concrete-overview-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/theme-concrete-overview-90.png) |
| Phosphor | [theme-phosphor-overview-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/theme-phosphor-overview-90.png) |
| Light | [theme-light-overview-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/theme-light-overview-90.png) |
| Cream | [theme-cream-overview-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/theme-cream-overview-90.png) |
| Mist | [theme-mist-overview-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/theme-mist-overview-90.png) |
| Paper | [theme-paper-overview-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/theme-paper-overview-90.png) |

## Chart variants

| View | Screenshot |
| --- | --- |
| Technical charts (ink) | [chart-technical-ink-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/chart-technical-ink-90.png) |
| Neon charts (ultra_dark) | [chart-neon-ultra_dark-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/chart-neon-ultra_dark-90.png) |
| Monochrome charts (paper) | [chart-monochrome-paper-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/chart-monochrome-paper-90.png) |
| Aurora charts (mist) | [chart-aurora-mist-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/chart-aurora-mist-90.png) |
| Colorblind charts (light) | [chart-colorblind-light-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/chart-colorblind-light-90.png) |

## Settings tabs

| View | Screenshot |
| --- | --- |
| Appearance and scaling | [settings-appearance-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/settings-appearance-90.png) |
| Listeners | [settings-listeners-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/settings-listeners-90.png) |
| HTTP connections and protocols | [settings-connections-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/settings-connections-90.png) |
| Docker agents | [settings-docker-agents-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/settings-docker-agents-90.png) |
| Policies and headers | [settings-policies-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/settings-policies-90.png) |
| Cache configuration | [settings-cache-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/settings-cache-90.png) |
| Response transformations | [settings-transform-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/settings-transform-90.png) |
| Client identity and forwarding | [settings-forwarding-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/settings-forwarding-90.png) |
| Default/error pages | [settings-pages-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/settings-pages-90.png) |
| Logging outputs | [settings-logging-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/settings-logging-90.png) |
| Local metrics retention | [settings-local-metrics-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/settings-local-metrics-90.png) |
| GeoIP updates | [settings-geoip-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/settings-geoip-90.png) |
| Prometheus | [settings-prometheus-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/settings-prometheus-90.png) |
| Alert rules | [settings-alerts-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/settings-alerts-90.png) |
| Security | [settings-security-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/settings-security-90.png) |
| Administration and API tokens | [settings-administration-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/settings-administration-90.png) |
| System information | [settings-system-info-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/settings-system-info-90.png) |
| Manual JSON configuration | [settings-manual-config-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/settings-manual-config-90.png) |
| TLS policy and cipher suites | [settings-tls-policy-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/settings-tls-policy-90.png) |
| Certificate API | [settings-certificate-api-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/settings-certificate-api-90.png) |

## Traffic views

| View | Screenshot |
| --- | --- |
| Overview | [traffic-overview-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/traffic-overview-90.png) |
| Clients and countries | [traffic-clients-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/traffic-clients-90.png) |
| Routes, methods and statuses | [traffic-requests-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/traffic-requests-90.png) |
| Cache and delivery | [traffic-delivery-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/traffic-delivery-90.png) |

## Historical metrics

| View | Screenshot |
| --- | --- |
| Objects | [history-objects-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/history-objects-90.png) |
| Proxy metrics | [history-proxy-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/history-proxy-90.png) |
| Server metrics | [history-servers-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/history-servers-90.png) |
| Explorer | [history-explorer-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/history-explorer-90.png) |

## Certificates

| View | Screenshot |
| --- | --- |
| Installed certificates | [certificates-installed-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/certificates-installed-90.png) |
| Automatic renewal | [certificates-renewal-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/certificates-renewal-90.png) |
| Generate a certificate | [certificates-generate-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/certificates-generate-90.png) |

## Stored logs

| View | Screenshot |
| --- | --- |
| Search log entries | [stored-logs-entries-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/stored-logs-entries-90.png) |
| Counts and distribution | [stored-logs-counts-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/stored-logs-counts-90.png) |

## Vhost editor

| View | Screenshot |
| --- | --- |
| Details | [vhost-editor-details-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/vhost-editor-details-90.png) |
| Backends | [vhost-editor-backends-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/vhost-editor-backends-90.png) |
| Backend health | [vhost-editor-health-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/vhost-editor-health-90.png) |
| Custom locations | [vhost-editor-locations-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/vhost-editor-locations-90.png) |
| Authentication | [vhost-editor-auth-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/vhost-editor-auth-90.png) |
| SSL certificates | [vhost-editor-ssl-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/vhost-editor-ssl-90.png) |
| Cache | [vhost-editor-cache-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/vhost-editor-cache-90.png) |
| Compression | [vhost-editor-compression-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/vhost-editor-compression-90.png) |
| Transform | [vhost-editor-transform-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/vhost-editor-transform-90.png) |
| Security | [vhost-editor-security-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/vhost-editor-security-90.png) |
| Headers | [vhost-editor-headers-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/vhost-editor-headers-90.png) |
| Error pages | [vhost-editor-pages-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/vhost-editor-pages-90.png) |

## Web Service editor

| View | Screenshot |
| --- | --- |
| General | [web-service-editor-general-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/web-service-editor-general-90.png) |
| Routing | [web-service-editor-routing-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/web-service-editor-routing-90.png) |
| FastCGI / PHP | [web-service-editor-php-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/web-service-editor-php-90.png) |
| .htaccess | [web-service-editor-htaccess-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/web-service-editor-htaccess-90.png) |
| Cache & headers | [web-service-editor-cache-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/web-service-editor-cache-90.png) |
| Delivery | [web-service-editor-delivery-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/web-service-editor-delivery-90.png) |
| MIME | [web-service-editor-mime-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/web-service-editor-mime-90.png) |
| Security | [web-service-editor-security-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/web-service-editor-security-90.png) |

## Redirect editor

| View | Screenshot |
| --- | --- |
| Details | [redirect-editor-details-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/redirect-editor-details-90.png) |
| Frontend | [redirect-editor-frontend-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/redirect-editor-frontend-90.png) |
| Rules / 1 | [redirect-editor-rules-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/redirect-editor-rules-90.png) |

## 404 editor

| View | Screenshot |
| --- | --- |
| Details | [notfound-editor-details-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/notfound-editor-details-90.png) |
| Frontend | [notfound-editor-frontend-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/notfound-editor-frontend-90.png) |
| Response | [notfound-editor-response-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/notfound-editor-response-90.png) |

## Stream editor

| View | Screenshot |
| --- | --- |
| Details | [stream-editor-details-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/stream-editor-details-90.png) |
| Listener & upstream | [stream-editor-network-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/stream-editor-network-90.png) |
| Backends / 1 | [stream-editor-backends-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/stream-editor-backends-90.png) |
| Health | [stream-editor-health-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/stream-editor-health-90.png) |
| Limits | [stream-editor-limits-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/stream-editor-limits-90.png) |

## ACL profile editor

| View | Screenshot |
| --- | --- |
| Configuration editor | [acl-editor-general-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/acl-editor-general-90.png) |

## Dialogs and tools

| View | Screenshot |
| --- | --- |
| Dashboard layout presets | [dialog-dashboard-layout-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/dialog-dashboard-layout-90.png) |
| Cache invalidation | [dialog-cache-invalidation-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/dialog-cache-invalidation-90.png) |
| Cache ban rules | [dialog-cache-bans-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/dialog-cache-bans-90.png) |
| About RustProxy | [dialog-about-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/dialog-about-90.png) |
| Application health | [dialog-app-health-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/dialog-app-health-90.png) |
| Configuration history | [dialog-config-history-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/dialog-config-history-90.png) |
| Administrator audit | [dialog-admin-audit-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/dialog-admin-audit-90.png) |
| Live access logs | [dialog-live-logs-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/dialog-live-logs-90.png) |

## Other layout variants

| View | Screenshot |
| --- | --- |
| Square corners / paper theme | [layout-square-paper-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/layout-square-paper-90.png) |
| Rounded corners / graphite theme | [layout-rounded-graphite-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/layout-rounded-graphite-90.png) |

## Authentication

| View | Screenshot |
| --- | --- |
| Administrator sign-in | [sign-in-dark-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/sign-in-dark-90.png) |

## Offline documentation

| View | Screenshot |
| --- | --- |
| Documentation Reader | [docs-reader-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/docs-reader-90.png) |
| OpenAPI reference | [docs-openapi-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/docs-openapi-90.png) |
| OpenAPI operations | [docs-openapi-operations-90.png](https://objectstorage.eu-frankfurt-1.oraclecloud.com/n/frhsuwgawuyg/b/rustproxy/o/screenshots/docs-openapi-operations-90.png) |

## Mock API and test data

`tools/screenshots/fixtures.py` defines example Vhosts, Web Services, Docker agents,
redirects, 404 handlers, streams, ACL profiles, TLS certificates and analytics.
`tools/screenshots/mock_server.py` handles administrator API requests locally
(including configuration writes, monitoring history and editor actions).
Unimplemented routes deliberately return HTTP 501 instead of falling back to real data.

Run `python3 tools/screenshots/mock_server.py --port 8765` for an optional
loopback-only demo API and panel. All credentials, hostnames and IP ranges are fabricated;
demo tokens cannot authenticate against any real RustProxy instance.
