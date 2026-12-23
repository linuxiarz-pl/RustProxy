use http::Version;
use std::net::IpAddr;

#[derive(Clone)]
pub struct RequestContext {
    pub client_ip: IpAddr,
    pub client_port: Option<u16>,
    pub server_name: String,
    pub server_port: u16,
    pub tls: bool,
    pub version: Version,
    pub authenticated_user: Option<String>,
    /// The effective Server header policy is Hide: generated listings must not name the software.
    pub hide_server: bool,
}

pub(super) fn server_protocol(version: http::Version) -> &'static str {
    match version {
        http::Version::HTTP_09 => "HTTP/0.9",
        http::Version::HTTP_10 => "HTTP/1.0",
        http::Version::HTTP_11 => "HTTP/1.1",
        http::Version::HTTP_2 => "HTTP/2.0",
        http::Version::HTTP_3 => "HTTP/3.0",
        _ => "HTTP/1.1",
    }
}
