mod tests {
    use super::*;
    use http_body_util::BodyExt;
    fn headers(value: &str) -> HeaderMap {
        let mut h = HeaderMap::new();
        h.insert("cache-control", value.parse().unwrap());
        h
    }
    fn settings() -> Settings {
        Settings {
            enabled: true,
            varnish_compatible: false,
            ..Default::default()
        }
    }
    fn ticket(cache: &Cache, headers: &HeaderMap) -> Ticket {
        cache
            .ticket(1, "http", "example.test", "app", "/", headers)
            .unwrap()
    }
    async fn fill(cache: &Arc<Cache>, ticket: Ticket, data: &'static str, settings: &Settings) {
        let h = headers("max-age=60");
        let p = plan(StatusCode::OK, &h, settings, Duration::ZERO).unwrap();
        let mut r = Response::new(Body::from(data));
        *r.headers_mut() = h;
        cache
            .wrap(r, ticket, p, settings)
            .into_body()
            .collect()
            .await
            .unwrap();
    }
    include!("regression/freshness.rs");
    include!("regression/keys_and_vary.rs");
    include!("regression/static_cookie.rs");
    include!("regression/storage.rs");
    include!("regression/transforms.rs");
    include!("regression/statuses_and_tags.rs");
}
