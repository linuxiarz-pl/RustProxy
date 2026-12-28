mod tests {
    use super::*;
    use crate::{
        auth::Auth,
        config::{self, Config, ValidationPolicy},
        db::Store,
        logging::LogEntry,
    };
    use std::collections::BTreeMap;
    use tempfile::TempDir;
    use tokio::{
        io::AsyncReadExt,
        net::{TcpListener, TcpStream},
    };

    type Replies = Arc<Mutex<Vec<u8>>>;

    /// Real listener and raw origin. Every request can be sent through both paths: a preceding
    /// OPTIONS request moves a connection to the general path.
    struct Fixture {
        app: Arc<App>,
        address: SocketAddr,
        reply: Replies,
        /// Request heads seen by the origin.
        heads: Arc<Mutex<Vec<String>>>,
        logs: tokio::sync::broadcast::Receiver<LogEntry>,
        _directory: TempDir,
    }
    impl Fixture {
        async fn new(vhost: serde_json::Value) -> Self {
            Self::with_config(vhost, serde_json::json!({})).await
        }
        async fn with_config(vhost: serde_json::Value, extra: serde_json::Value) -> Self {
            let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let origin_port = origin.local_addr().unwrap().port();
            let reply: Replies = Arc::default();
            let heads: Arc<Mutex<Vec<String>>> = Arc::default();
            tokio::spawn(run_origin(origin, reply.clone(), heads.clone()));

            let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let address = listener.local_addr().unwrap();
            let mut base = serde_json::json!({
                "vhosts": [{
                    "id": "app", "frontend": {"hosts": ["app.test"], "listener_ids": ["http"]},
                    "backends": [{"id": "one", "allow_private": true,
                                  "url": format!("http://127.0.0.1:{origin_port}")}],
                    "load_balancing": {"health_check": {"mode": "off"}},
                    "cache": {"enabled": false}
                }],
                "cache": {"enabled": false},
                "geoip_updates": {"enabled": false},
                "listeners": {"endpoints": [{"id": "http", "name": "http", "enabled": true,
                    "binding": {"address": address.to_string(), "tls": false, "http2": false,
                                "proxy_protocol": extra.get("proxy_protocol").is_some()}}]}
            });
            merge(&mut base["vhosts"][0], vhost);
            merge(&mut base, extra);
            let config: Config = serde_json::from_value(base).unwrap();
            let directory = TempDir::new().unwrap();
            let policy = ValidationPolicy {
                tls_addr: None,
                cert_dir: None,
                data_dir: None,
                proxy_addr: address,
                admin_addr: "127.0.0.1:9090".parse().unwrap(),
            };
            let store = Store::open(&directory.path().join("db"), &config)
                .await
                .unwrap();
            let auth = Auth::new(store.clone(), directory.path().to_owned())
                .await
                .unwrap();
            let snapshot = config::compile(config, 0, &policy).unwrap();
            let app = App::new(
                store,
                snapshot,
                policy,
                auth,
                32,
                Duration::from_secs(2),
                Duration::from_secs(2),
                Duration::from_secs(30),
            );
            tokio::spawn(crate::server::serve_frontend(
                listener,
                router(app.clone()),
                app.shutdown.clone(),
                Arc::new(tokio::sync::Semaphore::new(64)),
                Duration::from_secs(1),
                app.metrics.clone(),
                None,
                true,
                Some(app.clone()),
            ));
            let logs = app.logs.subscribe();
            Self {
                app,
                address,
                reply,
                heads,
                logs,
                _directory: directory,
            }
        }

        fn origin_replies(&self, reply: &[u8]) {
            *self.reply.lock().unwrap() = reply.to_vec();
            self.heads.lock().unwrap().clear();
        }

        /// Sends `request` on a new connection and returns the answer, the heads the origin
        /// received, the log entry and the number of requests served by the short path.
        async fn send(&mut self, request: &[u8], general: bool) -> Observed {
            let mut stream = TcpStream::connect(self.address).await.unwrap();
            if general {
                let reply = std::mem::replace(
                    &mut *self.reply.lock().unwrap(),
                    b"HTTP/1.1 204 No Content\r\n\r\n".to_vec(),
                );
                stream
                    .write_all(b"OPTIONS /warm HTTP/1.1\r\nHost: app.test\r\n\r\n")
                    .await
                    .unwrap();
                assert!(read_answer(&mut stream, false).await.head.contains("204"));
                *self.reply.lock().unwrap() = reply;
                self.heads.lock().unwrap().clear();
                self.log().await;
            }
            let before = SERVED.get();
            stream.write_all(request).await.unwrap();
            let answer = read_answer(&mut stream, request.starts_with(b"HEAD")).await;
            let log = self.log().await;
            let observed = Observed {
                answer,
                heads: self
                    .heads
                    .lock()
                    .unwrap()
                    .iter()
                    .map(|head| normalize(head))
                    .collect(),
                log,
                short: SERVED.get() - before,
            };
            assert_eq!(self.app.metrics.active.load(Ordering::Relaxed), 0);
            observed
        }

        async fn log(&mut self) -> BTreeMap<String, serde_json::Value> {
            let entry = tokio::time::timeout(Duration::from_secs(5), async {
                loop {
                    let entry = self.logs.recv().await.unwrap();
                    if entry.event == "request" {
                        break entry;
                    }
                }
            })
            .await
            .expect("request log entry");
            let serde_json::Value::Object(fields) = serde_json::to_value(&entry).unwrap() else {
                panic!("log entry is an object");
            };
            fields
                .into_iter()
                .filter(|(name, _)| {
                    !matches!(
                        name.as_str(),
                        "id" | "request_id" | "time_ms" | "duration_ms"
                    )
                })
                .map(|(name, value)| {
                    match value.as_str().and_then(|text| {
                        // The two transports name the same failure by different types.
                        let text = text.split("; debug=").next()?;
                        let (start, rest) = text.split_once("elapsed_ms=")?;
                        Some(format!(
                            "{start}{}",
                            rest.trim_start_matches(|c: char| c.is_ascii_digit())
                        ))
                    }) {
                        Some(text) => (name, text.into()),
                        None => (name, value),
                    }
                })
                .collect()
        }

        /// Both paths must produce the same answer, origin request, log entry and counters.
        async fn same(&mut self, name: &str, request: &str, reply: &[u8]) -> Observed {
            self.origin_replies(reply);
            let start = self.counters();
            let general = self.send(request.as_bytes(), true).await;
            let middle = self.counters();
            self.origin_replies(reply);
            let short = self.send(request.as_bytes(), false).await;
            let end = self.counters();
            assert_eq!(general.short, 0, "{name}: reference request");
            // Hyper repeats the HTTP/1.0 of a backend; this path always names its own version.
            let versionless = |answer: &Answer| Answer {
                head: answer.head.replacen("HTTP/1.0 ", "HTTP/1.1 ", 1),
                ..answer.clone()
            };
            assert_eq!(
                versionless(&general.answer),
                versionless(&short.answer),
                "{name}: answer"
            );
            assert_eq!(general.heads, short.heads, "{name}: origin request");
            assert_eq!(general.log, short.log, "{name}: log entry");
            // The reference connection made one more request (the OPTIONS one).
            for (name_of, value) in &end {
                let general = middle[name_of] - start[name_of];
                let warm = u64::from(matches!(
                    *name_of,
                    "requests"
                        | "http1"
                        | "completed"
                        | "vhost"
                        | "vhost_completed"
                        | "backend"
                        | "status_2xx"
                        | "bypasses"
                ));
                assert_eq!(general - warm, value - middle[name_of], "{name}: {name_of}");
            }
            short
        }

        fn counters(&self) -> BTreeMap<&'static str, u64> {
            let snapshot = self.app.config.load();
            let vhost = snapshot.vhost_metrics["app"].clone();
            let backend = &snapshot.pools[0].members[0].state;
            let metrics = &self.app.metrics;
            [
                ("requests", &metrics.requests),
                ("http1", &metrics.http1_requests),
                ("completed", &metrics.completed),
                ("errors", &metrics.errors),
                ("status_2xx", &metrics.status_2xx),
                ("status_5xx", &metrics.status_5xx),
                ("bytes_in", &metrics.bytes_in),
                ("bytes_out", &metrics.bytes_out),
                ("backend_bytes_in", &backend.bytes_in),
                ("vhost", &vhost.requests),
                ("vhost_completed", &vhost.completed),
                ("vhost_bytes", &vhost.bytes_out),
                ("backend", &backend.requests),
                ("backend_errors", &backend.errors),
                ("backend_bytes", &backend.bytes_out),
            ]
            .into_iter()
            .map(|(name, value)| (name, value.load(Ordering::Relaxed)))
            .collect()
        }
    }

    fn merge(target: &mut serde_json::Value, extra: serde_json::Value) {
        match (target, extra) {
            (serde_json::Value::Object(target), serde_json::Value::Object(extra)) => {
                for (key, value) in extra {
                    merge(target.entry(key).or_insert(serde_json::Value::Null), value);
                }
            }
            (target, extra) => *target = extra,
        }
    }

    async fn run_origin(listener: TcpListener, reply: Replies, heads: Arc<Mutex<Vec<String>>>) {
        loop {
            let (mut stream, _) = listener.accept().await.unwrap();
            let (reply, heads) = (reply.clone(), heads.clone());
            tokio::spawn(async move {
                let mut read = Vec::new();
                loop {
                    let mut chunk = [0u8; 4096];
                    let count = stream.read(&mut chunk).await.unwrap_or(0);
                    if count == 0 {
                        return;
                    }
                    read.extend_from_slice(&chunk[..count]);
                    while let Some(end) = read.windows(4).position(|v| v == b"\r\n\r\n") {
                        let mut head: Vec<u8> = read.drain(..end + 4).collect();
                        let length = String::from_utf8_lossy(&head)
                            .to_ascii_lowercase()
                            .split_once("content-length: ")
                            .and_then(|(_, rest)| rest.lines().next()?.parse::<usize>().ok())
                            .unwrap_or(0);
                        while read.len() < length {
                            match stream.read(&mut chunk).await {
                                Ok(count @ 1..) => read.extend_from_slice(&chunk[..count]),
                                _ => return,
                            }
                        }
                        if length > 0 {
                            head.truncate(head.len() - 2);
                            head.extend_from_slice(b"x-test-body: ");
                            head.extend(read.drain(..length));
                            head.extend_from_slice(b"\r\n\r\n");
                        }
                        heads.lock().unwrap().push(String::from_utf8(head).unwrap());
                        let reply = reply.lock().unwrap().clone();
                        if reply == b"silent" {
                            continue;
                        }
                        // `|` separates writes, a final `!` closes the connection.
                        let close = reply.ends_with(b"!");
                        let reply = if close {
                            &reply[..reply.len() - 1]
                        } else {
                            &reply[..]
                        };
                        for part in reply.split(|byte| *byte == b'|') {
                            if stream.write_all(part).await.is_err() {
                                return;
                            }
                            tokio::time::sleep(Duration::from_millis(3)).await;
                        }
                        if close {
                            return;
                        }
                    }
                }
            });
        }
    }

    #[derive(Clone, Debug, PartialEq)]
    struct Answer {
        head: String,
        body: Vec<u8>,
        /// The message ended before its declared length.
        truncated: bool,
        closed: bool,
    }
    struct Observed {
        answer: Answer,
        heads: Vec<String>,
        log: BTreeMap<String, serde_json::Value>,
        short: usize,
    }

    /// Sorted header lines without values that differ between two requests.
    fn normalize(head: &str) -> String {
        let mut lines = head.trim_end().split("\r\n");
        let first = lines.next().unwrap_or("").to_owned();
        let mut rest: Vec<String> = lines
            .map(|line| match line.split_once(": ") {
                Some((name, _))
                    if name.eq_ignore_ascii_case("x-request-id")
                        || name.eq_ignore_ascii_case("date")
                        || name.eq_ignore_ascii_case("x-rustproxy-request-id") =>
                {
                    format!("{name}: *")
                }
                _ => line.to_owned(),
            })
            .collect();
        rest.sort();
        rest.insert(0, first);
        rest.join("\n")
    }

    async fn read_answer(stream: &mut TcpStream, head_request: bool) -> Answer {
        let mut head = Vec::new();
        let limit = Duration::from_secs(8);
        while !head.ends_with(b"\r\n\r\n") {
            match tokio::time::timeout(limit, stream.read_u8())
                .await
                .expect("answer")
            {
                Ok(byte) => head.push(byte),
                Err(_) => {
                    return Answer {
                        head: String::from_utf8(head).unwrap(),
                        body: Vec::new(),
                        truncated: true,
                        closed: true,
                    }
                }
            }
        }
        let head = normalize(&String::from_utf8(head).unwrap());
        let field = |name: &str| {
            head.lines()
                .find_map(|line| line.strip_prefix(name))
                .map(str::to_owned)
        };
        let mut body = Vec::new();
        let mut truncated = false;
        if head_request {
        } else if field("transfer-encoding: ").is_some() {
            loop {
                let mut line = Vec::new();
                while !line.ends_with(b"\r\n") {
                    match stream.read_u8().await {
                        Ok(byte) => line.push(byte),
                        Err(_) => break,
                    }
                }
                let Some(size) = std::str::from_utf8(&line)
                    .ok()
                    .and_then(|text| usize::from_str_radix(text.trim_end(), 16).ok())
                else {
                    truncated = true;
                    break;
                };
                let mut data = vec![0; size + 2];
                if stream.read_exact(&mut data).await.is_err() {
                    truncated = true;
                    break;
                }
                assert!(data.ends_with(b"\r\n"));
                body.extend_from_slice(&data[..size]);
                if size == 0 {
                    break;
                }
            }
        } else if let Some(length) = field("content-length: ") {
            let length: usize = length.parse().unwrap();
            let mut chunk = [0u8; 65_536];
            while body.len() < length {
                let want = chunk.len().min(length - body.len());
                match stream.read(&mut chunk[..want]).await {
                    Ok(0) | Err(_) => {
                        truncated = true;
                        break;
                    }
                    Ok(count) => body.extend_from_slice(&chunk[..count]),
                }
            }
        }
        // An open connection stays silent; a closed one is reported at once.
        let mut byte = [0u8; 1];
        let closed =
            match tokio::time::timeout(Duration::from_millis(30), stream.read(&mut byte)).await {
                Err(_) => false,
                Ok(Ok(0) | Err(_)) => true,
                Ok(Ok(_)) => panic!("unexpected bytes after the answer to {head}"),
            };
        Answer {
            head,
            body,
            truncated,
            closed,
        }
    }

    const GET: &str = "GET /a/b.txt?x=1 HTTP/1.1\r\nHost: app.test\r\nUser-Agent: test\r\n\r\n";
    const OK: &[u8] = b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nContent-Type: text/plain\r\n\r\nok";

    #[tokio::test]
    async fn responses_match_the_general_path() {
        let mut fixture = Fixture::new(serde_json::json!({})).await;
        let mut large = b"HTTP/1.1 200 OK\r\nContent-Length: 300000\r\n\r\n".to_vec();
        large.extend(std::iter::repeat_n(b'x', 300_000));
        let mut chunks = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n".to_vec();
        for _ in 0..40 {
            chunks.extend_from_slice(b"1000\r\n");
            chunks.extend(std::iter::repeat_n(b'y', 4096));
            chunks.extend_from_slice(b"\r\n");
        }
        chunks.extend_from_slice(b"0\r\n\r\n");
        let replies: Vec<(&str, Vec<u8>)> = [
            ("length", OK),
            ("empty", b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n".as_slice()),
            ("own date and server", b"HTTP/1.1 200 OK\r\nDate: Thu, 01 Jan 1970 00:00:00 GMT\r\nServer: origin\r\nContent-Length: 2\r\n\r\nok"),
            ("two parts", b"HTTP/1.1 200 OK\r\nContent-Length: 6\r\n\r\nabc|def"),
            ("split head", b"HTTP/1.1 200 OK\r\nConte|nt-Length: 2\r\n\r|\nok"),
            ("chunked", b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n2;ext=1\r\nde\r\n0\r\n\r\n"),
            ("chunked in parts", b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r|\nab|c\r|\n0|\r\n\r|\n"),
            ("empty chunked", b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n0\r\n\r\n"),
            ("trailers", b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\nTrailer: x-sum\r\n\r\n3\r\nabc\r\n0\r\nx-sum: 1\r\n\r\n"),
            ("length and chunked", b"HTTP/1.1 200 OK\r\nContent-Length: 99\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n0\r\n\r\n"),
            ("close delimited", b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\nto the| end!"),
            ("connection close", b"HTTP/1.1 200 OK\r\nConnection: close\r\nContent-Length: 2\r\n\r\nok!"),
            ("nominated header", b"HTTP/1.1 200 OK\r\nConnection: x-hop\r\nX-Hop: 1\r\nX-Keep: 1\r\nContent-Length: 2\r\n\r\nok"),
            ("no content", b"HTTP/1.1 204 No Content\r\nX-A: 1\r\n\r\n"),
            ("not modified", b"HTTP/1.1 304 Not Modified\r\nETag: \"a\"\r\nContent-Length: 5\r\n\r\n"),
            ("not found", b"HTTP/1.1 404 Not Found\r\nContent-Length: 4\r\n\r\ngone"),
            ("server error", b"HTTP/1.1 500 Internal Server Error\r\nContent-Length: 4\r\n\r\noops"),
            ("own reason", b"HTTP/1.1 299 Strange Thing\r\nContent-Length: 2\r\n\r\nok"),
            ("informational", b"HTTP/1.1 103 Early Hints\r\nLink: </a>\r\n\r\nHTTP/1.1 200 OK\r\nContent-Length: 2\r\n\r\nok"),
            ("cookies", b"HTTP/1.1 200 OK\r\nSet-Cookie: a=1\r\nSet-Cookie: b=2\r\nContent-Length: 2\r\n\r\nok"),
            ("empty header", b"HTTP/1.1 200 OK\r\nX-Empty:\r\nX-Space:   \r\nContent-Length: 2\r\n\r\nok"),
            ("equal lengths", b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nContent-Length: 2\r\n\r\nok"),
            ("HTTP/1.0", b"HTTP/1.0 200 OK\r\nContent-Length: 2\r\n\r\nok!"),
            ("large", &large),
            ("many chunks", &chunks),
        ]
        .into_iter()
        .map(|(name, reply)| (name, reply.to_vec()))
        .collect();
        for (name, reply) in &replies {
            let observed = fixture.same(name, GET, reply).await;
            assert_eq!(observed.short, 1, "{name}: served by the short path");
            assert!(!observed.answer.truncated, "{name}");
        }
        let head = GET.replace("GET", "HEAD");
        for (name, reply) in [
            (
                "length",
                &b"HTTP/1.1 200 OK\r\nContent-Length: 42\r\n\r\n"[..],
            ),
            (
                "not modified",
                b"HTTP/1.1 304 Not Modified\r\nContent-Length: 5\r\n\r\n",
            ),
        ] {
            assert_eq!(fixture.same(name, &head, reply).await.short, 1);
        }
        // axum adds `content-length: 0` when the length is unknown, which is not the length a
        // GET would report (RFC 9110 8.6). The short path sends no length instead.
        for reply in [
            &b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n"[..],
            b"HTTP/1.1 200 OK\r\n\r\n",
        ] {
            fixture.origin_replies(reply);
            let observed = fixture.send(head.as_bytes(), false).await;
            assert_eq!(observed.short, 1);
            assert_eq!(observed.answer.head, "HTTP/1.1 200 OK\ndate: *");
        }
    }

    #[tokio::test]
    async fn backend_failures_match_the_general_path() {
        let mut fixture = Fixture::new(serde_json::json!({
            "proxy_timeouts": {"response_header_timeout_seconds": 1}
        }))
        .await;
        for (name, reply) in [
            ("closed", &b"!"[..]),
            ("garbage", b"nonsense\r\n\r\n!"),
            ("half a head", b"HTTP/1.1 200 OK\r\nContent-!"),
            (
                "bad length",
                b"HTTP/1.1 200 OK\r\nContent-Length: x\r\n\r\n!",
            ),
            (
                "different lengths",
                b"HTTP/1.1 200 OK\r\nContent-Length: 1\r\nContent-Length: 2\r\n\r\nok!",
            ),
            (
                "unsolicited upgrade",
                b"HTTP/1.1 101 Switching Protocols\r\nUpgrade: x\r\nConnection: upgrade\r\n\r\n!",
            ),
            ("header timeout", b"silent"),
        ] {
            let observed = fixture.same(name, GET, reply).await;
            assert_eq!(observed.short, 1, "{name}");
            assert!(observed.log["status"].as_u64().unwrap() >= 500, "{name}");
            assert_eq!(observed.heads.len(), 1, "{name}: the backend is asked once");
        }
        // Failures after the head end the client connection.
        for (name, reply) in [
            (
                "truncated",
                &b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\nabc|!"[..],
            ),
            (
                "truncated chunk",
                b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n9\r\nabc|!",
            ),
            (
                "bad chunk",
                b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n|zz\r\n",
            ),
        ] {
            fixture.origin_replies(reply);
            let general = fixture.send(GET.as_bytes(), true).await;
            fixture.origin_replies(reply);
            let short = fixture.send(GET.as_bytes(), false).await;
            assert_eq!(short.short, 1);
            assert!(general.answer.truncated && short.answer.truncated, "{name}");
            assert!(general.answer.closed && short.answer.closed, "{name}");
            for field in ["status", "outcome", "upstream_status", "backend"] {
                assert_eq!(general.log[field], short.log[field], "{name}: {field}");
            }
        }
    }

    #[tokio::test]
    async fn requests_reach_the_backend_unchanged() {
        let mut fixture = Fixture::new(serde_json::json!({
            "headers": {
                "request": [{"op": "set", "name": "X-Added", "value": "yes"},
                            {"op": "remove", "name": "X-Gone"}],
                "response": [{"op": "set", "name": "X-Seen", "value": "1"}]
            }
        }))
        .await;
        for (name, request) in [
            ("plain", GET.to_owned()),
            ("percent path", GET.replace("/a/b.txt?x=1", "/a%20b/%C4%85?q=%2F&&")),
            ("root", GET.replace("/a/b.txt?x=1", "/")),
            ("bare query", GET.replace("/a/b.txt?x=1", "/?")),
            ("close", GET.replace("User-Agent", "Connection: close\r\nUser-Agent")),
            ("keep-alive", GET.replace("User-Agent", "Connection: Keep-Alive\r\nKeep-Alive: 5\r\nUser-Agent")),
            ("spoofed forwarding", GET.replace("User-Agent", "X-Forwarded-For: 1.2.3.4\r\nForwarded: for=1.2.3.4\r\nX-Real-IP: 1.2.3.4\r\nX-Forwarded-Proto: https\r\nX-Request-Id: mine\r\nUser-Agent")),
            ("cookies", GET.replace("User-Agent", "Cookie: a=1; b=2\r\nCookie: c=3\r\nUser-Agent")),
            ("admin cookie", GET.replace("User-Agent", &format!("Cookie: a=1; {}=secret\r\nUser-Agent", crate::auth::COOKIE_NAME))),
            ("proxy headers", GET.replace("User-Agent", "Proxy-Connection: keep-alive\r\nProxy-Authorization: x\r\nX-Gone: 1\r\nUser-Agent")),
            ("repeated", GET.replace("User-Agent", "X-R: 1\r\nX-R: 2\r\nx-r: 3\r\nX-Empty:\r\nUser-Agent")),
            ("host with port", GET.replace("Host: app.test", "Host: APP.test:80")),
            ("range", GET.replace("User-Agent", "Range: bytes=0-1\r\nIf-None-Match: \"x\"\r\nUser-Agent")),
        ] {
            let observed = fixture.same(name, &request, OK).await;
            assert_eq!(observed.short, 1, "{name}: served by the short path");
            assert_eq!(observed.heads.len(), 1, "{name}");
            assert!(observed.answer.head.contains("x-seen: 1"), "{name}");
        }
    }

    #[tokio::test]
    async fn unusual_requests_are_left_to_the_general_path() {
        let mut fixture = Fixture::new(serde_json::json!({})).await;
        for request in [
            "OPTIONS / HTTP/1.1\r\nHost: app.test\r\n\r\n".to_owned(),
            "POST / HTTP/1.1\r\nHost: app.test\r\n\r\n".to_owned(),
            GET.replace("User-Agent", "Content-Length: 0\r\nUser-Agent"),
            GET.replace("HTTP/1.1", "HTTP/1.0"),
            GET.replace("User-Agent", "TE: trailers\r\nUser-Agent"),
            GET.replace(
                "User-Agent",
                "Connection: x-secret\r\nX-Secret: 1\r\nUser-Agent",
            ),
            GET.replace("User-Agent", "Expect: 100-continue\r\nUser-Agent"),
        ] {
            let observed = fixture.same(&request, &request, OK).await;
            assert_eq!(observed.short, 0, "{request}");
        }
        // Rejected by the general path before it reaches the backend.
        for request in [
            "GET / HTTP/1.1\r\n\r\n",
            "GET / HTTP/1.1\r\nHost: app.test\r\nHost: app.test\r\n\r\n",
            "GET http://app.test/ HTTP/1.1\r\nHost: app.test\r\n\r\n",
            "GET /a/../b HTTP/1.1\r\nHost: app.test\r\n\r\n",
            "GET /%2e%2e/b HTTP/1.1\r\nHost: app.test\r\n\r\n",
            "GET / HTTP/1.1\r\nHost: unknown.test\r\n\r\n",
            "GET / HTTP/1.1\r\nHost: app.test\r\nUpgrade: other\r\nConnection: upgrade\r\n\r\n",
        ] {
            let observed = fixture.same(request, request, OK).await;
            assert_eq!(observed.short, 0, "{request}");
            assert!(observed.heads.is_empty(), "{request}");
        }
        // Not HTTP: Hyper answers and closes, without a request log entry.
        for request in [
            "GET / HTTP/1.1\r\nHost: app.test\r\nBad Header: 1\r\n\r\n",
            "GET / HTTP/1.1\r\nHost: app.test\r\n folded: 1\r\n\r\n",
            "GET / HTTP/1.1\r\nHost: app.test\r\nContent-Length: 1\r\nContent-Length: 2\r\n\r\nab",
            "GET / HTTP/1.1\r\nHost: app.test\r\nTransfer-Encoding: gzip\r\n\r\n",
        ] {
            let before = SERVED.get();
            fixture.origin_replies(OK);
            let mut stream = TcpStream::connect(fixture.address).await.unwrap();
            stream.write_all(request.as_bytes()).await.unwrap();
            let answer = read_answer(&mut stream, false).await;
            assert!(
                answer.head.starts_with("HTTP/1.1 400"),
                "{request}: {}",
                answer.head
            );
            assert!(answer.closed, "{request}");
            assert!(fixture.heads.lock().unwrap().is_empty(), "{request}");
            assert_eq!(SERVED.get(), before);
        }
    }

    /// A body must never be read as the next request, whichever path sees it.
    #[tokio::test]
    async fn request_bodies_are_not_parsed_as_requests() {
        let fixture = Fixture::new(serde_json::json!({})).await;
        let smuggled = "GET /smuggled HTTP/1.1\r\nHost: app.test\r\n\r\n";
        for request in [
            format!("GET /a HTTP/1.1\r\nHost: app.test\r\nContent-Length: {}\r\n\r\n{smuggled}", smuggled.len()),
            format!("GET /a HTTP/1.1\r\nHost: app.test\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{smuggled}\r\n0\r\n\r\n", smuggled.len()),
            format!("GET /a HTTP/1.1\r\nHost: app.test\r\nContent-Length: 5\r\nTransfer-Encoding: chunked\r\n\r\n{:x}\r\n{smuggled}\r\n0\r\n\r\n", smuggled.len()),
        ] {
            fixture.origin_replies(b"HTTP/1.1 200 OK\r\nContent-Length: 2\r\nConnection: close\r\n\r\nok");
            let mut stream = TcpStream::connect(fixture.address).await.unwrap();
            stream.write_all(request.as_bytes()).await.unwrap();
            assert!(read_answer(&mut stream, false).await.head.contains("200"));
            let heads = fixture.heads.lock().unwrap();
            assert!(heads[0].starts_with("GET /a "), "{request}");
            assert!(!heads.iter().any(|head| head.starts_with("GET /smuggled")
                && !heads[0].to_ascii_lowercase().contains("content-length")
                && !heads[0].to_ascii_lowercase().contains("transfer-encoding")), "{request}");
        }
    }

    #[tokio::test]
    async fn pipelined_and_fragmented_requests_keep_their_order() {
        let fixture = Fixture::new(serde_json::json!({})).await;
        fixture.origin_replies(OK);
        let before = SERVED.get();
        let mut stream = TcpStream::connect(fixture.address).await.unwrap();
        let get = |path: &str| GET.replace("/a/b.txt?x=1", path);
        // Two simple requests, one with a body, one after it.
        let requests = format!(
            "{}{}POST /3 HTTP/1.1\r\nHost: app.test\r\nContent-Length: 0\r\n\r\n{}",
            get("/1"),
            get("/2"),
            get("/4")
        );
        stream.write_all(requests.as_bytes()).await.unwrap();
        for _ in 0..4 {
            let mut answer = Vec::new();
            while !answer.ends_with(b"\r\n\r\nok") {
                answer.push(stream.read_u8().await.unwrap());
            }
        }
        let paths: Vec<_> = fixture
            .heads
            .lock()
            .unwrap()
            .iter()
            .map(|head| head.split(' ').nth(1).unwrap().to_owned())
            .collect();
        assert_eq!(paths, ["/1", "/2", "/3", "/4"]);
        assert_eq!(SERVED.get() - before, 4);

        // A head that arrives in a few parts is still served here, a trickled one by Hyper.
        for (size, short) in [(20, 1), (1, 0)] {
            fixture.origin_replies(OK);
            let before = SERVED.get();
            let mut stream = TcpStream::connect(fixture.address).await.unwrap();
            stream.set_nodelay(true).unwrap();
            for part in GET.as_bytes().chunks(size) {
                stream.write_all(part).await.unwrap();
                tokio::time::sleep(Duration::from_millis(2)).await;
            }
            assert_eq!(read_answer(&mut stream, false).await.body, b"ok");
            assert_eq!(SERVED.get() - before, short);
        }
    }

    #[tokio::test]
    async fn compression_matches_the_general_path() {
        let mut fixture = Fixture::with_config(
            serde_json::json!({}),
            serde_json::json!({"compression": {"gzip": true, "br": true, "min_bytes": 256}}),
        )
        .await;
        let text = "compressible text ".repeat(200);
        let request = GET.replace("User-Agent", "Accept-Encoding: gzip\r\nUser-Agent");
        for (name, headers) in [
            ("text", "Content-Type: text/html\r\nETag: \"a\"\r\n"),
            (
                "already encoded",
                "Content-Type: text/html\r\nContent-Encoding: br\r\n",
            ),
            ("image", "Content-Type: image/png\r\n"),
            (
                "no-transform",
                "Content-Type: text/html\r\nCache-Control: no-transform\r\n",
            ),
        ] {
            let reply = format!(
                "HTTP/1.1 200 OK\r\n{headers}Content-Length: {}\r\n\r\n{text}",
                text.len()
            );
            let observed = fixture.same(name, &request, reply.as_bytes()).await;
            assert_eq!(observed.short, 1, "{name}");
            assert_eq!(
                observed.answer.head.contains("content-encoding: gzip"),
                name == "text",
                "{name}"
            );
        }
    }

    /// Features outside this path must send every request to the general one.
    #[tokio::test]
    async fn configured_features_use_the_general_path() {
        for (name, vhost, short) in [
            ("plain", serde_json::json!({}), 1),
            (
                "rate limit",
                serde_json::json!({"rate_limit": {"enabled": true, "requests": 1000}}),
                1,
            ),
            ("cache", serde_json::json!({"cache": {"enabled": true}}), 0),
            (
                "cloudflare",
                serde_json::json!({"cloudflare_client_ip": true}),
                0,
            ),
            (
                "security headers",
                serde_json::json!({"security_headers": {}}),
                1,
            ),
            (
                "header template",
                serde_json::json!({"headers": {"request": [{"op": "set", "name": "X-V", "value": "%[vhost]"}]}}),
                0,
            ),
        ] {
            let mut fixture = Fixture::with_config(
                vhost,
                serde_json::json!({"cache": {"enabled": name == "cache"}}),
            )
            .await;
            fixture.origin_replies(OK);
            assert_eq!(
                fixture.send(GET.as_bytes(), false).await.short,
                short,
                "{name}"
            );
        }
    }

    #[tokio::test]
    async fn a_departed_client_and_shutdown_release_everything() {
        let mut fixture = Fixture::new(serde_json::json!({})).await;
        fixture.origin_replies(b"silent");
        let mut stream = TcpStream::connect(fixture.address).await.unwrap();
        stream.write_all(GET.as_bytes()).await.unwrap();
        for _ in 0..400 {
            if !fixture.heads.lock().unwrap().is_empty() {
                break;
            }
            tokio::time::sleep(Duration::from_millis(5)).await;
        }
        assert_eq!(fixture.app.metrics.active.load(Ordering::Relaxed), 1);
        drop(stream);
        fixture.log().await;
        assert_eq!(fixture.app.metrics.active.load(Ordering::Relaxed), 0);

        let mut idle = TcpStream::connect(fixture.address).await.unwrap();
        fixture.origin_replies(OK);
        idle.write_all(GET.as_bytes()).await.unwrap();
        assert!(!read_answer(&mut idle, false).await.closed);
        fixture.app.shutdown.cancel();
        let mut byte = [0u8; 1];
        let read = tokio::time::timeout(Duration::from_millis(500), idle.read(&mut byte)).await;
        assert_eq!(
            read.expect("idle connection closes on shutdown").unwrap(),
            0
        );
    }

    #[tokio::test]
    async fn retries_continue_on_the_general_path() {
        let dead = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let port = dead.local_addr().unwrap().port();
        drop(dead);
        let live = Fixture::new(serde_json::json!({})).await;
        live.origin_replies(OK);
        let origin = live.app.config.load().pools[0].members[0]
            .definition
            .url
            .clone();
        let mut fixture = Fixture::new(serde_json::json!({
            "backends": [
                {"id": "dead", "url": format!("http://127.0.0.1:{port}"), "allow_private": true},
                {"id": "live", "url": origin, "allow_private": true}
            ],
            "load_balancing": {"retry": {"max_retries": 1}}
        }))
        .await;
        let before = SERVED.get();
        for _ in 0..4 {
            let mut stream = TcpStream::connect(fixture.address).await.unwrap();
            stream.write_all(GET.as_bytes()).await.unwrap();
            assert_eq!(read_answer(&mut stream, false).await.body, b"ok");
            let log = fixture.log().await;
            assert_eq!(
                (&log["status"], &log["backend"]),
                (&200.into(), &"app/live".into())
            );
        }
        assert_eq!(SERVED.get() - before, 4);
        // Two requests met the dead backend first; each was one attempt there, not two.
        let snapshot = fixture.app.config.load_full();
        let dead = &snapshot.pools[0].members[0].state;
        let (requests, errors) = (
            dead.requests.load(Ordering::Relaxed),
            dead.errors.load(Ordering::Relaxed),
        );
        assert!(requests >= 1 && requests == errors, "{requests} {errors}");
        assert_eq!(live.heads.lock().unwrap().len(), 4);
        assert_eq!(fixture.app.metrics.active.load(Ordering::Relaxed), 0);
    }

    /// `/files` keeps answers in memory, `/plain` reads the same directory for every request.
    async fn file_fixture(
        vhost: serde_json::Value,
        extra: serde_json::Value,
    ) -> (Fixture, TempDir) {
        let root = TempDir::new().unwrap();
        std::fs::create_dir(root.path().join("dir")).unwrap();
        for (name, length) in [
            ("a.txt", 1024),
            ("empty.txt", 0),
            ("middle.bin", 100_000),
            ("large.bin", 300_000),
            ("dir/index.html", 700),
            ("app.js", 5_000),
            ("app.js.br", 900),
            (".ht_secret", 10),
        ] {
            write_file(&root, name, length, b'a');
        }
        std::os::unix::fs::symlink("a.txt", root.path().join("link.txt")).unwrap();
        let service = |id: &str, cache: &str| {
            serde_json::json!({"id": id, "name": id, "document_root": root.path(), "file_cache": cache,
                "cache_control": "public, max-age=60", "response_headers": {"X-Service": "yes"},
                "precompressed": {"enabled": true}})
        };
        let route = |id: &str| {
            serde_json::json!({"id": id, "path_prefix": format!("/{id}"), "rewrite": {"mode": "strip_prefix"},
                "source": {"type": "web_server", "web_service_id": id}})
        };
        let mut base = serde_json::json!({"routes": [route("files"), route("plain")]});
        merge(&mut base, vhost);
        let mut all = serde_json::json!({"web_services": [service("files", "auto"), service("plain", "off")]});
        merge(&mut all, extra);
        let fixture = Fixture::with_config(base, all).await;
        // Files changed in the last two seconds are not kept.
        tokio::time::sleep(Duration::from_millis(3_100)).await;
        (fixture, root)
    }

    fn write_file(root: &TempDir, name: &str, length: usize, fill: u8) {
        std::fs::write(root.path().join(name), vec![fill; length]).unwrap();
    }

    fn file_request(service: &str, method: &str, path: &str, headers: &str) -> String {
        format!("{method} /{service}{path} HTTP/1.1\r\nHost: app.test\r\nUser-Agent: test\r\n{headers}\r\n")
    }

    #[tokio::test]
    async fn stored_files_match_files_from_disk() {
        let (mut fixture, _root) = file_fixture(
            serde_json::json!({"security_headers": {}, "headers": {"response": [
                {"op": "set", "name": "X-Rule", "value": "1"}, {"op": "remove", "name": "X-Service"}]}}),
            serde_json::json!({"diagnostic_headers": {"request_id": true}, "compression": {"gzip": false, "br": false, "zstd": false}}),
        )
        .await;
        let etag = {
            let answer = fixture
                .send(file_request("plain", "GET", "/a.txt", "").as_bytes(), false)
                .await
                .answer;
            let line = answer
                .head
                .lines()
                .find_map(|line| line.strip_prefix("etag: "));
            line.unwrap().to_owned()
        };
        let modified = format!("If-None-Match: {etag}\r\n");
        for (name, method, path, headers, short) in [
            ("file", "GET", "/a.txt", "", 1),
            ("again", "GET", "/a.txt", "", 1),
            ("query", "GET", "/a.txt?v=2", "", 1),
            ("head", "HEAD", "/a.txt", "", 1),
            ("empty", "GET", "/empty.txt", "", 1),
            ("empty head", "HEAD", "/empty.txt", "", 1),
            ("middle", "GET", "/middle.bin", "", 1),
            ("large", "GET", "/large.bin", "", 1),
            ("large head", "HEAD", "/large.bin", "", 1),
            ("large range", "GET", "/large.bin", "Range: bytes=5-\r\n", 0),
            ("index", "GET", "/dir/", "", 1),
            ("directory", "GET", "/dir", "", 0),
            ("missing", "GET", "/none.txt", "", 0),
            ("protected", "GET", "/.ht_secret", "", 0),
            ("symlink", "GET", "/link.txt", "", 0),
            (
                "brotli",
                "GET",
                "/app.js",
                "Accept-Encoding: gzip, br\r\n",
                1,
            ),
            (
                "gzip only",
                "GET",
                "/app.js",
                "Accept-Encoding: gzip\r\n",
                1,
            ),
            ("identity", "GET", "/app.js", "", 1),
            ("not modified", "GET", "/a.txt", modified.as_str(), 1),
            (
                "other validator",
                "GET",
                "/a.txt",
                "If-None-Match: \"x\"\r\n",
                1,
            ),
            (
                "since",
                "GET",
                "/a.txt",
                "If-Modified-Since: Fri, 01 Jan 2100 00:00:00 GMT\r\n",
                1,
            ),
            (
                "since old",
                "GET",
                "/a.txt",
                "If-Modified-Since: Thu, 01 Jan 1970 00:00:00 GMT\r\n",
                1,
            ),
            ("range", "GET", "/a.txt", "Range: bytes=0-9\r\n", 0),
            ("post", "POST", "/a.txt", "Content-Length: 0\r\n", 0),
            ("close", "GET", "/a.txt", "Connection: close\r\n", 1),
        ] {
            let mut plain = fixture
                .send(
                    file_request("plain", method, path, headers).as_bytes(),
                    true,
                )
                .await;
            plain.answer.head = plain.answer.head.replace("/plain/", "/files/");
            let files = file_request("files", method, path, headers);
            let observed = fixture.same(name, &files, b"").await;
            assert_eq!(observed.answer, plain.answer, "{name}: stored and read");
            assert_eq!(observed.short, short, "{name}");
        }
        let service = fixture.app.config.load_full();
        let route = service.select("app.test", "/files/a.txt").unwrap();
        let crate::config::CompiledSource::WebServer(service) = &route.source else {
            panic!("file route");
        };
        let view = service.web_metrics.view();
        assert_eq!(view["requests"], 50, "{view}");
    }

    #[tokio::test]
    async fn stored_compressed_files_match_files_from_disk() {
        let (mut fixture, _root) = file_fixture(
            serde_json::json!({}),
            serde_json::json!({"compression": {"gzip": true, "br": true, "min_bytes": 256}}),
        )
        .await;
        for (path, headers, encoding) in [
            ("/a.txt", "Accept-Encoding: gzip\r\n", Some("gzip")),
            ("/a.txt", "Accept-Encoding: gzip, br\r\n", Some("br")),
            ("/a.txt", "", None),
            ("/middle.bin", "Accept-Encoding: gzip\r\n", Some("gzip")),
            ("/empty.txt", "Accept-Encoding: gzip\r\n", None),
            ("/large.bin", "Accept-Encoding: gzip\r\n", Some("gzip")),
            (
                "/a.txt",
                "Accept-Encoding: gzip\r\nCache-Control: no-transform\r\n",
                None,
            ),
        ] {
            let plain = file_request("plain", "GET", path, headers);
            let plain = fixture.send(plain.as_bytes(), true).await.answer;
            for _ in 0..2 {
                let files = file_request("files", "GET", path, headers);
                let stored = fixture.send(files.as_bytes(), false).await.answer;
                assert_eq!(stored.body, plain.body, "{path} {headers}");
                let fields = |head: &str| {
                    head.lines()
                        .filter(|line| {
                            !line.starts_with("content-length")
                                && !line.starts_with("transfer-encoding")
                        })
                        .collect::<Vec<_>>()
                        .join("\n")
                };
                assert_eq!(
                    fields(&stored.head),
                    fields(&plain.head),
                    "{path} {headers}"
                );
                let expected = encoding.map(|name| format!("content-encoding: {name}"));
                assert_eq!(
                    stored
                        .head
                        .lines()
                        .find(|line| line.starts_with("content-encoding")),
                    expected.as_deref()
                );
            }
        }
    }

    #[tokio::test]
    async fn changed_files_are_never_served_from_memory() {
        let (mut fixture, root) = file_fixture(
            serde_json::json!({}),
            serde_json::json!({"compression": {"gzip": false, "br": false, "zstd": false}}),
        )
        .await;
        let path = |name: &str| root.path().join(name);
        async fn get(fixture: &mut Fixture, name: &str, headers: &str) -> (String, Option<u8>) {
            let request = file_request("files", "GET", name, headers);
            let answer = Box::pin(fixture.send(request.as_bytes(), false))
                .await
                .answer;
            let status = answer.head[9..12].to_owned();
            (status, answer.body.first().copied())
        }
        let stored = |letter: u8| ("200".to_owned(), Some(letter));
        assert_eq!(get(&mut fixture, "/a.txt", "").await, stored(b'a'));
        // Same length, written in place.
        write_file(&root, "a.txt", 1024, b'b');
        assert_eq!(get(&mut fixture, "/a.txt", "").await, stored(b'b'));
        // Written again within the resolution of the timestamps.
        write_file(&root, "a.txt", 1024, b'c');
        assert_eq!(get(&mut fixture, "/a.txt", "").await, stored(b'c'));
        // Replaced by an older file.
        assert_eq!(get(&mut fixture, "/middle.bin", "").await, stored(b'a'));
        write_file(&root, "other", 100_000, b'd');
        std::fs::rename(path("other"), path("middle.bin")).unwrap();
        assert_eq!(get(&mut fixture, "/middle.bin", "").await, stored(b'd'));
        // Replaced by a symlink to the same content.
        assert_eq!(get(&mut fixture, "/dir/", "").await, stored(b'a'));
        std::fs::rename(path("dir/index.html"), path("moved.html")).unwrap();
        std::os::unix::fs::symlink("../moved.html", path("dir/index.html")).unwrap();
        assert_ne!(get(&mut fixture, "/dir/", "").await.0, "200");
        // A precompressed variant appears and disappears.
        let gzip = "Accept-Encoding: gzip\r\n";
        assert_eq!(get(&mut fixture, "/app.js", gzip).await, stored(b'a'));
        write_file(&root, "app.js.gz", 50, b'z');
        assert_eq!(get(&mut fixture, "/app.js", gzip).await, stored(b'z'));
        std::fs::remove_file(path("app.js.gz")).unwrap();
        assert_eq!(get(&mut fixture, "/app.js", gzip).await, stored(b'a'));
        // Removed.
        assert_eq!(get(&mut fixture, "/empty.txt", "").await.0, "200");
        std::fs::remove_file(path("empty.txt")).unwrap();
        assert_eq!(get(&mut fixture, "/empty.txt", "").await.0, "404");
        // A replaced parent directory is noticed after a second at the latest.
        write_file(&root, "dir/page.html", 10, b'p');
        tokio::time::sleep(Duration::from_millis(3_100)).await;
        assert_eq!(get(&mut fixture, "/dir/page.html", "").await, stored(b'p'));
        std::fs::rename(path("dir"), path("real")).unwrap();
        std::os::unix::fs::symlink("real", path("dir")).unwrap();
        tokio::time::sleep(Duration::from_millis(1_100)).await;
        assert_ne!(get(&mut fixture, "/dir/page.html", "").await.0, "200");
    }

    #[tokio::test]
    async fn proxy_protocol_names_the_client() {
        let trusted = serde_json::json!({"proxy_protocol": {"trusted": ["127.0.0.1"]}});
        let mut fixture = Fixture::with_config(serde_json::json!({}), trusted).await;
        fixture.origin_replies(OK);
        let client: SocketAddr = "192.0.2.7:50000".parse().unwrap();
        let local: SocketAddr = "198.51.100.1:80".parse().unwrap();
        for (version, connection, expected) in [
            (
                crate::proxy_protocol::Version::V1,
                Some((client, local)),
                "192.0.2.7",
            ),
            (
                crate::proxy_protocol::Version::V2,
                Some((client, local)),
                "192.0.2.7",
            ),
            (crate::proxy_protocol::Version::V2, None, "127.0.0.1"),
        ] {
            for general in [false, true] {
                fixture.heads.lock().unwrap().clear();
                let mut stream = TcpStream::connect(fixture.address).await.unwrap();
                let mut bytes = crate::proxy_protocol::header(version, connection);
                let method = if general { "DELETE" } else { "GET" };
                // The address in the header wins over one the client claims.
                bytes.extend_from_slice(
                    format!("{method} / HTTP/1.1\r\nHost: app.test\r\nX-Forwarded-For: 203.0.113.9\r\n\r\n").as_bytes(),
                );
                stream.write_all(&bytes).await.unwrap();
                assert!(read_answer(&mut stream, false).await.head.contains("200"));
                assert_eq!(fixture.log().await["client_ip"], expected);
                let heads = fixture.heads.lock().unwrap().clone();
                assert!(
                    heads[0]
                        .to_ascii_lowercase()
                        .contains(&format!("x-forwarded-for: {expected}\r\n")),
                    "{heads:?}"
                );
            }
        }
        // Without the header, nothing is answered.
        let mut stream = TcpStream::connect(fixture.address).await.unwrap();
        stream.write_all(GET.as_bytes()).await.unwrap();
        let mut rest = Vec::new();
        let _ = stream.read_to_end(&mut rest).await;
        assert!(rest.is_empty());
    }

    #[tokio::test]
    async fn proxy_protocol_needs_a_trusted_sender() {
        let trusted = serde_json::json!({"proxy_protocol": {"trusted": ["10.0.0.0/8"]}});
        let fixture = Fixture::with_config(serde_json::json!({}), trusted).await;
        let mut stream = TcpStream::connect(fixture.address).await.unwrap();
        let mut bytes = crate::proxy_protocol::header(crate::proxy_protocol::Version::V2, None);
        bytes.extend_from_slice(GET.as_bytes());
        stream.write_all(&bytes).await.unwrap();
        let mut rest = Vec::new();
        let _ = stream.read_to_end(&mut rest).await;
        assert!(rest.is_empty());
        assert!(fixture.heads.lock().unwrap().is_empty());
    }

    #[tokio::test]
    async fn backends_receive_the_client_address() {
        for version in ["v1", "v2"] {
            let origin = TcpListener::bind("127.0.0.1:0").await.unwrap();
            let url = format!("http://{}", origin.local_addr().unwrap());
            let seen: Arc<Mutex<Vec<SocketAddr>>> = Arc::default();
            let log = seen.clone();
            tokio::spawn(async move {
                loop {
                    let (mut stream, _) = origin.accept().await.unwrap();
                    let log = log.clone();
                    tokio::spawn(async move {
                        let client = crate::proxy_protocol::read(&mut stream).await.unwrap();
                        let mut buffer = [0u8; 4096];
                        while let Ok(1..) = stream.read(&mut buffer).await {
                            log.lock().unwrap().push(client.unwrap());
                            stream.write_all(OK).await.unwrap();
                        }
                    });
                }
            });
            let mut fixture = Fixture::new(serde_json::json!({
                "backends": [{"id": "one", "url": url, "allow_private": true, "proxy_protocol": version}]
            }))
            .await;
            let mut clients = Vec::new();
            for method in ["GET", "POST"] {
                let mut stream = TcpStream::connect(fixture.address).await.unwrap();
                for _ in 0..2 {
                    let request = format!(
                        "{method} / HTTP/1.1\r\nHost: app.test\r\nContent-Length: 0\r\n\r\n"
                    );
                    stream.write_all(request.as_bytes()).await.unwrap();
                    assert_eq!(read_answer(&mut stream, false).await.body, b"ok");
                    fixture.log().await;
                    clients.push(stream.local_addr().unwrap());
                }
            }
            assert_eq!(*seen.lock().unwrap(), clients, "{version}");
        }
    }

    /// One connection alternates between both paths; every answer arrives complete and in order.
    #[tokio::test]
    async fn a_connection_returns_to_the_short_path() {
        for sendfile in ["off", "auto"] {
            let (fixture, root) = file_fixture(
                serde_json::json!({}),
                serde_json::json!({"compression": {"gzip": false, "br": false, "zstd": false}}),
            )
            .await;
            let mut config = fixture.app.config.load().envelope.config.clone();
            config.web_services[0].sendfile = serde_json::from_value(sendfile.into()).unwrap();
            let snapshot = config::compile(config, 1, &fixture.app.policy).unwrap();
            fixture.app.config.store(Arc::new(snapshot));
            let content: Vec<u8> = (0..1_000_000u32).map(|n| (n % 251) as u8).collect();
            std::fs::write(root.path().join("huge.bin"), &content).unwrap();
            tokio::time::sleep(Duration::from_millis(3_100)).await;
            fixture.origin_replies(OK);
            let mut stream = TcpStream::connect(fixture.address).await.unwrap();
            let before = SERVED.get();
            for _ in 0..3 {
                let mut batch = String::new();
                for (path, headers) in [
                    ("/files/huge.bin", ""),
                    ("/files/a.txt", "Range: bytes=0-9\r\n"),
                    ("/files/a.txt", ""),
                    ("/files/none", ""),
                    ("/proxied", ""),
                ] {
                    batch.push_str(&format!(
                        "GET {path} HTTP/1.1\r\nHost: app.test\r\n{headers}\r\n"
                    ));
                }
                stream.write_all(batch.as_bytes()).await.unwrap();
                for (status, length) in
                    [(200, 1_000_000), (206, 10), (200, 1024), (404, 0), (200, 2)]
                {
                    let (head, body) = read_one(&mut stream).await;
                    assert!(
                        head.starts_with(&format!("HTTP/1.1 {status}")),
                        "{sendfile}: {head}"
                    );
                    if status != 404 {
                        assert_eq!(body.len(), length, "{sendfile}: {head}");
                    }
                    if length == 1_000_000 {
                        assert!(body == content, "{sendfile}: content");
                    }
                }
            }
            // With `sendfile` the general path needs Hyper, which keeps the connection.
            assert_eq!(
                SERVED.get() - before,
                if sendfile == "auto" { 1 } else { 9 }
            );
        }
    }

    /// Files that are read from disk for every request: the opened file must be the checked one.
    #[tokio::test]
    async fn a_large_file_that_was_replaced_is_never_sent_with_the_old_answer() {
        let (fixture, root) = file_fixture(
            serde_json::json!({}),
            serde_json::json!({"compression": {"gzip": false, "br": false, "zstd": false}}),
        )
        .await;
        let outside = tempfile::tempdir().unwrap();
        let path = root.path().join("huge.bin");
        std::fs::write(&path, vec![b'a'; 400_000]).unwrap();
        std::fs::write(outside.path().join("secret"), vec![b's'; 400_000]).unwrap();
        tokio::time::sleep(Duration::from_millis(3_100)).await;
        let mut stream = TcpStream::connect(fixture.address).await.unwrap();
        let request = b"GET /files/huge.bin HTTP/1.1\r\nHost: app.test\r\n\r\n";
        let before = SERVED.get();
        for _ in 0..3 {
            stream.write_all(request).await.unwrap();
            let (head, body) = read_one(&mut stream).await;
            assert!(head.starts_with("HTTP/1.1 200"), "{head}");
            assert!(body == vec![b'a'; 400_000]);
        }
        assert!(SERVED.get() - before >= 2, "short path");

        let next = root.path().join("next");
        std::fs::write(&next, vec![b'b'; 400_000]).unwrap();
        std::fs::rename(&next, &path).unwrap();
        stream.write_all(request).await.unwrap();
        let (head, body) = read_one(&mut stream).await;
        assert!(head.starts_with("HTTP/1.1 200"), "{head}");
        assert!(body == vec![b'b'; 400_000]);

        std::fs::remove_file(&path).unwrap();
        std::os::unix::fs::symlink(outside.path().join("secret"), &path).unwrap();
        stream.write_all(request).await.unwrap();
        let (head, body) = read_one(&mut stream).await;
        assert!(!head.starts_with("HTTP/1.1 200"), "{head}");
        assert!(!body.starts_with(b"ss"));
    }

    /// Reads one answer with a length and leaves the bytes behind it.
    async fn read_one(stream: &mut TcpStream) -> (String, Vec<u8>) {
        let mut head = Vec::new();
        while !head.ends_with(b"\r\n\r\n") {
            head.push(stream.read_u8().await.unwrap());
        }
        let head = String::from_utf8(head)
            .unwrap()
            .to_ascii_lowercase()
            .replace("http/1.1", "HTTP/1.1");
        let length = head.split("content-length: ").nth(1).expect("length");
        let length = length.split("\r\n").next().unwrap().parse().unwrap();
        let mut body = vec![0; length];
        stream.read_exact(&mut body).await.unwrap();
        (head, body)
    }

    #[tokio::test]
    async fn rate_limits_count_every_request_once() {
        let limit = |requests: u32| serde_json::json!({"enabled": true, "requests": requests, "window_seconds": 60, "burst": 0});
        for (name, vhost, extra) in [
            (
                "vhost",
                serde_json::json!({"rate_limit": limit(3)}),
                serde_json::json!({}),
            ),
            (
                "global",
                serde_json::json!({}),
                serde_json::json!({"global_security": {"rate_limit": limit(3)}}),
            ),
        ] {
            for general in [false, true] {
                let mut fixture = Fixture::with_config(vhost.clone(), extra.clone()).await;
                fixture.origin_replies(OK);
                // The general path is chosen per request here: a query policy cannot be used,
                // so the reference uses requests that only Hyper accepts.
                let request = if general {
                    GET.replace("GET", "DELETE")
                } else {
                    GET.to_owned()
                };
                let mut statuses = Vec::new();
                for _ in 0..6 {
                    let observed = fixture.send(request.as_bytes(), false).await;
                    statuses.push(observed.log["status"].as_u64().unwrap());
                }
                let served = statuses.iter().filter(|status| **status == 200).count();
                assert_eq!(served, 3, "{name} general={general}: {statuses:?}");
                assert!(
                    statuses[3..].iter().all(|status| *status == 429),
                    "{name}: {statuses:?}"
                );
            }
        }
    }

    #[tokio::test]
    async fn cache_hits_match_the_general_path() {
        let mut fixture = Fixture::with_config(
            serde_json::json!({"cache": {"enabled": true, "expose_cache_status": true}, "security_headers": {}}),
            serde_json::json!({"cache": {"enabled": true, "expose_cache_status": true},
                "compression": {"gzip": true, "br": true, "min_bytes": 256}}),
        )
        .await;
        let text = "cached text ".repeat(300);
        let reply = |headers: &str| {
            format!("HTTP/1.1 200 OK\r\nCache-Control: public, max-age=600\r\nContent-Type: text/html\r\n{headers}Content-Length: {}\r\n\r\n{text}", text.len())
                .into_bytes()
        };
        for (path, origin) in [
            ("/a", reply("ETag: \"a\"\r\n")),
            ("/vary", reply("Vary: Accept-Language\r\n")),
            ("/app.css", reply("Vary: Accept-Encoding\r\n")),
            (
                "/short",
                b"HTTP/1.1 200 OK\r\nCache-Control: max-age=600\r\nContent-Length: 2\r\n\r\nok"
                    .to_vec(),
            ),
            (
                "/empty",
                b"HTTP/1.1 200 OK\r\nCache-Control: max-age=600\r\nContent-Length: 0\r\n\r\n"
                    .to_vec(),
            ),
        ] {
            for (headers, short) in [
                ("", 1),
                ("Accept-Encoding: gzip\r\n", 1),
                ("Accept-Encoding: br, gzip\r\nAccept-Language: pl\r\n", 1),
                ("X-Forwarded-Proto: https\r\n", 0),
                ("If-None-Match: \"a\"\r\n", 0),
                ("Range: bytes=0-1\r\n", 0),
                ("Cache-Control: no-cache\r\n", 0),
            ] {
                for method in ["GET", "HEAD"] {
                    let name = format!("{method} {path} {headers}");
                    let fill = format!("GET {path} HTTP/1.1\r\nHost: app.test\r\n{headers}\r\n");
                    fixture.origin_replies(&origin);
                    if short == 1 {
                        fixture.send(fill.as_bytes(), false).await;
                        // The object is stored after its last byte was sent.
                        tokio::time::sleep(Duration::from_millis(20)).await;
                    }
                    let request = fill.replacen("GET", method, 1);
                    let general = fixture.send(request.as_bytes(), true).await;
                    let before = fixture.app.cache.view().hits;
                    let observed = fixture.send(request.as_bytes(), false).await;
                    assert_eq!(observed.short, short, "{name}");
                    if short == 0 {
                        continue;
                    }
                    assert_eq!(fixture.app.cache.view().hits, before + 1, "{name}");
                    // Every hit has its own number.
                    let head = |answer: &Answer| {
                        answer
                            .head
                            .lines()
                            .filter(|line| !line.contains("hits: "))
                            .collect::<Vec<_>>()
                            .join("\n")
                    };
                    assert_eq!(head(&general.answer), head(&observed.answer), "{name}");
                    assert!(general.answer.body == observed.answer.body, "{name}: body");
                    assert_eq!(general.log, observed.log, "{name}: log entry");
                }
            }
        }
    }

    #[tokio::test]
    async fn small_uploads_match_the_general_path() {
        for cache in [false, true] {
            let mut fixture = Fixture::with_config(
                serde_json::json!({"cache": {"enabled": cache, "expose_cache_status": true},
                    "proxy_timeouts": {"response_header_timeout_seconds": 1}}),
                serde_json::json!({"cache": {"enabled": cache, "expose_cache_status": true}}),
            )
            .await;
            let upload = |method: &str, headers: &str, body: &str| {
                format!("{method} /form?a=1 HTTP/1.1\r\nHost: app.test\r\nCookie: s=1\r\n{headers}Content-Length: {}\r\n\r\n{body}", body.len())
            };
            let large = "z".repeat(MAX_UPLOAD);
            for (name, request, short) in [
                ("post", upload("POST", "Content-Type: text/plain\r\n", "a=1&b=2"), 1),
                ("empty", upload("POST", "", ""), 1),
                ("put", upload("PUT", "", "text"), 1),
                ("patch", upload("PATCH", "", "text"), 1),
                ("delete", upload("DELETE", "", ""), 1),
                ("no length", "DELETE /x HTTP/1.1\r\nHost: app.test\r\n\r\n".into(), 1),
                ("delete with a body", upload("DELETE", "", "text"), 1),
                ("largest", upload("POST", "", &large), 1),
                ("too large", upload("POST", "", &format!("{large}z")), 0),
                ("continue", upload("POST", "Expect: x\r\n", "text"), 0),
                ("close", upload("POST", "Connection: close\r\n", "text"), 1),
                ("only cached", upload("POST", "Cache-Control: only-if-cached\r\n", "text"), usize::from(!cache)),
            ] {
                let observed = fixture.same(name, &request, OK).await;
                assert_eq!(observed.short, short, "{name}, cache {cache}");
            }
            let request = upload("POST", "", "exactly once");
            for (name, reply) in [
                ("closed", &b"!"[..]),
                ("garbage", b"nonsense\r\n\r\n!"),
                ("server error", b"HTTP/1.1 502 Bad\r\nContent-Length: 2\r\n\r\nno"),
                ("header timeout", b"silent"),
            ] {
                let observed = fixture.same(name, &request, reply).await;
                assert_eq!(observed.short, 1, "{name}");
                assert_eq!(observed.heads.len(), 1, "{name}: never repeated");
                assert_eq!(observed.log["request_bytes"], 12, "{name}");
            }
        }
    }

    /// The body may arrive later than the head. What takes too long is streamed.
    #[tokio::test]
    async fn uploads_in_parts_are_complete() {
        let mut fixture = Fixture::new(serde_json::json!({})).await;
        for (pause, short) in [(5, 1), (120, 0)] {
            fixture.origin_replies(OK);
            let before = SERVED.get();
            let mut stream = TcpStream::connect(fixture.address).await.unwrap();
            stream.set_nodelay(true).unwrap();
            for part in ["POST /a HTTP/1.1\r\nHost: app.test\r\nContent-Length: 6\r\n\r\n", "abc", "defGET /b HTTP/1.1\r\nHost: app.test\r\n\r\n"] {
                stream.write_all(part.as_bytes()).await.unwrap();
                tokio::time::sleep(Duration::from_millis(pause)).await;
            }
            for _ in 0..2 {
                assert_eq!(read_one(&mut stream).await.1, b"ok");
                fixture.log().await;
            }
            let heads = fixture.heads.lock().unwrap().clone();
            assert!(heads[0].contains("x-test-body: abcdef\r\n"), "{heads:?}");
            assert!(heads[1].starts_with("GET /b "), "{heads:?}");
            assert_eq!(SERVED.get() - before, 2 * short);
        }
        // The client leaves before its body is complete: nothing is sent to the backend twice.
        fixture.origin_replies(OK);
        let mut stream = TcpStream::connect(fixture.address).await.unwrap();
        stream
            .write_all(b"POST /a HTTP/1.1\r\nHost: app.test\r\nContent-Length: 6\r\n\r\nabc")
            .await
            .unwrap();
        drop(stream);
        let log = fixture.log().await;
        assert_eq!(log["outcome"], "cancelled");
        assert!(log["backend"].is_null() || fixture.counters()["backend_errors"] == 0);
    }

    /// Files in a Vhost whose cache is on: the cache answers what it may store, everything else
    /// comes from the files as in a Vhost without cache.
    #[tokio::test]
    async fn files_of_a_cached_vhost_match_the_general_path() {
        for (control, stored) in [("", false), ("no-store", false), ("public, max-age=60", true)] {
            let (mut fixture, root) = file_fixture(
                serde_json::json!({"cache": {"enabled": true, "expose_cache_status": true}, "security_headers": {},
                    "headers": {"response": [{"op": "set", "name": "X-Rule", "value": "1"}]}}),
                serde_json::json!({"cache": {"enabled": true, "expose_cache_status": true},
                    "compression": {"gzip": false, "br": false, "zstd": false}}),
            )
            .await;
            let snapshot = fixture.app.config.load_full();
            let mut config = snapshot.envelope.config.clone();
            for service in &mut config.web_services {
                service.cache_control = control.to_owned().into();
            }
            let compiled = config::compile(config, 0, &fixture.app.policy).unwrap();
            fixture.app.config.store(Arc::new(compiled));
            for (path, headers) in [
                ("/a.txt", ""),
                ("/a.txt", "Cookie: a=1\r\n"),
                ("/app.js", "Cookie: a=1\r\nAccept-Encoding: br\r\n"),
                ("/dir/", ""),
                ("/large.bin", ""),
                ("/a.txt", "If-None-Match: \"x\"\r\n"),
            ] {
                for method in ["GET", "HEAD"] {
                    let name = format!("{control}: {method} {path} {headers}");
                    let request = file_request("files", method, path, headers);
                    fixture.send(request.as_bytes(), true).await;
                    tokio::time::sleep(Duration::from_millis(20)).await;
                    let misses = fixture.app.cache.view().misses;
                    let general = fixture.send(request.as_bytes(), true).await;
                    let middle = fixture.app.cache.view().misses;
                    let observed = fixture.send(request.as_bytes(), false).await;
                    let end = fixture.app.cache.view().misses;
                    let head = |answer: &Answer| {
                        answer
                            .head
                            .lines()
                            .filter(|line| {
                                // They change between two requests.
                                !["hits: ", "age: ", "ttl="]
                                    .iter()
                                    .any(|part| line.contains(part))
                            })
                            .collect::<Vec<_>>()
                            .join("\n")
                    };
                    assert_eq!(head(&general.answer), head(&observed.answer), "{name}");
                    assert!(general.answer.body == observed.answer.body, "{name}: body");
                    assert_eq!(general.log, observed.log, "{name}: log entry");
                    // The warm-up request of the reference connection passes the cache, too.
                    assert_eq!(middle - misses, end - middle, "{name}: misses");
                    if !stored && headers.is_empty() {
                        assert_eq!(observed.short, 1, "{name}");
                        assert_eq!(observed.log["cache_reason"], UNCACHEABLE_FILE, "{name}");
                    }
                    if stored && path == "/a.txt" && headers.is_empty() {
                        assert!(observed.log["cache"].as_str().unwrap().contains("HIT"), "{name}");
                    }
                }
            }
            write_file(&root, "a.txt", 5, b'n');
            if !stored {
                let request = file_request("files", "GET", "/a.txt", "");
                assert_eq!(fixture.send(request.as_bytes(), false).await.answer.body, b"nnnnn");
            }
        }
    }

    /// One HTTP/2 request on its own connection. `TE` moves it to the general path.
    async fn stream(
        fixture: &mut Fixture,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        general: bool,
    ) -> Observed {
        fixture.heads.lock().unwrap().clear();
        let before = SERVED.get();
        let socket = TcpStream::connect(fixture.address).await.unwrap();
        let (client, connection) = h2::client::handshake(socket).await.unwrap();
        tokio::spawn(connection);
        let mut request = http::Request::builder()
            .method(method)
            .uri(format!("http://app.test{path}"));
        for (name, value) in headers {
            request = request.header(*name, *value);
        }
        if general {
            request = request.header("te", "trailers");
        }
        let mut client = client.ready().await.unwrap();
        let (response, _) = client
            .send_request(request.body(()).unwrap(), true)
            .unwrap();
        let (mut body, mut truncated) = (Vec::new(), false);
        let head = match tokio::time::timeout(Duration::from_secs(5), response)
            .await
            .unwrap()
        {
            Ok(response) => {
                let mut head = format!("{}\r\n", response.status());
                for (name, value) in response.headers() {
                    head.push_str(&format!("{name}: {}\r\n", value.to_str().unwrap()));
                }
                let mut stream = response.into_body();
                while let Some(data) = stream.data().await {
                    match data {
                        Ok(data) => {
                            let _ = stream.flow_control().release_capacity(data.len());
                            body.extend_from_slice(&data);
                        }
                        Err(_) => {
                            truncated = true;
                            break;
                        }
                    }
                }
                normalize(&head)
            }
            Err(error) => error.to_string(),
        };
        drop(client);
        let log = fixture.log().await;
        let observed = Observed {
            answer: Answer {
                head,
                body,
                truncated,
                closed: false,
            },
            heads: fixture
                .heads
                .lock()
                .unwrap()
                .iter()
                .map(|head| normalize(head))
                .collect(),
            log,
            short: SERVED.get() - before,
        };
        assert_eq!(fixture.app.metrics.active.load(Ordering::Relaxed), 0);
        observed
    }

    async fn same_stream(
        fixture: &mut Fixture,
        name: &str,
        method: &str,
        path: &str,
        headers: &[(&str, &str)],
        short: usize,
    ) -> Observed {
        let http2 = |fixture: &Fixture| fixture.app.metrics.http2_requests.load(Ordering::Relaxed);
        let start = (fixture.counters(), http2(fixture));
        let mut general = stream(fixture, method, path, headers, true).await;
        // A kept connection that the origin closes is replaced once.
        general.heads.dedup();
        let middle = (fixture.counters(), http2(fixture));
        let mut observed = stream(fixture, method, path, headers, false).await;
        observed.heads.dedup();
        let end = (fixture.counters(), http2(fixture));
        assert_eq!(general.short, 0, "{name}");
        assert_eq!(observed.short, short, "{name}");
        let mut expected = general.answer;
        // axum states a length of 0 that these answers must not have (RFC 9110 8.6).
        if ["204", "304"].iter().any(|code| expected.head.starts_with(code)) {
            expected.head = expected.head.replace("\ncontent-length: 0", "");
        }
        assert_eq!(expected, observed.answer, "{name}");
        assert_eq!(general.heads, observed.heads, "{name}: origin request");
        assert_eq!(general.log, observed.log, "{name}: log entry");
        for (field, value) in &end.0 {
            assert_eq!(
                middle.0[field] - start.0[field],
                value - middle.0[field],
                "{name}: {field}"
            );
        }
        assert_eq!((middle.1 - start.1, end.1 - middle.1), (1, 1), "{name}");
        observed
    }

    #[tokio::test]
    async fn http2_requests_match_the_general_path() {
        let mut fixture = Fixture::with_config(
            serde_json::json!({"http2_enabled": true, "proxy_timeouts": {"response_header_timeout_seconds": 1},
                "headers": {"request": [{"op": "set", "name": "X-Added", "value": "yes"}],
                            "response": [{"op": "set", "name": "X-Seen", "value": "1"}]}}),
            serde_json::json!({"compression": {"gzip": true, "br": true, "min_bytes": 256}}),
        )
        .await;
        let text = "some text ".repeat(300);
        let compressible = format!(
            "HTTP/1.1 200 OK\r\nContent-Type: text/html\r\nContent-Length: {}\r\n\r\n{text}",
            text.len()
        );
        for (name, reply) in [
            ("length", OK),
            ("empty", b"HTTP/1.1 200 OK\r\nContent-Length: 0\r\n\r\n"),
            ("chunked", b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n3\r\nabc\r\n2\r\nde\r\n0\r\n\r\n"),
            ("hop by hop", b"HTTP/1.1 200 OK\r\nConnection: x-hop\r\nX-Hop: 1\r\nKeep-Alive: 5\r\nContent-Length: 2\r\n\r\nok"),
            ("no content", b"HTTP/1.1 204 No Content\r\n\r\n"),
            ("not modified", b"HTTP/1.1 304 Not Modified\r\nETag: \"a\"\r\n\r\n"),
            ("server error", b"HTTP/1.1 500 Oops\r\nContent-Length: 4\r\n\r\noops"),
            ("closed", b"!"),
            ("garbage", b"nonsense\r\n\r\n!"),
            ("header timeout", b"silent"),
            ("compressible", compressible.as_bytes()),
        ] {
            fixture.origin_replies(reply);
            for (accept, method) in [("gzip, br", "GET"), ("identity", "GET")] {
                let headers = [
                    ("accept-encoding", accept),
                    ("user-agent", "test"),
                    ("cookie", "a=1"),
                    ("cookie", "b=2"),
                ];
                same_stream(&mut fixture, name, method, "/a%20b?x=1", &headers, 1).await;
            }
        }
        fixture.origin_replies(b"HTTP/1.1 200 OK\r\nContent-Length: 42\r\n\r\n");
        same_stream(&mut fixture, "head", "HEAD", "/", &[], 1).await;
        fixture.origin_replies(OK);
        same_stream(&mut fixture, "other method", "OPTIONS", "/", &[], 0).await;
        same_stream(&mut fixture, "host field", "GET", "/", &[("host", "app.test")], 0).await;
        same_stream(&mut fixture, "bad path", "GET", "/%2e%2e/a", &[], 0).await;
        // The body ends early.
        fixture.origin_replies(b"HTTP/1.1 200 OK\r\nContent-Length: 9\r\n\r\nabc|!");
        let general = stream(&mut fixture, "GET", "/", &[], true).await;
        let short = stream(&mut fixture, "GET", "/", &[], false).await;
        assert!(general.answer.truncated && short.answer.truncated);
        for field in ["status", "outcome", "upstream_status", "backend"] {
            assert_eq!(general.log[field], short.log[field], "{field}");
        }
    }

    #[tokio::test]
    async fn http2_files_and_cache_hits_match_the_general_path() {
        let (mut fixture, _root) = file_fixture(
            serde_json::json!({"http2_enabled": true, "security_headers": {}}),
            serde_json::json!({"diagnostic_headers": {"request_id": true},
                "compression": {"gzip": true, "br": false, "zstd": false, "min_bytes": 256}}),
        )
        .await;
        for (path, short) in [
            ("/files/a.txt", 1),
            ("/files/empty.txt", 1),
            ("/files/middle.bin", 1),
            ("/files/dir/", 1),
            ("/files/app.js", 1),
            ("/files/none.txt", 0),
        ] {
            for method in ["GET", "HEAD"] {
                for headers in [&[][..], &[("accept-encoding", "br")]] {
                    let name = format!("{method} {path} {headers:?}");
                    same_stream(&mut fixture, &name, method, path, headers, short).await;
                }
            }
        }
        same_stream(&mut fixture, "large", "GET", "/files/large.bin", &[], 0).await;
        same_stream(&mut fixture, "large", "HEAD", "/files/large.bin", &[], 1).await;
        let packed = stream(&mut fixture, "GET", "/files/dir/", &[("accept-encoding", "gzip")], false).await;
        assert!(packed.answer.head.contains("content-encoding: gzip"));

        let mut fixture = Fixture::with_config(
            serde_json::json!({"http2_enabled": true, "cache": {"enabled": true}, "security_headers": {}}),
            serde_json::json!({"cache": {"enabled": true}}),
        )
        .await;
        fixture.origin_replies(
            b"HTTP/1.1 200 OK\r\nCache-Control: public, max-age=600\r\nContent-Length: 2\r\n\r\nok",
        );
        stream(&mut fixture, "GET", "/a", &[], true).await;
        tokio::time::sleep(Duration::from_millis(20)).await;
        for method in ["GET", "HEAD"] {
            let hit = same_stream(&mut fixture, "hit", method, "/a", &[], 1).await;
            assert_eq!(hit.log["cache_reason"], "cache_hit");
        }
    }

    /// Sends the same requests to two proxies, one of which answers them on the general path only,
    /// and compares answers, origin requests, log entries and rule counters after each of them.
    struct Pair {
        general: Fixture,
        short: Fixture,
        http2: bool,
    }
    impl Pair {
        async fn new(vhost: serde_json::Value, extra: serde_json::Value, http2: bool) -> Self {
            let mut vhost = vhost;
            merge(&mut vhost, serde_json::json!({"http2_enabled": http2}));
            Self {
                general: Fixture::with_config(vhost.clone(), extra.clone()).await,
                short: Fixture::with_config(vhost, extra).await,
                http2,
            }
        }
        async fn one(
            &mut self,
            general: bool,
            method: &str,
            path: &str,
            headers: &[(&str, &str)],
        ) -> (Observed, Vec<(String, u64)>) {
            let counted = |before: &BTreeMap<String, u64>| {
                crate::cache::rule_hit_counts()
                    .into_iter()
                    .filter(|(name, _)| name.contains(":pair-"))
                    .map(|(name, count)| {
                        let count = count - before.get(&name).unwrap_or(&0);
                        (name, count)
                    })
                    .collect::<Vec<_>>()
            };
            let before = crate::cache::rule_hit_counts();
            let fixture = if general {
                &mut self.general
            } else {
                &mut self.short
            };
            let mut observed = if self.http2 {
                stream(fixture, method, path, headers, general).await
            } else {
                let mut request = format!("{method} {path} HTTP/1.1\r\nHost: app.test\r\n");
                for (name, value) in headers {
                    request.push_str(&format!("{name}: {value}\r\n"));
                }
                if general {
                    request.push_str("TE: trailers\r\n");
                }
                request.push_str("\r\n");
                fixture.heads.lock().unwrap().clear();
                fixture.send(request.as_bytes(), false).await
            };
            observed.heads.dedup();
            if observed.log["cache_reason"]
                .as_str()
                .is_some_and(|reason| reason.contains("miss"))
            {
                // An object is stored after its last byte was sent.
                tokio::time::sleep(Duration::from_millis(15)).await;
            }
            (observed, counted(&before))
        }
        async fn same(
            &mut self,
            name: &str,
            reply: &[u8],
            method: &str,
            path: &str,
            headers: &[(&str, &str)],
        ) -> Observed {
            self.general.origin_replies(reply);
            self.short.origin_replies(reply);
            let (general, general_rules) = self.one(true, method, path, headers).await;
            let (short, short_rules) = self.one(false, method, path, headers).await;
            let name = format!("{name}: {method} {path} {headers:?}");
            assert_eq!(general.short, 0, "{name}");
            // The two origins have different ports, and a second may pass in between.
            let clean = |text: &str| {
                text.lines()
                    .filter(|line| {
                        !["age:", "X-Forwarded-Port:"]
                            .iter()
                            .any(|name| line.starts_with(name))
                            && !line.contains("ttl=")
                    })
                    .map(|line| {
                        let mut parts = line.split("127.0.0.1:");
                        let first = parts.next().unwrap_or("").to_owned();
                        parts.fold(first, |text, rest| {
                            text + "origin" + rest.trim_start_matches(|c: char| c.is_ascii_digit())
                        })
                    })
                    .collect::<Vec<_>>()
                    .join("\n")
            };
            assert_eq!(
                clean(&general.answer.head),
                clean(&short.answer.head),
                "{name}"
            );
            assert_eq!(general.answer.body, short.answer.body, "{name}");
            let heads = |observed: &Observed| {
                observed
                    .heads
                    .iter()
                    .map(|head| clean(head))
                    .collect::<Vec<_>>()
            };
            assert_eq!(heads(&general), heads(&short), "{name}: origin request");
            for (field, value) in &general.log {
                assert_eq!(
                    clean(&value.to_string()),
                    clean(&short.log[field].to_string()),
                    "{name}: log {field}"
                );
            }
            assert_eq!(general_rules, short_rules, "{name}: rule counters");
            short
        }
    }

    #[tokio::test]
    async fn cache_rules_match_the_general_path() {
        let when = |field: &str, name: Option<&str>, operator: &str, value: &str| {
            let mut condition = serde_json::json!({"field": field, "operator": operator});
            if let Some(name) = name {
                condition["name"] = name.into();
            }
            if operator != "exists" {
                condition["values"] = serde_json::json!([value]);
            }
            condition
        };
        let rule = |id: &str,
                    stage: &str,
                    conditions: Vec<serde_json::Value>,
                    actions: serde_json::Value| {
            serde_json::json!({"id": format!("pair-{id}"), "stage": stage, "conditions": conditions, "actions": actions})
        };
        let cookie = || when("header", Some("Cookie"), "contains", "sid=");
        let url = |value: &str| when("path", None, "contains", value);
        let vcl = crate::cache::import_vcl(
            r#"
            vcl 4.1;
            sub vcl_recv {
              if (req.method != "GET" && req.method != "HEAD") { return (pass); }
              if (req.url ~ "/admin") { return (pass); }
              if (req.url ~ "\.(css|js)$") { unset req.http.Cookie; return (hash); }
              if (req.http.Cookie ~ "sid=") { return (pass); } else { unset req.http.Cookie; }
            }
            sub vcl_backend_response { unset beresp.http.X-Powered-By; }
            sub vcl_deliver { set resp.http.X-Site = "app"; }
            "#,
        )
        .unwrap();
        let mut vcl = serde_json::to_value(&vcl.rules).unwrap();
        for rule in vcl.as_array_mut().unwrap() {
            rule["id"] = format!("pair-{}", rule["id"].as_str().unwrap()).into();
        }
        let json = |value: Vec<serde_json::Value>| serde_json::Value::Array(value);
        let sets = [
            (
                "never matches",
                json(vec![rule(
                    "never",
                    "request",
                    vec![url("/none")],
                    serde_json::json!([{"type": "pass"}]),
                )]),
                json(vec![]),
            ),
            (
                "pass",
                json(vec![rule(
                    "pass",
                    "request",
                    vec![url("admin")],
                    serde_json::json!([{"type": "pass"}]),
                )]),
                json(vec![]),
            ),
            (
                "cookie pass",
                json(vec![rule(
                    "guard",
                    "request",
                    vec![cookie()],
                    serde_json::json!([{"type": "cookie_pass"}]),
                )]),
                json(vec![]),
            ),
            (
                "cookie pass and edits",
                json(vec![
                    rule(
                        "lang",
                        "request",
                        vec![],
                        serde_json::json!([{"type": "hash_cookie", "name": "lang"}]),
                    ),
                    rule(
                        "guard2",
                        "request",
                        vec![cookie()],
                        serde_json::json!([{"type": "cookie_pass"}, {"type": "set_request_header", "name": "X-Guard", "value": "1"}]),
                    ),
                ]),
                json(vec![]),
            ),
            (
                "lookup",
                json(vec![rule(
                    "lookup",
                    "request",
                    vec![],
                    serde_json::json!([{"type": "lookup"}]),
                )]),
                json(vec![]),
            ),
            (
                "vhost lookup over global pass",
                json(vec![rule(
                    "first",
                    "request",
                    vec![cookie()],
                    serde_json::json!([{"type": "lookup"}, {"type": "set_request_header", "name": "X-Owner", "value": "vhost"}]),
                )]),
                json(vec![rule(
                    "second",
                    "request",
                    vec![],
                    serde_json::json!([{"type": "pass"}, {"type": "set_request_header", "name": "X-Owner", "value": "global"}]),
                )]),
            ),
            (
                "strip cookies",
                json(vec![rule(
                    "strip",
                    "request",
                    vec![],
                    serde_json::json!([{"type": "strip_cookies", "keep": ["lang"]}, {"type": "lookup"}]),
                )]),
                json(vec![]),
            ),
            (
                "remove named cookies",
                json(vec![rule(
                    "named",
                    "request",
                    vec![],
                    serde_json::json!([{"type": "remove_named_cookies", "names": ["_ga*", "sid"]}]),
                )]),
                json(vec![]),
            ),
            (
                "strip query",
                json(vec![rule(
                    "query",
                    "request",
                    vec![],
                    serde_json::json!([{"type": "strip_query", "params": ["utm_*"]}]),
                )]),
                json(vec![]),
            ),
            (
                "strip query and pass",
                json(vec![rule(
                    "query2",
                    "request",
                    vec![],
                    serde_json::json!([{"type": "strip_query", "params": ["utm_*", "x"]}, {"type": "pass"}]),
                )]),
                json(vec![]),
            ),
            (
                "header edits",
                json(vec![
                    rule(
                        "set",
                        "request",
                        vec![when("cookie", Some("lang"), "equals", "pl")],
                        serde_json::json!([{"type": "set_request_header", "name": "X-Lang", "value": "pl"}, {"type": "remove_request_header", "name": "Accept-Encoding"}]),
                    ),
                    rule(
                        "strip2",
                        "request",
                        vec![when("header", Some("X-Lang"), "exists", "")],
                        serde_json::json!([{"type": "strip_cookies"}, {"type": "hash_header", "name": "X-Lang"}]),
                    ),
                    rule(
                        "late",
                        "deliver",
                        vec![when("header", Some("X-Lang"), "equals", "pl")],
                        serde_json::json!([{"type": "set_header", "name": "X-Late", "value": "pl"}]),
                    ),
                ]),
                json(vec![]),
            ),
            (
                "response rules",
                json(vec![rule(
                    "ttl",
                    "response",
                    vec![when("status", None, "equals", "200")],
                    serde_json::json!([{"type": "ttl", "seconds": 300}, {"type": "strip_set_cookie"}, {"type": "remove_backend_header", "name": "X-Powered-By"}, {"type": "set_backend_header", "name": "X-Stored", "value": "1"}]),
                )]),
                json(vec![]),
            ),
            (
                "deliver rules",
                json(vec![rule(
                    "out",
                    "deliver",
                    vec![],
                    serde_json::json!([{"type": "set_header", "name": "X-Site", "value": "vhost"}, {"type": "remove_header", "name": "X-Powered-By"}]),
                )]),
                json(vec![rule(
                    "out2",
                    "deliver",
                    vec![cookie()],
                    serde_json::json!([{"type": "set_header", "name": "X-Site", "value": "global"}, {"type": "default_header", "name": "X-Extra", "value": "1"}, {"type": "set_header", "name": "Cache-Control", "value": "no-store"}]),
                )]),
            ),
            ("imported VCL", vcl.clone(), json(vec![])),
            (
                "global VCL",
                json(vec![rule(
                    "own",
                    "request",
                    vec![url("page")],
                    serde_json::json!([{"type": "lookup"}]),
                )]),
                vcl,
            ),
        ];
        let reply = |headers: &str| {
            format!("HTTP/1.1 200 OK\r\nX-Powered-By: test\r\nContent-Type: text/html\r\n{headers}Content-Length: 2\r\n\r\nok").into_bytes()
        };
        let replies = [
            reply("Cache-Control: public, max-age=600\r\n"),
            reply("Cache-Control: public, max-age=600\r\nVary: Cookie\r\n"),
            reply("Cache-Control: max-age=600\r\nSet-Cookie: sid=new\r\n"),
            reply("Cache-Control: private\r\n"),
        ];
        // Every combination takes minutes, so that a normal run tests a quarter of them.
        let full = std::env::var_os("RUSTPROXY_FULL_TESTS").is_some();
        let mut answered = BTreeMap::<String, usize>::new();
        let modes = [(false, false), (true, false), (true, true)];
        for (mode, (varnish, http2)) in modes.into_iter().enumerate() {
            for (number, (name, vhost, global)) in sets.iter().enumerate() {
                let mut pair = Pair::new(
                    serde_json::json!({"cache": {"enabled": true, "expose_cache_status": true,
                        "rules": vhost}, "security_headers": {}}),
                    serde_json::json!({"cache": {"enabled": true, "varnish_compatible": varnish, "rules": global},
                        "compression": {"gzip": true, "min_bytes": 256}}),
                    http2,
                )
                .await;
                for (index, reply) in replies.iter().enumerate() {
                    if !full && index != (number + mode) % replies.len() {
                        continue;
                    }
                    for page in ["page", "app.css", "admin"] {
                        if http2 && page == "admin" {
                            continue;
                        }
                        let path = format!("/{index}/{page}");
                        for (method, query, headers) in [
                            ("GET", "", &[][..]),
                            ("GET", "", &[]),
                            ("GET", "", &[("Cookie", "lang=pl; _ga=1")]),
                            ("GET", "", &[("Cookie", "lang=pl; _ga=1")]),
                            ("GET", "", &[("Cookie", "lang=de; _ga=2")]),
                            (
                                "GET",
                                "",
                                &[("Cookie", "sid=1"), ("Accept-Encoding", "gzip")],
                            ),
                            (
                                "GET",
                                "",
                                &[("Cookie", "sid=1"), ("Accept-Encoding", "gzip")],
                            ),
                            (
                                "GET",
                                "",
                                &[("Cookie", " lang=pl ;flag"), ("Cookie", "sid=2")],
                            ),
                            ("GET", "", &[("Authorization", "Basic eDp5")]),
                            ("GET", "?utm_source=a&x=1", &[]),
                            ("GET", "?x=1&utm_medium=b", &[("Cookie", "_ga=3")]),
                            ("HEAD", "", &[]),
                            ("DELETE", "", &[]),
                        ] {
                            let name =
                                format!("{name} (varnish {varnish}, http2 {http2}, reply {index})");
                            let target = format!("{path}{query}");
                            let observed = pair.same(&name, reply, method, &target, headers).await;
                            let reason = observed.log["cache_reason"].as_str().unwrap().to_owned();
                            let always = ["cache_hit", "cache_rule", "cache_rule_cookie"];
                            if always.contains(&reason.as_str()) && !(http2 && method == "DELETE") {
                                assert_eq!(
                                    observed.short, 1,
                                    "{name}: {method} {target} {headers:?} {reason}"
                                );
                            }
                            *answered.entry(reason).or_default() += observed.short;
                        }
                    }
                }
                // A backend that fails: the general path answers and counts the rules once.
                pair.same(name, b"!", "GET", "/failing/admin", &[("Cookie", "sid=1")])
                    .await;
            }
        }
        for reason in ["cache_hit", "cache_rule", "cache_rule_cookie"] {
            assert!(answered[reason] > 25, "{answered:?}");
        }
    }

    #[tokio::test]
    async fn rules_on_replaced_headers_use_the_general_path() {
        let set = |name: &str| {
            serde_json::json!({"id": "edit", "stage": "request", "actions": [
            {"type": "set_request_header", "name": name, "value": "1"}, {"type": "pass"}]})
        };
        let test = |name: &str| {
            serde_json::json!({"id": "edit", "stage": "request", "conditions": [
            {"field": "header", "name": name, "operator": "exists"}], "actions": [{"type": "pass"}]})
        };
        for (rule, short) in [
            (set("X-Test"), 1),
            (test("Forwarded"), 0),
            (test("X-Forwarded-Proto"), 0),
            (test("X-Request-Id"), 0),
            (test("X-Test"), 1),
        ] {
            let name = rule.to_string();
            let mut fixture = Fixture::with_config(
                serde_json::json!({"cache": {"enabled": true, "rules": [rule]}}),
                serde_json::json!({"cache": {"enabled": true}}),
            )
            .await;
            fixture.origin_replies(OK);
            let request = "GET / HTTP/1.1\r\nHost: app.test\r\nX-Test: 1\r\n\r\n";
            assert_eq!(
                fixture.send(request.as_bytes(), false).await.short,
                short,
                "{name}"
            );
        }
    }
}
