"use strict";
window.rustProxyPolicyPresets = (() => {
  const compare = (fetch, operator, values = [], ignore_case = false) => ({ fetch, operator, values, ignore_case });
  const rule = (nameKey, stage, when, actions, enabled = true) => ({ nameKey, enabled, stage, when, actions, stop: false });
  const always = () => ({ all: [] });
  const noStore = () => [{ type: "pass" }, { type: "no_store" }];
  const privateHeader = () => [{ type: "set_header", name: "Cache-Control", value: "private, no-store" }];
  const protectedPaths = () => compare("path", "regex", ["^/(?:admin|account|login|logout|cart|checkout|payment|billing|orders)(?:/|$)"], true);
  const healthPaths = () => compare("path", "regex", ["^/(?:health|healthz|readyz|livez|metrics)(?:/|$)"], true);
  const errors = () => ({ all: [compare("status", "ge", ["400"]), compare("status", "le", ["599"])] });
  const eventStream = () => compare("res.fhdr(Content-Type)", "regex", ["^text/event-stream(?:[ \\t]*;|[ \\t]*$)"], true);
  return [
    {
      id: "normalize", category: "headers", titleKey: "policyPresetNormalize", descriptionKey: "policyPresetNormalizeDescription", noteKey: "policyPresetNormalizeNote",
      rules: [rule("policyPresetNormalize", "after_response", always(), [{ type: "normalize_header", name: "Vary" }])]
    },
    {
      id: "vary", category: "headers", titleKey: "policyPresetVary", descriptionKey: "policyPresetVaryDescription", noteKey: "policyPresetVaryNote",
      rules: [rule("policyPresetVary", "backend_response", {
        all: [
          { fetch: "res.fhdr_cnt(Vary)", operator: "eq", values: ["2"] },
          { fetch: "res.fhdr(Vary)", operator: "equals", values: ["Accept-Encoding"], ignore_case: true },
          { fetch: "res.fhdr(Vary)", operator: "equals", values: ["Accept,Accept-Encoding", "Accept, Accept-Encoding"], ignore_case: true }
        ]
      }, [{ type: "set_header", name: "Vary", value: "Accept, Accept-Encoding" }])]
    },
    {
      id: "security-headers", category: "security", titleKey: "policyPresetSecurityHeaders", descriptionKey: "policyPresetSecurityHeadersDescription", noteKey: "policyPresetSecurityHeadersNote",
      rules: [rule("policyPresetSecurityHeaders", "after_response", always(), [
        { type: "set_if_missing", name: "X-Content-Type-Options", value: "nosniff" },
        { type: "set_if_missing", name: "Referrer-Policy", value: "strict-origin-when-cross-origin" }
      ])]
    },
    {
      id: "hide-origin", category: "headers", titleKey: "policyPresetHideOrigin", descriptionKey: "policyPresetHideOriginDescription", noteKey: "policyPresetHideOriginNote",
      rules: [rule("policyPresetHideOrigin", "after_response", always(), [
        { type: "remove_header", name: "Server" }, { type: "remove_header", name: "X-Powered-By" }, { type: "remove_header", name: "X-AspNet-Version" }
      ])]
    },
    {
      id: "private-routes", category: "cache", titleKey: "policyPresetPrivateRoutes", descriptionKey: "policyPresetPrivateRoutesDescription", noteKey: "policyPresetPrivateRoutesNote",
      rules: [
        rule("policyPresetPrivateRoutesRequest", "request", protectedPaths(), noStore()),
        rule("policyPresetPrivateRoutesResponse", "after_response", protectedPaths(), privateHeader())
      ]
    },
    {
      id: "authorization-bypass", category: "cache", titleKey: "policyPresetAuthorizationBypass", descriptionKey: "policyPresetAuthorizationBypassDescription", noteKey: "policyPresetAuthorizationBypassNote",
      rules: [
        rule("policyPresetAuthorizationBypassRequest", "request", compare("req.fhdr(Authorization)", "exists"), noStore()),
        rule("policyPresetAuthorizationBypassResponse", "after_response", compare("req.fhdr(Authorization)", "exists"), privateHeader())
      ]
    },
    {
      id: "cookie-bypass", category: "cache", titleKey: "policyPresetCookieBypass", descriptionKey: "policyPresetCookieBypassDescription", noteKey: "policyPresetCookieBypassNote",
      rules: [
        rule("policyPresetCookieBypassRequest", "request", compare("req.fhdr(Cookie)", "exists"), noStore()),
        rule("policyPresetCookieBypassResponse", "after_response", compare("req.fhdr(Cookie)", "exists"), privateHeader())
      ]
    },
    {
      id: "set-cookie-no-store", category: "cache", titleKey: "policyPresetSetCookieNoStore", descriptionKey: "policyPresetSetCookieNoStoreDescription", noteKey: "policyPresetSetCookieNoStoreNote",
      rules: [
        rule("policyPresetSetCookieNoStore", "backend_response", compare("res.fhdr(Set-Cookie)", "exists"), [{ type: "no_store" }, ...privateHeader()]),
        rule("policyPresetSetCookieNoStoreResponse", "after_response", compare("res.fhdr(Set-Cookie)", "exists"), privateHeader())
      ]
    },
    {
      id: "errors-no-store", category: "cache", titleKey: "policyPresetErrorsNoStore", descriptionKey: "policyPresetErrorsNoStoreDescription", noteKey: "policyPresetErrorsNoStoreNote",
      rules: [
        rule("policyPresetErrorsNoStore", "backend_response", errors(), [{ type: "no_store" }, { type: "set_header", name: "Cache-Control", value: "no-store" }]),
        rule("policyPresetErrorsNoStoreResponse", "after_response", errors(), [{ type: "set_header", name: "Cache-Control", value: "no-store" }])
      ]
    },
    {
      id: "health-bypass", category: "cache", titleKey: "policyPresetHealthBypass", descriptionKey: "policyPresetHealthBypassDescription", noteKey: "policyPresetHealthBypassNote",
      rules: [
        rule("policyPresetHealthBypassRequest", "request", healthPaths(), noStore()),
        rule("policyPresetHealthBypassResponse", "after_response", healthPaths(), privateHeader())
      ]
    },
    {
      id: "sse", category: "cache", titleKey: "policyPresetSse", descriptionKey: "policyPresetSseDescription", noteKey: "policyPresetSseNote",
      rules: [
        rule("policyPresetSseRequest", "request", compare("req.hdr(Accept)", "regex", ["^text/event-stream(?:[ \\t]*;|[ \\t]*$)"], true), [...noStore(), { type: "disable_compression" }]),
        rule("policyPresetSseOrigin", "backend_response", eventStream(), [{ type: "no_store" }, { type: "disable_compression" }]),
        rule("policyPresetSseResponse", "deliver", eventStream(), [{ type: "disable_compression" }, { type: "set_header", name: "Cache-Control", value: "no-store" }])
      ]
    },
    {
      id: "block-methods", category: "security", titleKey: "policyPresetBlockMethods", descriptionKey: "policyPresetBlockMethodsDescription", noteKey: "policyPresetBlockMethodsNote",
      rules: [rule("policyPresetBlockMethods", "request", compare("method", "equals", ["TRACE", "CONNECT"]), [{ type: "deny", status: 403 }])]
    },
    {
      id: "block-sensitive-files", category: "security", titleKey: "policyPresetBlockSensitiveFiles", descriptionKey: "policyPresetBlockSensitiveFilesDescription", noteKey: "policyPresetBlockSensitiveFilesNote",
      rules: [rule("policyPresetBlockSensitiveFiles", "request", compare("path", "regex", ["(?:^|/)(?:[.]env(?:[.][^/]*)?|[.]git|[.]svn|[.]hg)(?:/|$)"], true), [{ type: "deny", status: 403 }])]
    },
    {
      id: "request-id", category: "diagnostics", titleKey: "policyPresetRequestId", descriptionKey: "policyPresetRequestIdDescription", noteKey: "policyPresetRequestIdNote",
      rules: [rule("policyPresetRequestId", "after_response", compare("req_id", "exists"), [{ type: "set_if_missing", name: "X-Correlation-ID", value: "%[req_id]" }])]
    },
    {
      id: "legacy-redirect", category: "routing", titleKey: "policyPresetLegacyRedirect", descriptionKey: "policyPresetLegacyRedirectDescription", noteKey: "policyPresetLegacyRedirectNote",
      rules: [rule("policyPresetLegacyRedirect", "request", compare("path", "equals", ["/old-path"]), [{ type: "redirect", status: 302, location: "/new-path" }], false)]
    },
    {
      "id": "vary-language",
      "category": "headers",
      "titleKey": "policyPresetVaryLanguage",
      "descriptionKey": "policyPresetVaryLanguageDescription",
      "noteKey": "policyPresetVaryLanguageNote",
      "rules": [
        {
          "nameKey": "policyPresetVaryLanguage",
          "enabled": false,
          "stage": "backend_response",
          "when": {
            "fetch": "path",
            "operator": "prefix",
            "values": [
              "/localized/"
            ],
            "ignore_case": false
          },
          "actions": [
            {
              "type": "merge_header",
              "name": "Vary",
              "value": "Accept-Language"
            }
          ],
          "stop": false
        }
      ]
    },
    {
      "id": "cors-origin",
      "category": "headers",
      "titleKey": "policyPresetCorsOrigin",
      "descriptionKey": "policyPresetCorsOriginDescription",
      "noteKey": "policyPresetCorsOriginNote",
      "rules": [
        {
          "nameKey": "policyPresetCorsOriginReset",
          "enabled": false,
          "stage": "after_response",
          "when": {
            "fetch": "path",
            "operator": "prefix",
            "values": [
              "/api/"
            ],
            "ignore_case": false
          },
          "actions": [
            {
              "type": "remove_header",
              "name": "Access-Control-Allow-Origin"
            },
            {
              "type": "remove_header",
              "name": "Access-Control-Allow-Credentials"
            },
            {
              "type": "merge_header",
              "name": "Vary",
              "value": "Origin"
            }
          ],
          "stop": false
        },
        {
          "nameKey": "policyPresetCorsOriginAllow",
          "enabled": false,
          "stage": "after_response",
          "when": {
            "all": [
              {
                "fetch": "path",
                "operator": "prefix",
                "values": [
                  "/api/"
                ],
                "ignore_case": false
              },
              {
                "fetch": "req.fhdr(Origin)",
                "operator": "equals",
                "values": [
                  "https://app.example.test"
                ],
                "ignore_case": false
              }
            ]
          },
          "actions": [
            {
              "type": "set_header",
              "name": "Access-Control-Allow-Origin",
              "value": "https://app.example.test"
            }
          ],
          "stop": false
        }
      ]
    },
    {
      "id": "cors-expose",
      "category": "headers",
      "titleKey": "policyPresetCorsExpose",
      "descriptionKey": "policyPresetCorsExposeDescription",
      "noteKey": "policyPresetCorsExposeNote",
      "rules": [
        {
          "nameKey": "policyPresetCorsExpose",
          "enabled": true,
          "stage": "after_response",
          "when": {
            "fetch": "res.fhdr(Access-Control-Allow-Origin)",
            "operator": "exists",
            "values": [],
            "ignore_case": false
          },
          "actions": [
            {
              "type": "merge_header",
              "name": "Access-Control-Expose-Headers",
              "value": "ETag, X-Correlation-ID"
            }
          ],
          "stop": false
        }
      ]
    },
    {
      "id": "rewrite-location",
      "category": "headers",
      "titleKey": "policyPresetRewriteLocation",
      "descriptionKey": "policyPresetRewriteLocationDescription",
      "noteKey": "policyPresetRewriteLocationNote",
      "rules": [
        {
          "nameKey": "policyPresetRewriteLocation",
          "enabled": false,
          "stage": "after_response",
          "when": {
            "all": [
              {
                "fetch": "status",
                "operator": "ge",
                "values": [
                  "300"
                ],
                "ignore_case": false
              },
              {
                "fetch": "status",
                "operator": "le",
                "values": [
                  "399"
                ],
                "ignore_case": false
              }
            ]
          },
          "actions": [
            {
              "type": "replace_header",
              "name": "Location",
              "pattern": "^http://backend[.]internal(?::[0-9]+)?(/.*)$",
              "replacement": "https://app.example.test$1"
            }
          ],
          "stop": false
        }
      ]
    },
    {
      "id": "download-attachment",
      "category": "headers",
      "titleKey": "policyPresetDownloadAttachment",
      "descriptionKey": "policyPresetDownloadAttachmentDescription",
      "noteKey": "policyPresetDownloadAttachmentNote",
      "rules": [
        {
          "nameKey": "policyPresetDownloadAttachment",
          "enabled": false,
          "stage": "after_response",
          "when": {
            "all": [
              {
                "fetch": "path",
                "operator": "prefix",
                "values": [
                  "/downloads/"
                ],
                "ignore_case": false
              },
              {
                "fetch": "status",
                "operator": "ge",
                "values": [
                  "200"
                ],
                "ignore_case": false
              },
              {
                "fetch": "status",
                "operator": "le",
                "values": [
                  "299"
                ],
                "ignore_case": false
              }
            ]
          },
          "actions": [
            {
              "type": "set_header",
              "name": "Content-Disposition",
              "value": "attachment"
            }
          ],
          "stop": false
        }
      ]
    },
    {
      "id": "same-origin-frames",
      "category": "security",
      "titleKey": "policyPresetSameOriginFrames",
      "descriptionKey": "policyPresetSameOriginFramesDescription",
      "noteKey": "policyPresetSameOriginFramesNote",
      "rules": [
        {
          "nameKey": "policyPresetSameOriginFrames",
          "enabled": false,
          "stage": "after_response",
          "when": {
            "all": []
          },
          "actions": [
            {
              "type": "set_if_missing",
              "name": "X-Frame-Options",
              "value": "SAMEORIGIN"
            }
          ],
          "stop": false
        }
      ]
    },
    {
      "id": "hsts-tls",
      "category": "security",
      "titleKey": "policyPresetHstsTls",
      "descriptionKey": "policyPresetHstsTlsDescription",
      "noteKey": "policyPresetHstsTlsNote",
      "rules": [
        {
          "nameKey": "policyPresetHstsTls",
          "enabled": false,
          "stage": "after_response",
          "when": {
            "fetch": "ssl_fc",
            "operator": "eq",
            "values": [
              "1"
            ],
            "ignore_case": false
          },
          "actions": [
            {
              "type": "set_if_missing",
              "name": "Strict-Transport-Security",
              "value": "max-age=300"
            }
          ],
          "stop": false
        }
      ]
    },
    {
      "id": "permissions-policy",
      "category": "security",
      "titleKey": "policyPresetPermissionsPolicy",
      "descriptionKey": "policyPresetPermissionsPolicyDescription",
      "noteKey": "policyPresetPermissionsPolicyNote",
      "rules": [
        {
          "nameKey": "policyPresetPermissionsPolicy",
          "enabled": false,
          "stage": "after_response",
          "when": {
            "all": []
          },
          "actions": [
            {
              "type": "set_if_missing",
              "name": "Permissions-Policy",
              "value": "camera=(), microphone=(), geolocation=()"
            }
          ],
          "stop": false
        }
      ]
    },
    {
      "id": "csp-report-only",
      "category": "security",
      "titleKey": "policyPresetCspReportOnly",
      "descriptionKey": "policyPresetCspReportOnlyDescription",
      "noteKey": "policyPresetCspReportOnlyNote",
      "rules": [
        {
          "nameKey": "policyPresetCspReportOnly",
          "enabled": false,
          "stage": "after_response",
          "when": {
            "all": []
          },
          "actions": [
            {
              "type": "set_if_missing",
              "name": "Content-Security-Policy-Report-Only",
              "value": "default-src 'self'; object-src 'none'; base-uri 'self'"
            }
          ],
          "stop": false
        }
      ]
    },
    {
      "id": "robots-noindex",
      "category": "security",
      "titleKey": "policyPresetRobotsNoindex",
      "descriptionKey": "policyPresetRobotsNoindexDescription",
      "noteKey": "policyPresetRobotsNoindexNote",
      "rules": [
        {
          "nameKey": "policyPresetRobotsNoindex",
          "enabled": false,
          "stage": "after_response",
          "when": {
            "all": []
          },
          "actions": [
            {
              "type": "set_header",
              "name": "X-Robots-Tag",
              "value": "noindex, nofollow"
            }
          ],
          "stop": false
        }
      ]
    },
    {
      "id": "crosssite-mutations",
      "category": "security",
      "titleKey": "policyPresetCrosssiteMutations",
      "descriptionKey": "policyPresetCrosssiteMutationsDescription",
      "noteKey": "policyPresetCrosssiteMutationsNote",
      "rules": [
        {
          "nameKey": "policyPresetCrosssiteMutations",
          "enabled": false,
          "stage": "request",
          "when": {
            "all": [
              {
                "fetch": "method",
                "operator": "equals",
                "values": [
                  "POST",
                  "PUT",
                  "PATCH",
                  "DELETE"
                ],
                "ignore_case": false
              },
              {
                "fetch": "req.fhdr(Sec-Fetch-Site)",
                "operator": "equals",
                "values": [
                  "cross-site"
                ],
                "ignore_case": true
              }
            ]
          },
          "actions": [
            {
              "type": "deny",
              "status": 403
            }
          ],
          "stop": false
        }
      ]
    },
    {
      "id": "api-json-only",
      "category": "security",
      "titleKey": "policyPresetApiJsonOnly",
      "descriptionKey": "policyPresetApiJsonOnlyDescription",
      "noteKey": "policyPresetApiJsonOnlyNote",
      "rules": [
        {
          "nameKey": "policyPresetApiJsonOnly",
          "enabled": false,
          "stage": "request",
          "when": {
            "all": [
              {
                "fetch": "path",
                "operator": "prefix",
                "values": [
                  "/api/"
                ],
                "ignore_case": false
              },
              {
                "fetch": "method",
                "operator": "equals",
                "values": [
                  "POST",
                  "PUT",
                  "PATCH"
                ],
                "ignore_case": false
              },
              {
                "any": [
                  {
                    "fetch": "req.fhdr_cnt(Content-Type)",
                    "operator": "ne",
                    "values": [
                      "1"
                    ],
                    "ignore_case": false
                  },
                  {
                    "not": {
                      "fetch": "req.fhdr(Content-Type)",
                      "operator": "regex",
                      "values": [
                        "^application/(?:json|[a-z0-9.+_-]+[+]json)(?:[ \\t]*;|[ \\t]*$)"
                      ],
                      "ignore_case": true
                    }
                  }
                ]
              }
            ]
          },
          "actions": [
            {
              "type": "deny",
              "status": 415
            }
          ],
          "stop": false
        }
      ]
    },
    {
      "id": "restricted-path-network",
      "category": "security",
      "titleKey": "policyPresetRestrictedPathNetwork",
      "descriptionKey": "policyPresetRestrictedPathNetworkDescription",
      "noteKey": "policyPresetRestrictedPathNetworkNote",
      "rules": [
        {
          "nameKey": "policyPresetRestrictedPathNetwork",
          "enabled": false,
          "stage": "request",
          "when": {
            "all": [
              {
                "fetch": "path",
                "operator": "regex",
                "values": [
                  "^/internal(?:/|$)"
                ],
                "ignore_case": false
              },
              {
                "not": {
                  "fetch": "src",
                  "operator": "cidr",
                  "values": [
                    "203.0.113.0/24"
                  ],
                  "ignore_case": false
                }
              }
            ]
          },
          "actions": [
            {
              "type": "deny",
              "status": 403
            }
          ],
          "stop": false
        }
      ]
    },
    {
      "id": "preview-query",
      "category": "cache",
      "titleKey": "policyPresetPreviewQuery",
      "descriptionKey": "policyPresetPreviewQueryDescription",
      "noteKey": "policyPresetPreviewQueryNote",
      "rules": [
        {
          "nameKey": "policyPresetPreviewQueryRequest",
          "enabled": false,
          "stage": "request",
          "when": {
            "any": [
              {
                "fetch": "url_param(preview)",
                "operator": "exists",
                "values": [],
                "ignore_case": false
              },
              {
                "fetch": "url_param(draft)",
                "operator": "exists",
                "values": [],
                "ignore_case": false
              }
            ]
          },
          "actions": [
            {
              "type": "pass"
            },
            {
              "type": "no_store"
            }
          ],
          "stop": false
        },
        {
          "nameKey": "policyPresetPreviewQueryResponse",
          "enabled": false,
          "stage": "after_response",
          "when": {
            "any": [
              {
                "fetch": "url_param(preview)",
                "operator": "exists",
                "values": [],
                "ignore_case": false
              },
              {
                "fetch": "url_param(draft)",
                "operator": "exists",
                "values": [],
                "ignore_case": false
              }
            ]
          },
          "actions": [
            {
              "type": "set_header",
              "name": "Cache-Control",
              "value": "private, no-store"
            }
          ],
          "stop": false
        }
      ]
    },
    {
      "id": "signed-url-bypass",
      "category": "cache",
      "titleKey": "policyPresetSignedUrlBypass",
      "descriptionKey": "policyPresetSignedUrlBypassDescription",
      "noteKey": "policyPresetSignedUrlBypassNote",
      "rules": [
        {
          "nameKey": "policyPresetSignedUrlRequest",
          "enabled": false,
          "stage": "request",
          "when": {
            "any": [
              {
                "fetch": "url_param(token)",
                "operator": "exists",
                "values": [],
                "ignore_case": false
              },
              {
                "fetch": "url_param(signature)",
                "operator": "exists",
                "values": [],
                "ignore_case": false
              },
              {
                "fetch": "url_param(X-Amz-Signature)",
                "operator": "exists",
                "values": [],
                "ignore_case": false
              },
              {
                "fetch": "url_param(X-Goog-Signature)",
                "operator": "exists",
                "values": [],
                "ignore_case": false
              }
            ]
          },
          "actions": [
            {
              "type": "pass"
            },
            {
              "type": "no_store"
            }
          ],
          "stop": false
        },
        {
          "nameKey": "policyPresetSignedUrlResponse",
          "enabled": false,
          "stage": "after_response",
          "when": {
            "any": [
              {
                "fetch": "url_param(token)",
                "operator": "exists",
                "values": [],
                "ignore_case": false
              },
              {
                "fetch": "url_param(signature)",
                "operator": "exists",
                "values": [],
                "ignore_case": false
              },
              {
                "fetch": "url_param(X-Amz-Signature)",
                "operator": "exists",
                "values": [],
                "ignore_case": false
              },
              {
                "fetch": "url_param(X-Goog-Signature)",
                "operator": "exists",
                "values": [],
                "ignore_case": false
              }
            ]
          },
          "actions": [
            {
              "type": "set_header",
              "name": "Cache-Control",
              "value": "private, no-store"
            }
          ],
          "stop": false
        }
      ]
    },
    {
      "id": "html-revalidate",
      "category": "cache",
      "titleKey": "policyPresetHtmlRevalidate",
      "descriptionKey": "policyPresetHtmlRevalidateDescription",
      "noteKey": "policyPresetHtmlRevalidateNote",
      "rules": [
        {
          "nameKey": "policyPresetHtmlRevalidate",
          "enabled": true,
          "stage": "after_response",
          "when": {
            "fetch": "res.fhdr(Content-Type)",
            "operator": "regex",
            "values": [
              "^text/html(?:[ \\t]*;|[ \\t]*$)"
            ],
            "ignore_case": true
          },
          "actions": [
            {
              "type": "set_if_missing",
              "name": "Cache-Control",
              "value": "no-cache"
            }
          ],
          "stop": false
        }
      ]
    },
    {
      "id": "public-api-ttl",
      "category": "cache",
      "titleKey": "policyPresetPublicApiTtl",
      "descriptionKey": "policyPresetPublicApiTtlDescription",
      "noteKey": "policyPresetPublicApiTtlNote",
      "rules": [
        {
          "nameKey": "policyPresetPublicApiTtl",
          "enabled": false,
          "stage": "backend_response",
          "when": {
            "all": [
              {
                "fetch": "path",
                "operator": "regex",
                "values": [
                  "^/api/public(?:/|$)"
                ],
                "ignore_case": false
              },
              {
                "fetch": "res.fhdr(Cache-Control)",
                "operator": "regex",
                "values": [
                  "(?:^|,)[ \\t]*public[ \\t]*(?:,|$)"
                ],
                "ignore_case": true
              },
              {
                "not": {
                  "fetch": "res.fhdr(Cache-Control)",
                  "operator": "regex",
                  "values": [
                    "(?:^|,)[ \\t]*(?:private|no-store|no-cache)(?:[ \\t]*(?:=|,)|[ \\t]*$)"
                  ],
                  "ignore_case": true
                }
              },
              {
                "not": {
                  "fetch": "res.fhdr(Set-Cookie)",
                  "operator": "exists",
                  "values": [],
                  "ignore_case": false
                }
              }
            ]
          },
          "actions": [
            {
              "type": "set_ttl",
              "seconds": 60
            },
            {
              "type": "set_grace",
              "seconds": 30
            }
          ],
          "stop": false
        }
      ]
    },
    {
      "id": "canonical-host",
      "category": "routing",
      "titleKey": "policyPresetCanonicalHost",
      "descriptionKey": "policyPresetCanonicalHostDescription",
      "noteKey": "policyPresetCanonicalHostNote",
      "rules": [
        {
          "nameKey": "policyPresetCanonicalHost",
          "enabled": false,
          "stage": "request",
          "when": {
            "fetch": "host",
            "operator": "equals",
            "values": [
              "www.example.test"
            ],
            "ignore_case": true
          },
          "actions": [
            {
              "type": "redirect",
              "status": 308,
              "location": "https://example.test%[url]"
            }
          ],
          "stop": false
        }
      ]
    },
    {
      "id": "https-host",
      "category": "routing",
      "titleKey": "policyPresetHttpsHost",
      "descriptionKey": "policyPresetHttpsHostDescription",
      "noteKey": "policyPresetHttpsHostNote",
      "rules": [
        {
          "nameKey": "policyPresetHttpsHost",
          "enabled": false,
          "stage": "request",
          "when": {
            "all": [
              {
                "fetch": "host",
                "operator": "equals",
                "values": [
                  "app.example.test"
                ],
                "ignore_case": true
              },
              {
                "fetch": "ssl_fc",
                "operator": "eq",
                "values": [
                  "0"
                ],
                "ignore_case": false
              }
            ]
          },
          "actions": [
            {
              "type": "redirect",
              "status": 308,
              "location": "https://app.example.test%[url]"
            }
          ],
          "stop": false
        }
      ]
    },
    {
      "id": "strip-prefix",
      "category": "routing",
      "titleKey": "policyPresetStripPrefix",
      "descriptionKey": "policyPresetStripPrefixDescription",
      "noteKey": "policyPresetStripPrefixNote",
      "rules": [
        {
          "nameKey": "policyPresetStripPrefix",
          "enabled": false,
          "stage": "pre_route",
          "when": {
            "fetch": "path",
            "operator": "prefix",
            "values": [
              "/legacy/"
            ],
            "ignore_case": false
          },
          "actions": [
            {
              "type": "set_path",
              "value": "%[path,regsub(^/legacy/,/)]"
            }
          ],
          "stop": false
        }
      ]
    },
    {
      "id": "redirect-prefix",
      "category": "routing",
      "titleKey": "policyPresetRedirectPrefix",
      "descriptionKey": "policyPresetRedirectPrefixDescription",
      "noteKey": "policyPresetRedirectPrefixNote",
      "rules": [
        {
          "nameKey": "policyPresetRedirectPrefix",
          "enabled": false,
          "stage": "request",
          "when": {
            "fetch": "path",
            "operator": "prefix",
            "values": [
              "/docs-old/"
            ],
            "ignore_case": false
          },
          "actions": [
            {
              "type": "redirect",
              "status": 308,
              "location": "%[url,regsub(^/docs-old/,/docs/)]"
            }
          ],
          "stop": false
        }
      ]
    },
    {
      "id": "maintenance",
      "category": "routing",
      "titleKey": "policyPresetMaintenance",
      "descriptionKey": "policyPresetMaintenanceDescription",
      "noteKey": "policyPresetMaintenanceNote",
      "rules": [
        {
          "nameKey": "policyPresetMaintenanceReturn",
          "enabled": false,
          "stage": "request",
          "when": {
            "all": []
          },
          "actions": [
            {
              "type": "set_var",
              "name": "txn.ui_maintenance",
              "value": "1"
            },
            {
              "type": "return",
              "status": 503,
              "body": "Service temporarily unavailable. Please try again later."
            }
          ],
          "stop": false
        },
        {
          "nameKey": "policyPresetMaintenanceRetry",
          "enabled": false,
          "stage": "after_response",
          "when": {
            "all": [
              {
                "fetch": "var(txn.ui_maintenance)",
                "operator": "equals",
                "values": [
                  "1"
                ],
                "ignore_case": false
              },
              {
                "fetch": "status",
                "operator": "eq",
                "values": [
                  "503"
                ],
                "ignore_case": false
              }
            ]
          },
          "actions": [
            {
              "type": "set_if_missing",
              "name": "Retry-After",
              "value": "300"
            }
          ],
          "stop": false
        }
      ]
    },
    {
      "id": "backend-route",
      "category": "routing",
      "titleKey": "policyPresetBackendRoute",
      "descriptionKey": "policyPresetBackendRouteDescription",
      "noteKey": "policyPresetBackendRouteNote",
      "rules": [
        {
          "nameKey": "policyPresetBackendRoute",
          "enabled": false,
          "stage": "request",
          "when": {
            "fetch": "path",
            "operator": "prefix",
            "values": [
              "/api-v2/"
            ],
            "ignore_case": false
          },
          "actions": [
            {
              "type": "use_backend",
              "id": "api-v2"
            }
          ],
          "stop": false
        }
      ]
    },
    {
      "id": "cache-status",
      "category": "diagnostics",
      "titleKey": "policyPresetCacheStatus",
      "descriptionKey": "policyPresetCacheStatusDescription",
      "noteKey": "policyPresetCacheStatusNote",
      "rules": [
        {
          "nameKey": "policyPresetCacheStatus",
          "enabled": true,
          "stage": "after_response",
          "when": {
            "fetch": "cache_status",
            "operator": "exists",
            "values": [],
            "ignore_case": false
          },
          "actions": [
            {
              "type": "set_if_missing",
              "name": "X-Cache",
              "value": "%[cache_status]"
            }
          ],
          "stop": false
        }
      ]
    },
    {
      "id": "request-classification",
      "category": "diagnostics",
      "titleKey": "policyPresetRequestClassification",
      "descriptionKey": "policyPresetRequestClassificationDescription",
      "noteKey": "policyPresetRequestClassificationNote",
      "rules": [
        {
          "nameKey": "policyPresetRequestClassDefault",
          "enabled": false,
          "stage": "request",
          "when": {
            "all": []
          },
          "actions": [
            {
              "type": "set_var",
              "name": "txn.ui_request_class",
              "value": "web"
            }
          ],
          "stop": false
        },
        {
          "nameKey": "policyPresetRequestClassApi",
          "enabled": false,
          "stage": "request",
          "when": {
            "fetch": "path",
            "operator": "prefix",
            "values": [
              "/api/"
            ],
            "ignore_case": false
          },
          "actions": [
            {
              "type": "set_var",
              "name": "txn.ui_request_class",
              "value": "api"
            }
          ],
          "stop": false
        },
        {
          "nameKey": "policyPresetRequestClassResponse",
          "enabled": false,
          "stage": "after_response",
          "when": {
            "fetch": "var(txn.ui_request_class)",
            "operator": "exists",
            "values": [],
            "ignore_case": false
          },
          "actions": [
            {
              "type": "set_header",
              "name": "X-Request-Class",
              "value": "%[var(txn.ui_request_class)]"
            }
          ],
          "stop": false
        }
      ]
    }
  ];
})();
