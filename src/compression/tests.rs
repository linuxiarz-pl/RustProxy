mod tests {
    use super::*;
    use http_body_util::BodyExt;

    fn response() -> Response {
        let mut response =
            Response::new(Body::from("RustProxy compressible payload. ".repeat(500)));
        response
            .headers_mut()
            .insert("content-type", "text/plain".parse().unwrap());
        response
            .headers_mut()
            .insert("etag", "\"origin\"".parse().unwrap());
        response
    }

    #[test]
    fn defaults_enable_modern_compression_without_deflate() {
        let settings = Settings::default();
        assert!(settings.zstd);
        assert!(settings.br);
        assert!(settings.gzip);
        assert!(!settings.deflate);
        assert!(settings.enabled());
    }

    #[tokio::test]
    async fn narrowed_request_headers_preserve_encoding_and_skip_decisions() {
        for accept in ["gzip", "br;q=0.8, gzip;q=0.5", "zstd", "identity", "*;q=0"] {
            for method in [Method::GET, Method::HEAD, Method::POST] {
                for skip in [None, Some("range"), Some("cache-control")] {
                    let mut headers = HeaderMap::new();
                    headers.append("accept-encoding", accept.parse().unwrap());
                    headers.append("accept-encoding", "deflate;q=0".parse().unwrap());
                    headers.append("cache-control", "max-age=0".parse().unwrap());
                    if let Some(name) = skip {
                        headers.append(
                            name,
                            if name == "range" {
                                "bytes=0-3"
                            } else {
                                "no-transform"
                            }
                            .parse()
                            .unwrap(),
                        );
                    }
                    headers.insert("cookie", "session=private".parse().unwrap());
                    headers.insert("authorization", "Bearer test".parse().unwrap());
                    headers.insert("x-large-custom", "x".repeat(4096).parse().unwrap());
                    let selected = request_headers(&headers);
                    for name in ["accept-encoding", "range", "cache-control"] {
                        assert_eq!(
                            headers.get_all(name).iter().collect::<Vec<_>>(),
                            selected.get_all(name).iter().collect::<Vec<_>>()
                        );
                    }
                    assert!(!selected.contains_key("cookie"));
                    assert!(!selected.contains_key("authorization"));
                    let full = encode(response(), &headers, &method, &Settings::default()).await;
                    let narrow = encode(response(), &selected, &method, &Settings::default()).await;
                    assert_eq!(full.status(), narrow.status());
                    assert_eq!(full.headers(), narrow.headers());
                    assert_eq!(
                        full.into_body().collect().await.unwrap().to_bytes(),
                        narrow.into_body().collect().await.unwrap().to_bytes()
                    );
                }
            }
        }
        assert!(request_headers(&HeaderMap::new()).is_empty());
    }

    #[test]
    fn unaccepted_codecs_cannot_be_reenabled_by_scoped_overrides() {
        let global = Settings::default();
        let force_on = Overrides {
            enabled: Some(true),
            ..Default::default()
        };
        for offer in ["identity", "gzip;q=0, br;q=0, zstd;q=0", "deflate", "*;q=0"] {
            let mut headers = HeaderMap::new();
            headers.insert("accept-encoding", offer.parse().unwrap());
            assert!(preferred_encoding(&headers, &global).is_none());
            let effective = force_on.resolve(&global, &global);
            assert!(preferred_encoding(&headers, &effective).is_none());
        }
    }

    #[test]
    fn scoped_codec_overrides_keep_global_codecs_authoritative() {
        let global = Settings::default();
        assert!(!global.scoped(false).enabled());

        let inherited = global.clone();
        let selective = Overrides {
            gzip: Some(false),
            br: Some(true),
            zstd: Some(false),
            deflate: Some(true),
            ..Default::default()
        }
        .resolve(&global, &inherited);
        assert!(!selective.gzip);
        assert!(selective.br);
        assert!(!selective.zstd);
        assert!(
            !selective.deflate,
            "a scope cannot enable a globally disabled codec"
        );

        let disabled = Overrides {
            enabled: Some(false),
            ..Default::default()
        }
        .resolve(&global, &inherited);
        assert!(!disabled.enabled());

        let parent_disabled = global.scoped(false);
        let reenabled = Overrides {
            enabled: Some(true),
            gzip: Some(false),
            ..Default::default()
        }
        .resolve(&global, &parent_disabled);
        assert!(reenabled.zstd && reenabled.br);
        assert!(!reenabled.gzip);
        assert_eq!(reenabled.min_bytes, global.min_bytes);
    }

    #[tokio::test]
    async fn large_thresholds_do_not_truncate_or_panic() {
        let mut h = HeaderMap::new();
        h.insert("accept-encoding", "gzip".parse().unwrap());
        for threshold in [65_535, 65_536, 1_048_576] {
            let settings = Settings {
                gzip: true,
                br: false,
                zstd: false,
                deflate: false,
                min_bytes: threshold,
            };
            settings.validate().unwrap();
            for (size, expected) in [(threshold - 1, false), (threshold, true)] {
                let mut r = Response::new(Body::from("a".repeat(size as usize)));
                r.headers_mut()
                    .insert("content-type", "text/plain".parse().unwrap());
                assert_eq!(
                    encode(r, &h, &Method::GET, &settings)
                        .await
                        .headers()
                        .contains_key("content-encoding"),
                    expected,
                    "threshold={threshold}, size={size}"
                );
            }
        }
    }

    #[tokio::test]
    async fn negotiation_and_body_streaming_support_each_codec() {
        let settings = Settings {
            gzip: true,
            br: true,
            zstd: true,
            deflate: true,
            ..Default::default()
        };
        for encoding in ["gzip", "br", "zstd", "deflate"] {
            let mut headers = HeaderMap::new();
            headers.insert("accept-encoding", encoding.parse().unwrap());
            let response = encode(response(), &headers, &Method::GET, &settings).await;
            assert_eq!(response.headers()["content-encoding"], encoding);
            let expected = match encoding {
                "gzip" => AppliedEncoding::Gzip,
                "br" => AppliedEncoding::Brotli,
                "zstd" => AppliedEncoding::Zstd,
                "deflate" => AppliedEncoding::Deflate,
                _ => unreachable!(),
            };
            assert_eq!(
                response.extensions().get::<AppliedEncoding>().copied(),
                Some(expected)
            );
            assert_eq!(response.headers()["etag"], "W/\"origin\"");
            assert!(response
                .headers()
                .get_all("vary")
                .iter()
                .any(|v| v.to_str().unwrap().contains("accept-encoding")));
            assert!(
                response
                    .into_body()
                    .collect()
                    .await
                    .unwrap()
                    .to_bytes()
                    .len()
                    < 1000
            );
        }
    }

    #[tokio::test]
    async fn equal_quality_uses_zstd_then_br_then_gzip_then_deflate() {
        let settings = Settings {
            gzip: true,
            br: true,
            zstd: true,
            deflate: true,
            ..Default::default()
        };
        let cases = [
            ("gzip, br, zstd, deflate", "zstd"),
            ("gzip, br, deflate", "br"),
            ("gzip, deflate", "gzip"),
            ("deflate", "deflate"),
            ("*", "zstd"),
        ];
        for (accept, expected) in cases {
            let mut headers = HeaderMap::new();
            headers.insert("accept-encoding", accept.parse().unwrap());
            let response = encode(response(), &headers, &Method::GET, &settings).await;
            assert_eq!(response.headers()["content-encoding"], expected, "{accept}");
        }
    }

    #[tokio::test]
    async fn quality_weights_win_before_server_priority() {
        let settings = Settings {
            gzip: true,
            br: true,
            zstd: true,
            deflate: true,
            ..Default::default()
        };
        let cases = [
            ("gzip;q=1, br;q=.9, zstd;q=.8", "gzip"),
            ("gzip;q=.6, br;q=.9, zstd;q=.8", "br"),
            ("gzip;q=.6, br;q=.8, zstd;q=.9", "zstd"),
            ("gzip;q=0, br;q=0, zstd;q=0, deflate;q=1", "deflate"),
        ];
        for (accept, expected) in cases {
            let mut headers = HeaderMap::new();
            headers.insert("accept-encoding", accept.parse().unwrap());
            let response = encode(response(), &headers, &Method::GET, &settings).await;
            assert_eq!(response.headers()["content-encoding"], expected, "{accept}");
        }

        let mut headers = HeaderMap::new();
        headers.insert(
            "accept-encoding",
            "gzip;q=0, br;q=0, zstd;q=0, deflate;q=0, identity;q=1"
                .parse()
                .unwrap(),
        );
        assert!(!encode(response(), &headers, &Method::GET, &settings)
            .await
            .headers()
            .contains_key("content-encoding"));
    }

    #[tokio::test]
    async fn cookies_authorization_and_private_cache_policy_do_not_disable_compression() {
        let settings = Settings {
            gzip: true,
            br: false,
            zstd: false,
            deflate: false,
            ..Default::default()
        };
        let mut headers = HeaderMap::new();
        headers.insert("accept-encoding", "gzip".parse().unwrap());
        headers.insert("cookie", "session=secret".parse().unwrap());
        headers.insert("authorization", "Bearer secret".parse().unwrap());
        let mut dynamic = response();
        dynamic
            .headers_mut()
            .insert("set-cookie", "session=next; HttpOnly".parse().unwrap());
        dynamic
            .headers_mut()
            .insert("cache-control", "private, no-store".parse().unwrap());
        let encoded = encode(dynamic, &headers, &Method::GET, &settings).await;
        assert_eq!(encoded.headers()["content-encoding"], "gzip");
    }

    #[tokio::test]
    async fn age_header_survives_downstream_compression() {
        let settings = Settings {
            gzip: true,
            br: false,
            zstd: false,
            deflate: false,
            ..Default::default()
        };
        let mut headers = HeaderMap::new();
        headers.insert("accept-encoding", "gzip".parse().unwrap());
        let mut cached = response();
        cached.headers_mut().insert("age", "37".parse().unwrap());

        let encoded = encode(cached, &headers, &Method::GET, &settings).await;
        assert_eq!(encoded.headers()["content-encoding"], "gzip");
        assert_eq!(encoded.headers()["age"], "37");
    }

    #[tokio::test]
    async fn existing_content_encoding_is_never_recompressed() {
        let settings = Settings::default();
        let mut headers = HeaderMap::new();
        headers.insert("accept-encoding", "zstd, br, gzip".parse().unwrap());
        let mut upstream = response();
        upstream
            .headers_mut()
            .insert("content-encoding", "gzip".parse().unwrap());
        let encoded = encode(upstream, &headers, &Method::GET, &settings).await;
        assert_eq!(encoded.headers()["content-encoding"], "gzip");
        assert!(encoded.extensions().get::<AppliedEncoding>().is_none());
    }

    #[tokio::test]
    async fn no_transform_range_and_sse_are_not_compressed() {
        let settings = Settings {
            gzip: true,
            br: false,
            zstd: false,
            deflate: false,
            ..Default::default()
        };
        let mut headers = HeaderMap::new();
        headers.insert("accept-encoding", "gzip".parse().unwrap());

        let mut ranged = headers.clone();
        ranged.insert("range", "bytes=0-99".parse().unwrap());
        assert!(!encode(response(), &ranged, &Method::GET, &settings)
            .await
            .headers()
            .contains_key("content-encoding"));

        let mut no_transform_request = headers.clone();
        no_transform_request.insert("cache-control", "no-transform".parse().unwrap());
        assert!(
            !encode(response(), &no_transform_request, &Method::GET, &settings)
                .await
                .headers()
                .contains_key("content-encoding")
        );

        let mut no_transform_response = response();
        no_transform_response
            .headers_mut()
            .insert("cache-control", "public, no-transform".parse().unwrap());
        assert!(
            !encode(no_transform_response, &headers, &Method::GET, &settings)
                .await
                .headers()
                .contains_key("content-encoding")
        );

        let mut sse = response();
        sse.headers_mut()
            .insert("content-type", "text/event-stream".parse().unwrap());
        assert!(!encode(sse, &headers, &Method::GET, &settings)
            .await
            .headers()
            .contains_key("content-encoding"));
    }
}
