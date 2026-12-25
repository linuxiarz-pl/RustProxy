mod tests {
    use super::super::{client_with_keepalive, AddressPolicy, ProxyClient};
    use super::*;
    use crate::{balance::Keepalive, config::Backend};
    use axum::body::Body;
    use http::{header, Method, StatusCode, Version};
    use http_body_util::BodyExt;
    use std::sync::atomic::{AtomicUsize, Ordering};
    use tokio::{
        io::{AsyncReadExt, AsyncWriteExt},
        net::{TcpListener, TcpStream},
    };

    /// Raw HTTP/1 origin: answers the n-th request of the process with `reply(n, head)`; an
    /// empty reply closes the connection.
    struct Origin {
        port: u16,
        connections: Arc<AtomicUsize>,
        heads: Arc<Mutex<Vec<String>>>,
    }
    async fn read_head(stream: &mut TcpStream) -> Option<String> {
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            head.push(stream.read_u8().await.ok()?);
        }
        Some(String::from_utf8(head).unwrap())
    }
    async fn origin(
        reply: impl Fn(usize, &str) -> Vec<Vec<u8>> + Send + Sync + 'static,
        close: bool,
    ) -> Origin {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = listener.local_addr().unwrap().port();
        let connections = Arc::new(AtomicUsize::new(0));
        let heads = Arc::new(Mutex::new(Vec::new()));
        let (count, log) = (connections.clone(), heads.clone());
        let reply = Arc::new(reply);
        tokio::spawn(async move {
            loop {
                let (mut stream, _) = listener.accept().await.unwrap();
                count.fetch_add(1, Ordering::SeqCst);
                let (reply, log) = (reply.clone(), log.clone());
                tokio::spawn(async move {
                    while let Some(head) = read_head(&mut stream).await {
                        let index = {
                            let mut log = log.lock().unwrap();
                            log.push(head.clone());
                            log.len() - 1
                        };
                        for part in reply(index, &head) {
                            if stream.write_all(&part).await.is_err() {
                                return;
                            }
                            tokio::time::sleep(Duration::from_millis(5)).await;
                        }
                        if close {
                            return;
                        }
                    }
                });
            }
        });
        Origin {
            port,
            connections,
            heads,
        }
    }
    fn client_for(port: u16, keepalive: Keepalive) -> ProxyClient {
        let backend: Backend = serde_json::from_value(serde_json::json!({
            "id": "inline", "url": format!("http://127.0.0.1:{port}"),
            "protocol": "http1", "allow_private": true
        }))
        .unwrap();
        client_with_keepalive(
            &backend,
            AddressPolicy::new(&backend).unwrap(),
            false,
            &keepalive,
        )
        .unwrap()
    }
    fn request(port: u16, method: Method, body: Body) -> Request<Body> {
        Request::builder()
            .method(method)
            .uri(format!("http://127.0.0.1:{port}/a%20b?x=1"))
            .header(header::HOST, "public.example")
            .header("x-forwarded-proto", "https")
            .body(body)
            .unwrap()
    }
    async fn get(client: &ProxyClient, port: u16) -> (StatusCode, Bytes) {
        let response = client
            .request(request(port, Method::GET, Body::empty()))
            .await
            .unwrap();
        (
            response.status(),
            response.into_body().collect().await.unwrap().to_bytes(),
        )
    }
    fn one(text: &str) -> Vec<Vec<u8>> {
        vec![text.as_bytes().to_vec()]
    }
    async fn settle() {
        tokio::time::sleep(Duration::from_millis(40)).await;
    }

    #[tokio::test]
    async fn sequential_requests_share_one_connection_and_keep_the_wire_format() {
        let origin = origin(
            |_, _| one("HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok"),
            false,
        )
        .await;
        let client = client_for(origin.port, Keepalive::default());
        for _ in 0..20 {
            assert_eq!(
                get(&client, origin.port).await,
                (StatusCode::OK, Bytes::from("ok"))
            );
        }
        assert_eq!(origin.connections.load(Ordering::SeqCst), 1);
        assert_eq!(client.protocol_stats().http1_responses, 20);
        assert_eq!(
            origin.heads.lock().unwrap()[0],
            "GET /a%20b?x=1 HTTP/1.1\r\nHost: public.example\r\nX-Forwarded-Proto: https\r\n\r\n"
        );
    }

    #[tokio::test]
    async fn fragmented_head_and_body_are_reassembled() {
        let origin = origin(
            |_, _| {
                b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\n\r\n0123456789"
                    .chunks(3)
                    .map(<[u8]>::to_vec)
                    .collect()
            },
            false,
        )
        .await;
        let client = client_for(origin.port, Keepalive::default());
        for _ in 0..3 {
            assert_eq!(get(&client, origin.port).await.1, "0123456789");
        }
        assert_eq!(origin.connections.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn chunked_body_with_trailers_reuses_the_connection() {
        let origin = origin(
            |_, _| {
                vec![
                    b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nTrailer: X-Sum\r\n\r\n3\r\nabc\r\n".to_vec(),
                    b"4\r\ndefg\r\n0\r\nX-Sum: 7\r\n\r\n".to_vec(),
                ]
            },
            false,
        )
        .await;
        let client = client_for(origin.port, Keepalive::default());
        for _ in 0..3 {
            let response = client
                .request(request(origin.port, Method::GET, Body::empty()))
                .await
                .unwrap();
            assert_eq!(response.body().size_hint().exact(), None);
            let collected = response.into_body().collect().await.unwrap();
            assert_eq!(collected.trailers().unwrap()["x-sum"], "7");
            assert_eq!(collected.to_bytes(), "abcdefg");
        }
        assert_eq!(origin.connections.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn bodyless_responses_and_informational_heads_keep_framing() {
        let origin = origin(
            |_, head| {
                one(if head.starts_with("HEAD") {
                    "HTTP/1.1 200 OK\r\nContent-Length: 999\r\n\r\n"
                } else {
                    "HTTP/1.1 100 Continue\r\n\r\nHTTP/1.1 103 Early Hints\r\nLink: a\r\n\r\nHTTP/1.1 304 Not Modified\r\nETag: \"1\"\r\n\r\n"
                })
            },
            false,
        )
        .await;
        let client = client_for(origin.port, Keepalive::default());
        for method in [Method::HEAD, Method::GET, Method::HEAD, Method::GET] {
            let response = client
                .request(request(origin.port, method.clone(), Body::empty()))
                .await
                .unwrap();
            if method == Method::HEAD {
                assert_eq!(response.headers()[header::CONTENT_LENGTH], "999");
            } else {
                assert_eq!(response.status(), StatusCode::NOT_MODIFIED);
            }
            assert!(response.body().is_end_stream());
        }
        assert_eq!(origin.connections.load(Ordering::SeqCst), 1);
    }

    #[tokio::test]
    async fn close_delimited_and_connection_close_are_not_reused() {
        for reply in [
            "HTTP/1.0 200 OK\r\n\r\nclosed",
            "HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: 6\r\n\r\nclosed",
        ] {
            let origin = origin(move |_, _| one(reply), true).await;
            let client = client_for(origin.port, Keepalive::default());
            for _ in 0..3 {
                assert_eq!(get(&client, origin.port).await.1, "closed");
            }
            assert_eq!(origin.connections.load(Ordering::SeqCst), 3);
        }
    }

    #[tokio::test]
    async fn idle_connection_closed_by_the_backend_is_replaced() {
        // The response allows keep-alive, but the origin closes the socket afterwards.
        let origin = origin(
            |_, _| one("HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok"),
            true,
        )
        .await;
        let client = client_for(origin.port, Keepalive::default());
        for _ in 0..4 {
            assert_eq!(get(&client, origin.port).await.1, "ok");
            settle().await;
        }
        assert_eq!(origin.connections.load(Ordering::SeqCst), 4);
    }

    #[tokio::test]
    async fn unsolicited_bytes_never_reach_the_next_request() {
        let origin = origin(
            |index, _| {
                one(if index == 0 {
                    "HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nokHTTP/1.1 200 OK\r\nContent-Length: 6\r\n\r\npoison"
                } else {
                    "HTTP/1.1 200 OK\r\nContent-Length: 5\r\n\r\nclean"
                })
            },
            false,
        )
        .await;
        let client = client_for(origin.port, Keepalive::default());
        assert_eq!(get(&client, origin.port).await.1, "ok");
        assert_eq!(get(&client, origin.port).await.1, "clean");
        assert_eq!(origin.connections.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn truncated_body_and_closed_connection_are_errors() {
        let truncated = origin(
            |_, _| one("HTTP/1.1 200 OK\r\nContent-Length: 50\r\n\r\nshort"),
            true,
        )
        .await;
        let client = client_for(truncated.port, Keepalive::default());
        let response = client
            .request(request(truncated.port, Method::GET, Body::empty()))
            .await
            .unwrap();
        assert_eq!(response.body().size_hint().exact(), Some(50));
        assert!(response.into_body().collect().await.is_err());

        let silent = origin(|_, _| Vec::new(), true).await;
        let client = client_for(silent.port, Keepalive::default());
        let error = client
            .request(request(silent.port, Method::GET, Body::empty()))
            .await
            .unwrap_err();
        assert!(!error.is_connect());
        assert_eq!(error.to_string(), "client error (SendRequest)");
        assert!(std::error::Error::source(&error).is_some());
    }

    #[tokio::test]
    async fn refused_and_forbidden_addresses_are_connect_errors() {
        let port = {
            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            listener.local_addr().unwrap().port()
        };
        let error = client_for(port, Keepalive::default())
            .request(request(port, Method::GET, Body::empty()))
            .await
            .unwrap_err();
        assert!(error.is_connect());
        assert_eq!(error.to_string(), "client error (Connect)");

        let backend: Backend = serde_json::from_value(serde_json::json!({
            "id": "private", "url": format!("http://127.0.0.1:{port}"), "protocol": "http1"
        }))
        .unwrap();
        let client = client_with_keepalive(
            &backend,
            AddressPolicy::new(&backend).unwrap(),
            false,
            &Keepalive::default(),
        )
        .unwrap();
        assert!(client
            .request(request(port, Method::GET, Body::empty()))
            .await
            .unwrap_err()
            .is_connect());
    }

    #[tokio::test(flavor = "multi_thread", worker_threads = 4)]
    async fn concurrent_large_bodies_stay_intact_and_idle_pool_is_bounded() {
        let origin = origin(
            |_, _| {
                let mut reply = b"HTTP/1.1 200 OK\r\nContent-Length: 1500000\r\n\r\n".to_vec();
                reply.extend((0..1_500_000u32).map(|i| (i % 251) as u8));
                vec![reply]
            },
            false,
        )
        .await;
        let client = client_for(
            origin.port,
            Keepalive {
                max_idle_per_host: 3,
                ..Default::default()
            },
        );
        let mut tasks = tokio::task::JoinSet::new();
        for _ in 0..12 {
            let (client, port) = (client.clone(), origin.port);
            tasks.spawn(async move {
                for _ in 0..4 {
                    let body = get(&client, port).await.1;
                    assert_eq!(body.len(), 1_500_000);
                    assert!(body
                        .iter()
                        .enumerate()
                        .all(|(i, b)| *b == (i as u32 % 251) as u8));
                }
            });
        }
        while let Some(result) = tasks.join_next().await {
            result.unwrap();
        }
        let pool = client.inline_pool().unwrap();
        assert!(
            (1..=3).contains(&pool.idle_count()),
            "{}",
            pool.idle_count()
        );
    }

    /// Small reads would cost several times as many system calls.
    #[tokio::test]
    async fn large_bodies_are_read_in_large_parts() {
        const LENGTH: usize = 4 * 1024 * 1024;
        let origin = origin(
            |_, _| {
                let mut reply = format!("HTTP/1.1 200 OK\r\ncontent-length: {LENGTH}\r\n\r\n").into_bytes();
                reply.resize(reply.len() + LENGTH, b'x');
                vec![reply]
            },
            false,
        )
        .await;
        let client = client_for(origin.port, Keepalive::default());
        // The second request starts with a buffer that was used before.
        for _ in 0..2 {
            let response = client
                .request(request(origin.port, Method::GET, Body::empty()))
                .await
                .unwrap();
            let mut body = response.into_body();
            let (mut length, mut largest) = (0, 0);
            while let Some(frame) = body.frame().await {
                let data = frame.unwrap().into_data().unwrap();
                length += data.len();
                largest = largest.max(data.len());
                // The data is gone before the next read, as after a write to the client.
                drop(data);
                tokio::time::sleep(Duration::from_micros(50)).await;
            }
            assert_eq!(length, LENGTH);
            assert!(largest > MAX_READ / 2, "largest read: {largest}");
        }
    }

    #[tokio::test]
    async fn abandoned_body_closes_its_connection() {
        let origin = origin(
            |_, _| {
                vec![
                    b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\nabc".to_vec(),
                    b"defghi".to_vec(),
                ]
            },
            false,
        )
        .await;
        let client = client_for(origin.port, Keepalive::default());
        drop(
            client
                .request(request(origin.port, Method::GET, Body::empty()))
                .await
                .unwrap(),
        );
        assert_eq!(client.inline_pool().unwrap().idle_count(), 0);
        assert_eq!(get(&client, origin.port).await.1, "abcdefghi");
        assert_eq!(origin.connections.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn idle_timeout_and_backend_close_empty_the_pool_without_traffic() {
        let open = origin(
            |_, _| one("HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok"),
            false,
        )
        .await;
        let client = client_for(
            open.port,
            Keepalive {
                idle_timeout_seconds: 1,
                ..Default::default()
            },
        );
        get(&client, open.port).await;
        let closing = origin(
            |_, _| one("HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok"),
            true,
        )
        .await;
        let closed = client_for(closing.port, Keepalive::default());
        get(&closed, closing.port).await;
        assert_eq!(client.inline_pool().unwrap().idle_count(), 1);
        tokio::time::sleep(Duration::from_millis(2_300)).await;
        assert_eq!(client.inline_pool().unwrap().idle_count(), 0);
        assert_eq!(closed.inline_pool().unwrap().idle_count(), 0);
        // The reaper starts again with the next idle connection.
        get(&client, open.port).await;
        assert_eq!(client.inline_pool().unwrap().idle_count(), 1);
    }

    #[tokio::test]
    async fn uploads_use_the_pooled_client() {
        let origin = origin(
            |_, _| one("HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok"),
            true,
        )
        .await;
        let client = client_for(origin.port, Keepalive::default());
        let response = client
            .request(request(origin.port, Method::POST, Body::from("data")))
            .await
            .unwrap();
        assert!(matches!(response.body(), UpstreamBody::Pooled(_)));
        assert_eq!(client.inline_pool().unwrap().idle_count(), 0);
    }

    #[tokio::test]
    async fn rotation_drops_the_previous_generation() {
        let origin = origin(
            |_, _| one("HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok"),
            false,
        )
        .await;
        let client = client_for(
            origin.port,
            Keepalive {
                pool_recycle_requests: 2,
                ..Default::default()
            },
        );
        for _ in 0..4 {
            assert_eq!(get(&client, origin.port).await.1, "ok");
        }
        assert_eq!(client.rotation_stats().rotations, 1);
        assert_eq!(origin.connections.load(Ordering::SeqCst), 2);
    }

    #[tokio::test]
    async fn http10_keep_alive_version_is_preserved() {
        let origin = origin(
            |_, _| one("HTTP/1.0 200 OK\r\nConnection: keep-alive\r\nContent-Length: 2\r\n\r\nok"),
            false,
        )
        .await;
        let client = client_for(origin.port, Keepalive::default());
        let response = client
            .request(request(origin.port, Method::GET, Body::empty()))
            .await
            .unwrap();
        assert_eq!(response.version(), Version::HTTP_10);
    }

    /// More connections than the limit stay open under load and are closed when they are unused.
    #[tokio::test]
    async fn surplus_connections_are_closed_when_unused() {
        let origin = origin(
            |_, _| one("HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok"),
            false,
        )
        .await;
        let client = client_for(origin.port, Keepalive::default());
        let pool = client.inline_pool().unwrap();
        for _ in 0..2 {
            let mut responses = Vec::new();
            for _ in 0..70 {
                responses.push(
                    client
                        .request(request(origin.port, Method::GET, Body::empty()))
                        .await
                        .unwrap(),
                );
            }
            drop(responses);
        }
        assert_eq!(pool.idle_count(), 0, "unread bodies close their connections");
        let mut taken = Vec::new();
        for _ in 0..70 {
            taken.push(pool.connect().await.unwrap());
        }
        for connection in taken {
            pool.checkin(connection);
        }
        assert_eq!(pool.idle_count(), 70);
        tokio::time::sleep(Duration::from_millis(2_300)).await;
        assert_eq!(pool.idle_count(), 64);
    }

    #[tokio::test]
    async fn every_place_reuses_its_own_connections_first() {
        use crate::server::workers::pretend;
        let origin = origin(
            |_, _| one("HTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok"),
            false,
        )
        .await;
        let model = client_for(origin.port, Keepalive::default());
        let model = model.inline_pool().unwrap();
        let pool = InlinePool::with_places(
            model.connector.clone(),
            65_536,
            Duration::from_secs(30),
            3,
            3,
        );
        for place in [1, 2] {
            pretend(place);
            assert!(pool.checkout().is_none(), "used a moment ago elsewhere");
            let connection = pool.connect().await.unwrap();
            assert_eq!(connection.home, place);
            pool.checkin(connection);
        }
        let own = pool.checkout().unwrap();
        assert_eq!(own.home, 2);
        assert!(pool.checkout().is_none());
        pool.checkin(own);
        tokio::time::sleep(UNUSED + Duration::from_millis(50)).await;
        pretend(0);
        let other = pool.checkout().unwrap();
        assert_eq!(other.home, 1, "an unused one is better than a new one");
        pool.checkin(other);
        assert_eq!((pool.place(1).len(), pool.place(2).len()), (1, 1));
        // The limit counts all places.
        for _ in 0..3 {
            let connection = pool.connect().await.unwrap();
            pool.checkin(connection);
        }
        assert_eq!(pool.idle_count(), 3);
    }
}
