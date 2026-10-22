mod h3_navigation_tests {
    use super::*;

    #[tokio::test]
    async fn h3_bodyless_get_and_head_are_normalized_for_http1_navigation() {
        use bytes::Bytes;
        for method in [Method::GET, Method::HEAD] {
            let stream = futures_util::stream::empty::<Result<Bytes, std::io::Error>>();
            let mut request = Request::builder()
                .method(method.clone())
                .version(Version::HTTP_3)
                .uri("https://rp.example.test/")
                .body(Body::from_stream(stream))
                .unwrap();
            assert_eq!(request.body().size_hint().exact(), None);
            normalize_h3_h1_unknown_body(&mut request, Version::HTTP_11)
                .await
                .unwrap();
            assert!(request.body().is_end_stream(), "{method}");
            assert_eq!(request.body().size_hint().exact(), Some(0), "{method}");
        }
    }

    #[tokio::test]
    async fn h3_get_with_payload_retains_payload_for_http1_upstream() {
        use bytes::Bytes;
        let stream = futures_util::stream::iter([Ok::<_, std::io::Error>(Bytes::from_static(
            b"unexpected-but-valid",
        ))]);
        let mut request = Request::builder()
            .method(Method::GET)
            .version(Version::HTTP_3)
            .uri("https://rp.example.test/")
            .body(Body::from_stream(stream))
            .unwrap();
        normalize_h3_h1_unknown_body(&mut request, Version::HTTP_11)
            .await
            .unwrap();
        let body = request.into_body().collect().await.unwrap().to_bytes();
        assert_eq!(body, Bytes::from_static(b"unexpected-but-valid"));
    }

    #[tokio::test]
    async fn h3_stalled_cache_probe_bypasses_without_blocking_navigation() {
        use bytes::Bytes;
        let stream = futures_util::stream::pending::<Result<Bytes, std::io::Error>>();
        let mut request = Request::builder()
            .method(Method::GET)
            .version(Version::HTTP_3)
            .uri("https://rp.example.test/")
            .body(Body::from_stream(stream))
            .unwrap();
        let empty = tokio::time::timeout(
            std::time::Duration::from_millis(750),
            empty_for_cache(&mut request),
        )
        .await
        .expect("bounded cache preflight")
        .unwrap();
        assert!(!empty, "unknown body is not cacheable");
        assert_eq!(request.body().size_hint().exact(), None);
    }

    #[tokio::test]
    async fn h3_cache_probe_replays_nonempty_get_without_dropping_bytes() {
        use bytes::Bytes;
        let stream =
            futures_util::stream::iter([Ok::<_, std::io::Error>(Bytes::from_static(b"intact"))]);
        let mut request = Request::builder()
            .method(Method::GET)
            .version(Version::HTTP_3)
            .uri("https://rp.example.test/")
            .body(Body::from_stream(stream))
            .unwrap();
        assert!(!empty_for_cache(&mut request).await.unwrap());
        assert_eq!(
            request.into_body().collect().await.unwrap().to_bytes(),
            Bytes::from_static(b"intact")
        );
    }

    #[tokio::test]
    async fn h3_stalled_empty_get_does_not_block_navigation() {
        use bytes::Bytes;
        let stream = futures_util::stream::pending::<Result<Bytes, std::io::Error>>();
        let mut request = Request::builder()
            .method(Method::GET)
            .version(Version::HTTP_3)
            .uri("https://rp.example.test/")
            .body(Body::from_stream(stream))
            .unwrap();
        tokio::time::timeout(
            std::time::Duration::from_millis(750),
            normalize_h3_h1_unknown_body(&mut request, Version::HTTP_11),
        )
        .await
        .expect("bounded GET probe")
        .unwrap();
        assert_eq!(request.body().size_hint().exact(), None);
    }
}
