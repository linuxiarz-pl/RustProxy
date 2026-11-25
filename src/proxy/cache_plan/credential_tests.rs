use super::*;
use crate::cache::{self, Cache, Ticket};
use axum::{body::Body, response::Response};
use http::{HeaderValue, StatusCode};
use http_body_util::BodyExt;
use std::{sync::Arc, time::Duration};
use tokio_util::sync::CancellationToken;

fn ticket(cache: &Cache, headers: &HeaderMap, variant: &str) -> Ticket {
    cache
        .ticket_scoped_for_config_variant(
            0,
            11,
            "credentials",
            "http",
            "credentials.example",
            "origin",
            "/same-url",
            headers,
            variant,
        )
        .unwrap()
}

async fn fill(cache: &Arc<Cache>, settings: &Settings, ticket: Ticket, body: String, legacy: bool) {
    let mut response = Response::new(Body::from(body));
    response.headers_mut().insert(
        "cache-control",
        HeaderValue::from_static("public, max-age=600"),
    );
    response
        .headers_mut()
        .insert("etag", HeaderValue::from_static("\"credential-test\""));
    response.headers_mut().insert(
        "vary",
        HeaderValue::from_static(if legacy {
            "Authorization"
        } else {
            "Cookie, Authorization"
        }),
    );
    let plan = cache::plan(StatusCode::OK, response.headers(), settings, Duration::ZERO).unwrap();
    cache
        .wrap(response, ticket, plan, settings)
        .into_body()
        .collect()
        .await
        .unwrap();
}

#[tokio::test]
async fn credential_partitions_reject_old_entries_and_survive_cold_restart() {
    let directory = tempfile::tempdir().unwrap();
    let settings = Settings {
        enabled: true,
        max_entries: 32,
        max_bytes: 2 * 1024 * 1024,
        max_object_bytes: 64 * 1024,
        cold_enabled: true,
        cold_max_entries: 64,
        cold_max_bytes: 4 * 1024 * 1024,
        ..Settings::default()
    };
    let shutdown = CancellationToken::new();
    let cache = Cache::start(
        11,
        Some(directory.path().to_path_buf()),
        settings.clone(),
        shutdown.clone(),
    );
    let mode = CachePlan::new(None, &settings, "/same-url", || true);
    const EXISTING_VARIANT: &str = "h:x-device=mobile\nhttp-policy:existing-dimension";

    let mut old_headers = HeaderMap::new();
    old_headers.insert("authorization", HeaderValue::from_static("Bearer alice"));
    let old = ticket(&cache, &old_headers, EXISTING_VARIANT);
    fill(
        &cache,
        &settings,
        old.clone(),
        "old auth-only representation".to_owned(),
        true,
    )
    .await;
    assert!(cache.get_tiered(&old, &settings).await.is_some());

    let mut cases = Vec::new();
    for cookie in [None, Some(""), Some("session=one"), Some("session=two")] {
        for authorization in [None, Some(""), Some("Bearer alice"), Some("Bearer bob")] {
            let mut headers = HeaderMap::new();
            if let Some(value) = cookie {
                headers.insert("cookie", HeaderValue::from_str(value).unwrap());
            }
            if let Some(value) = authorization {
                headers.insert("authorization", HeaderValue::from_str(value).unwrap());
            }
            let mut variant = EXISTING_VARIANT.to_owned();
            mode.partition_credentials(&headers, &mut variant);
            let key = ticket(&cache, &headers, &variant);
            assert!(
                cache.get_tiered(&key, &settings).await.is_none(),
                "new credential partition must not see an old or different entry"
            );
            assert!(
                cache.revalidation_tiered(&key).await.is_none(),
                "old validators must not cross credential partitions"
            );
            let body = format!("cookie={cookie:?};authorization={authorization:?}");
            fill(&cache, &settings, key.clone(), body.clone(), false).await;
            cases.push((headers, variant, key, body));
        }
    }
    assert_eq!(
        cache.view().entries,
        17,
        "all 16 credential variants and the legacy entry coexist"
    );
    for (_, _, key, body) in &cases {
        let hit = cache.get_tiered(key, &settings).await.unwrap();
        assert_eq!(
            hit.response.into_body().collect().await.unwrap().to_bytes(),
            body.as_bytes()
        );
    }
    assert_eq!(cache.flush_hot_to_cold().await, 17);
    assert_eq!(cache.view().entries, 0);
    shutdown.cancel();
    drop(cache);

    let restart_shutdown = CancellationToken::new();
    let restarted = Cache::start(
        11,
        Some(directory.path().to_path_buf()),
        settings.clone(),
        restart_shutdown.clone(),
    );
    assert_eq!(restarted.view().cold_entries, 17);
    for (headers, variant, _, body) in &cases {
        let key = ticket(&restarted, headers, variant);
        let hit = restarted
            .get_tiered(&key, &settings)
            .await
            .expect("credential variant survives COLD restart");
        assert_eq!(
            hit.response.into_body().collect().await.unwrap().to_bytes(),
            body.as_bytes()
        );
    }
    assert_eq!(restarted.view().cold_hits, 16);
    let mut unknown = old_headers.clone();
    unknown.insert(
        "cookie",
        HeaderValue::from_static("session=new-after-restart"),
    );
    let mut variant = EXISTING_VARIANT.to_owned();
    mode.partition_credentials(&unknown, &mut variant);
    let missing = ticket(&restarted, &unknown, &variant);
    assert!(restarted.get_tiered(&missing, &settings).await.is_none());
    assert!(restarted.revalidation_tiered(&missing).await.is_none());
    restart_shutdown.cancel();
}

#[test]
fn credential_partition_keeps_rule_dimensions_and_opaque_header_boundaries() {
    let settings = Settings::default();
    let forced = CachePlan::new(None, &settings, "/", || true);
    let lookup = CachePlan::new(None, &settings, "/", || false).with_vcl_cookie_lookup(true);
    let ordinary = CachePlan::new(None, &settings, "/", || false);
    let variant = |mode: CachePlan, headers: &HeaderMap, existing: &str| {
        let mut result = existing.to_owned();
        mode.partition_credentials(headers, &mut result);
        result
    };
    let empty = HeaderMap::new();
    assert_eq!(
        variant(ordinary, &empty, "h:x-device=mobile"),
        "h:x-device=mobile"
    );
    assert_ne!(
        variant(forced, &empty, "h:x-device=mobile"),
        variant(forced, &empty, "h:x-device=desktop")
    );
    assert_ne!(variant(forced, &empty, ""), variant(lookup, &empty, ""));
    let mut repeated = HeaderMap::new();
    repeated.append("cookie", HeaderValue::from_static("a=one"));
    repeated.append("cookie", HeaderValue::from_static("b=two"));
    let mut combined = HeaderMap::new();
    combined.insert("cookie", HeaderValue::from_static("a=one, b=two"));
    assert_ne!(
        variant(forced, &repeated, ""),
        variant(forced, &combined, "")
    );
    assert_ne!(
        variant(lookup, &repeated, ""),
        variant(lookup, &combined, "")
    );
    combined.insert("authorization", HeaderValue::from_static("Bearer alice"));
    assert!(!variant(forced, &combined, "").contains("alice"));
    let mut present_empty = HeaderMap::new();
    present_empty.insert("cookie", HeaderValue::from_static(""));
    assert_ne!(
        variant(lookup, &empty, ""),
        variant(lookup, &present_empty, "")
    );
}
