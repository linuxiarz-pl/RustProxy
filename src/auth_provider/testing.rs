use crate::{config::ValidationPolicy, forwarding};
use http::HeaderMap;
use tokio::io::{AsyncReadExt, AsyncWriteExt};

pub(crate) fn policy() -> ValidationPolicy {
    ValidationPolicy {
        proxy_addr: "127.0.0.1:8080".parse().unwrap(),
        admin_addr: "127.0.0.1:9090".parse().unwrap(),
        tls_addr: None,
        cert_dir: None,
        data_dir: None,
    }
}
pub(crate) fn context(incoming: &HeaderMap, host: &str) -> forwarding::Context {
    forwarding::Settings::default()
        .compile()
        .unwrap()
        .context(
            incoming,
            "192.0.2.20:34567".parse().unwrap(),
            "10.0.0.1:443".parse().unwrap(),
            true,
            &host.parse().unwrap(),
            &"/private?redirect=%2Fhome".parse().unwrap(),
        )
        .unwrap()
}
pub(crate) async fn spawn_mock(
    status: &str,
    response_headers: &str,
) -> (String, tokio::task::JoinHandle<String>) {
    let listener = tokio::net::TcpListener::bind("127.0.0.1:0").await.unwrap();
    let address = listener.local_addr().unwrap();
    let response = format!(
        "HTTP/1.1 {status}\r\nContent-Length: 0\r\nConnection: close\r\n{response_headers}\r\n"
    );
    let task = tokio::spawn(async move {
        let (mut stream, _) = listener.accept().await.unwrap();
        let mut bytes = Vec::new();
        let mut chunk = [0u8; 4096];
        loop {
            let n = stream.read(&mut chunk).await.unwrap();
            if n == 0 {
                break;
            }
            bytes.extend_from_slice(&chunk[..n]);
            if bytes.windows(4).any(|value| value == b"\r\n\r\n") {
                break;
            }
        }
        stream.write_all(response.as_bytes()).await.unwrap();
        String::from_utf8_lossy(&bytes).into_owned()
    });
    (format!("http://{address}"), task)
}
