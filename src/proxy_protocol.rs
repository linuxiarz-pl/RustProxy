//! PROXY protocol, versions 1 (text) and 2 (binary): the address of the client, sent before
//! the first byte of a connection by a load balancer that stands in front.
//!
//! Specification: <https://www.haproxy.org/download/2.8/doc/proxy-protocol.txt>
use anyhow::{ensure, Context, Result};
use ipnet::IpNet;
use serde::{Deserialize, Serialize};
use std::{
    io,
    net::{IpAddr, Ipv4Addr, Ipv6Addr, SocketAddr},
};
use tokio::{io::AsyncReadExt, net::TcpStream};

const SIGNATURE: [u8; 12] = *b"\r\n\r\n\0\r\nQUIT\n";
/// Longest version 1 header, including the line end.
const MAX_TEXT: usize = 107;
/// Addresses and extensions of a version 2 header. Real senders use a few hundred bytes.
const MAX_BINARY: usize = 4096;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "lowercase")]
pub enum Version {
    V1,
    V2,
}

/// Senders whose headers are believed, common to all listeners and streams.
#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(default, deny_unknown_fields)]
pub struct Settings {
    pub trusted: Vec<String>,
}
impl Settings {
    pub fn is_empty(&self) -> bool {
        self.trusted.is_empty()
    }
    pub fn compile(&self) -> Result<Vec<IpNet>> {
        ensure!(
            self.trusted.len() <= 64,
            "at most 64 trusted PROXY protocol senders"
        );
        self.trusted
            .iter()
            .map(|value| {
                let value = value.trim();
                ensure!(value.len() <= 64, "PROXY protocol sender is too long");
                let network: IpNet = match value.parse::<IpAddr>() {
                    Ok(address) => address.into(),
                    Err(_) => value
                        .parse()
                        .with_context(|| format!("invalid PROXY protocol sender {value:?}"))?,
                };
                ensure!(
                    network.prefix_len() != 0,
                    "PROXY protocol cannot be accepted from every address: any client could then choose its own address"
                );
                Ok(network)
            })
            .collect()
    }
}

pub fn trusts(networks: &[IpNet], sender: IpAddr) -> bool {
    let sender = crate::vhost::canonical_ip(sender);
    networks.iter().any(|network| network.contains(&sender))
}

fn invalid(text: &'static str) -> io::Error {
    io::Error::new(io::ErrorKind::InvalidData, text)
}

/// Reads the header and nothing behind it. `None` means that the header names no client: health
/// checks of the load balancer, or a protocol without addresses.
pub async fn read(stream: &mut TcpStream) -> io::Result<Option<SocketAddr>> {
    // The shortest header of either version is longer than this.
    let mut start = [0u8; 12];
    stream.read_exact(&mut start).await?;
    if start == SIGNATURE {
        let mut fixed = [0u8; 4];
        stream.read_exact(&mut fixed).await?;
        let length = u16::from_be_bytes([fixed[2], fixed[3]]) as usize;
        if length > MAX_BINARY {
            return Err(invalid("PROXY header is too long"));
        }
        let mut rest = vec![0u8; length];
        stream.read_exact(&mut rest).await?;
        return parse_binary(fixed[0], fixed[1], &rest);
    }
    if !start.starts_with(b"PROXY ") {
        return Err(invalid("PROXY header is missing"));
    }
    let mut line = start.to_vec();
    while !line.ends_with(b"\n") {
        let mut next = [0u8; MAX_TEXT];
        let left = MAX_TEXT.saturating_sub(line.len());
        if left == 0 {
            return Err(invalid("PROXY header is too long"));
        }
        // Look first: bytes behind the line belong to the connection itself.
        let seen = stream.peek(&mut next[..left]).await?;
        if seen == 0 {
            return Err(io::ErrorKind::UnexpectedEof.into());
        }
        let take = next[..seen]
            .iter()
            .position(|byte| *byte == b'\n')
            .map_or(seen, |end| end + 1);
        stream.read_exact(&mut next[..take]).await?;
        line.extend_from_slice(&next[..take]);
    }
    parse_text(&line)
}

fn parse_text(line: &[u8]) -> io::Result<Option<SocketAddr>> {
    let malformed = || invalid("malformed PROXY header");
    let line = line.strip_suffix(b"\r\n").ok_or_else(malformed)?;
    let line = std::str::from_utf8(line).map_err(|_| malformed())?;
    let mut fields = line
        .strip_prefix("PROXY ")
        .ok_or_else(malformed)?
        .split(' ');
    let family = fields.next().ok_or_else(malformed)?;
    if family == "UNKNOWN" {
        return Ok(None);
    }
    let mut field = || fields.next().ok_or_else(malformed);
    let (source, target, source_port, target_port) = (field()?, field()?, field()?, field()?);
    if fields.next().is_some() {
        return Err(malformed());
    }
    let port = |text: &str| {
        let plain = text.bytes().all(|byte| byte.is_ascii_digit())
            && (text == "0" || !text.starts_with('0'));
        text.parse::<u16>()
            .ok()
            .filter(|_| plain)
            .ok_or_else(malformed)
    };
    port(target_port)?;
    let address = match family {
        "TCP4" => {
            target.parse::<Ipv4Addr>().map_err(|_| malformed())?;
            IpAddr::V4(source.parse().map_err(|_| malformed())?)
        }
        "TCP6" => {
            target.parse::<Ipv6Addr>().map_err(|_| malformed())?;
            IpAddr::V6(source.parse().map_err(|_| malformed())?)
        }
        _ => return Err(malformed()),
    };
    client(address, port(source_port)?).map(Some)
}

fn parse_binary(command: u8, family: u8, rest: &[u8]) -> io::Result<Option<SocketAddr>> {
    match command {
        // LOCAL: the load balancer speaks for itself.
        0x20 => return Ok(None),
        0x21 => {}
        _ => return Err(invalid("unsupported PROXY version or command")),
    }
    let short = || invalid("PROXY header is too short for its address family");
    match family {
        0x11 => {
            let bytes = rest.get(..12).ok_or_else(short)?;
            let source: [u8; 4] = bytes[..4].try_into().expect("four bytes");
            client(
                IpAddr::V4(source.into()),
                u16::from_be_bytes([bytes[8], bytes[9]]),
            )
            .map(Some)
        }
        0x21 => {
            let bytes = rest.get(..36).ok_or_else(short)?;
            let source: [u8; 16] = bytes[..16].try_into().expect("sixteen bytes");
            client(
                IpAddr::V6(source.into()),
                u16::from_be_bytes([bytes[32], bytes[33]]),
            )
            .map(Some)
        }
        // Unspecified, datagram and Unix addresses: valid, but no IP client.
        0x00 | 0x12 | 0x22 | 0x31 | 0x32 => Ok(None),
        _ => Err(invalid("unknown PROXY address family")),
    }
}

/// An address that cannot be a client would confuse access rules.
fn client(address: IpAddr, port: u16) -> io::Result<SocketAddr> {
    let address = crate::vhost::canonical_ip(address);
    if address.is_unspecified() || address.is_multicast() {
        return Err(invalid("PROXY header names an impossible client address"));
    }
    Ok(SocketAddr::new(address, port))
}

/// Header for a new connection. Without a client (health checks, background refreshes) it says
/// that the proxy speaks for itself.
pub fn header(version: Version, connection: Option<(SocketAddr, SocketAddr)>) -> Vec<u8> {
    let addresses = connection.map(|(client, local)| {
        let plain = |address: SocketAddr| {
            SocketAddr::new(crate::vhost::canonical_ip(address.ip()), address.port())
        };
        (plain(client), plain(local))
    });
    match version {
        Version::V1 => match addresses {
            None => b"PROXY UNKNOWN\r\n".to_vec(),
            Some((SocketAddr::V4(client), SocketAddr::V4(local))) => format!(
                "PROXY TCP4 {} {} {} {}\r\n",
                client.ip(),
                local.ip(),
                client.port(),
                local.port()
            )
            .into_bytes(),
            Some((client, local)) => format!(
                "PROXY TCP6 {} {} {} {}\r\n",
                six(client.ip()),
                six(local.ip()),
                client.port(),
                local.port()
            )
            .into_bytes(),
        },
        Version::V2 => {
            let mut out = SIGNATURE.to_vec();
            match addresses {
                None => out.extend_from_slice(&[0x20, 0x00, 0, 0]),
                Some((SocketAddr::V4(client), SocketAddr::V4(local))) => {
                    out.extend_from_slice(&[0x21, 0x11, 0, 12]);
                    out.extend_from_slice(&client.ip().octets());
                    out.extend_from_slice(&local.ip().octets());
                    out.extend_from_slice(&client.port().to_be_bytes());
                    out.extend_from_slice(&local.port().to_be_bytes());
                }
                Some((client, local)) => {
                    out.extend_from_slice(&[0x21, 0x21, 0, 36]);
                    out.extend_from_slice(&six(client.ip()).octets());
                    out.extend_from_slice(&six(local.ip()).octets());
                    out.extend_from_slice(&client.port().to_be_bytes());
                    out.extend_from_slice(&local.port().to_be_bytes());
                }
            }
            out
        }
    }
}

/// Both addresses of a header have one family.
fn six(address: IpAddr) -> Ipv6Addr {
    match address {
        IpAddr::V4(address) => address.to_ipv6_mapped(),
        IpAddr::V6(address) => address,
    }
}

tokio::task_local! {
    /// Client and local address of the request that opens a backend connection.
    pub static CONNECTION: (SocketAddr, SocketAddr);
}
pub fn current() -> Option<(SocketAddr, SocketAddr)> {
    CONNECTION.try_with(|connection| *connection).ok()
}

#[cfg(test)]
mod tests {
    use super::*;
    use tokio::{io::AsyncWriteExt, net::TcpListener};

    /// Sends `bytes` in pieces and returns the result with the bytes left on the connection.
    async fn receive(pieces: &[&[u8]]) -> (io::Result<Option<SocketAddr>>, Vec<u8>) {
        let listener = TcpListener::bind("127.0.0.1:0").await.unwrap();
        let mut sender = TcpStream::connect(listener.local_addr().unwrap())
            .await
            .unwrap();
        sender.set_nodelay(true).unwrap();
        let (mut stream, _) = listener.accept().await.unwrap();
        let send = async {
            for piece in pieces {
                sender.write_all(piece).await.unwrap();
                tokio::time::sleep(std::time::Duration::from_millis(5)).await;
            }
            sender.shutdown().await.unwrap();
        };
        let (result, ()) = tokio::join!(read(&mut stream), send);
        let mut rest = Vec::new();
        if result.is_ok() {
            stream.read_to_end(&mut rest).await.unwrap();
        }
        (result, rest)
    }

    #[tokio::test]
    async fn headers_are_read_exactly() {
        let four: SocketAddr = "192.0.2.7:50000".parse().unwrap();
        let six: SocketAddr = "[2001:db8::7]:50000".parse().unwrap();
        let local_four: SocketAddr = "198.51.100.1:443".parse().unwrap();
        let local_six: SocketAddr = "[2001:db8::1]:443".parse().unwrap();
        for version in [Version::V1, Version::V2] {
            for (connection, expected) in [
                (Some((four, local_four)), Some(four)),
                (Some((six, local_six)), Some(six)),
                // Mixed families travel as mapped IPv6 and arrive as IPv4.
                (Some((four, local_six)), Some(four)),
                (None, None),
            ] {
                let mut bytes = header(version, connection);
                let end = bytes.len();
                bytes.extend_from_slice(b"GET / HTTP/1.1\r\n");
                let (whole, rest) = receive(&[&bytes]).await;
                assert_eq!(
                    (whole.unwrap(), rest.as_slice()),
                    (expected, &b"GET / HTTP/1.1\r\n"[..])
                );
                for cut in [1, 11, 12, 13, end - 1, end] {
                    let (parts, rest) = receive(&[&bytes[..cut], &bytes[cut..]]).await;
                    assert_eq!(parts.unwrap(), expected, "{version:?} cut at {cut}");
                    assert_eq!(rest, b"GET / HTTP/1.1\r\n");
                }
            }
        }
    }

    #[tokio::test]
    async fn extensions_are_skipped() {
        let mut bytes = SIGNATURE.to_vec();
        bytes.extend_from_slice(&[
            0x21,
            0x11,
            0,
            12 + 5,
            192,
            0,
            2,
            7,
            198,
            51,
            100,
            1,
            0xc3,
            0x50,
            1,
            0xbb,
        ]);
        bytes.extend_from_slice(&[0x04, 0, 2, 9, 9]);
        bytes.extend_from_slice(b"rest");
        let (client, rest) = receive(&[&bytes]).await;
        assert_eq!(client.unwrap(), Some("192.0.2.7:50000".parse().unwrap()));
        assert_eq!(rest, b"rest");
    }

    #[tokio::test]
    async fn wrong_headers_are_refused() {
        let long = format!("PROXY TCP4 {}\r\n", "1".repeat(120));
        let mut huge = SIGNATURE.to_vec();
        huge.extend_from_slice(&[0x21, 0x11, 0xff, 0xff]);
        let binary = |bytes: &[u8]| [&SIGNATURE[..], bytes].concat();
        for bytes in [
            b"GET / HTTP/1.1\r\n\r\n".to_vec(),
            b"\x16\x03\x01\x02\x00\x01\x00\x01\xfc\x03\x03\x00".to_vec(),
            b"PROXY".to_vec(),
            b"PROXY TCP4 192.0.2.7 198.51.100.1 50000\r\n".to_vec(),
            b"PROXY TCP4 192.0.2.7 198.51.100.1 50000 443 1\r\n".to_vec(),
            b"PROXY TCP4 192.0.2.7 198.51.100.1 50000 443\n".to_vec(),
            b"PROXY TCP4  192.0.2.7 198.51.100.1 50000 443\r\n".to_vec(),
            b"PROXY TCP4 192.0.2.7 198.51.100.1 +5000 443\r\n".to_vec(),
            b"PROXY TCP4 192.0.2.7 198.51.100.1 050000 443\r\n".to_vec(),
            b"PROXY TCP4 192.0.2.7 198.51.100.1 65536 443\r\n".to_vec(),
            b"PROXY TCP4 2001:db8::7 198.51.100.1 50000 443\r\n".to_vec(),
            b"PROXY TCP6 192.0.2.7 2001:db8::1 50000 443\r\n".to_vec(),
            b"PROXY TCP4 0.0.0.0 198.51.100.1 50000 443\r\n".to_vec(),
            b"PROXY UDP4 192.0.2.7 198.51.100.1 50000 443\r\n".to_vec(),
            long.into_bytes(),
            huge,
            binary(&[0x11, 0x11, 0, 0]),
            binary(&[0x22, 0x11, 0, 0]),
            binary(&[0x21, 0x41, 0, 0]),
            binary(&[0x21, 0x11, 0, 4, 1, 2, 3, 4]),
            binary(&[0x21, 0x11, 0, 12, 1, 2]),
        ] {
            let (result, _) = receive(&[&bytes]).await;
            assert!(result.is_err(), "{:?}", String::from_utf8_lossy(&bytes));
        }
    }

    #[test]
    fn senders_must_be_named() {
        let compile = |items: &[&str]| {
            Settings {
                trusted: items.iter().map(|item| item.to_string()).collect(),
            }
            .compile()
        };
        let networks = compile(&["10.0.0.0/8", "192.0.2.1", "2001:db8::/32"]).unwrap();
        assert!(trusts(&networks, "::ffff:10.1.2.3".parse().unwrap()));
        assert!(trusts(&networks, "192.0.2.1".parse().unwrap()));
        assert!(!trusts(&networks, "192.0.2.2".parse().unwrap()));
        assert!(
            compile(&["0.0.0.0/0"]).is_err()
                && compile(&["::/0"]).is_err()
                && compile(&["x"]).is_err()
        );
    }
}
