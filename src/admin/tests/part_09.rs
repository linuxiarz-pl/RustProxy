    #[tokio::test]
    async fn system_info_and_compact_live_status_reuse_existing_admin_session() {
        let (router, store, _dir, secret, _) = fixture().await;
        let cookie = format!("{}={secret}", auth::COOKIE_NAME);
        let info = router.clone().oneshot(request("/api/system-info")
            .header("cookie", &cookie).body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(info.status(), StatusCode::OK);
        let info = json_body(info).await;
        assert!(info.get("system").is_some());
        assert!(info.get("runtime").is_some());
        assert!(info.get("memory_accounting").is_some());
        assert!(info.get("config").is_none());
        let live = router.clone().oneshot(request("/api/status?view=live")
            .header("cookie", &cookie).body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(live.status(), StatusCode::OK);
        let live = json_body(live).await;
        assert!(live.get("metrics").is_some());
        assert!(live.get("backend_pools").is_some());
        assert!(live["listeners"].get("active_endpoints").is_some());
        assert!(live.get("system").is_none());
        assert!(live.get("memory_accounting").is_none());
        assert!(live.get("administration").is_none());
        let complete = router.clone().oneshot(request("/api/status")
            .header("cookie", &cookie).body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(complete.status(), StatusCode::OK);
        assert!(json_body(complete).await.get("system").is_some());
        let invalid = router.clone().oneshot(request("/api/status?view=unknown")
            .header("cookie", &cookie).body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(invalid.status(), StatusCode::BAD_REQUEST);
        let bad_sse = router.oneshot(request("/api/events?interval=4")
            .header("cookie", &cookie).body(Body::empty()).unwrap()).await.unwrap();
        assert_eq!(bad_sse.status(), StatusCode::UNPROCESSABLE_ENTITY);
        store.close().await;
    }


    #[test]
    fn defaults_and_partial_legacy_refresh_documents() {
        let previous = serde_json::to_value(AdminPreferences::default()).unwrap();
        let mut legacy = previous.as_object().unwrap().clone();
        legacy.remove("refresh");
        let loaded: AdminPreferences = serde_json::from_value(Value::Object(legacy)).unwrap();
        assert_eq!(loaded.refresh, RefreshPreferences::default());
        let partial: RefreshPreferences = serde_json::from_str(r#"{"traffic_seconds":0}"#).unwrap();
        assert_eq!(partial.traffic_seconds, 0);
        assert_eq!(partial.system_info_seconds, 60);
        assert!(validate_admin_preferences(&loaded).is_ok());
    }

    #[test]
    fn refresh_values_are_allowlisted() {
        let mut value = RefreshPreferences::default();
        for seconds in [0, 4, 11, 65000] {
            value.overview_seconds = seconds;
            assert!(validate_refresh_preferences(&value).is_err());
        }
        value.overview_seconds = 1;
        for seconds in [1, 2, 4, 31] {
            value.traffic_seconds = seconds;
            assert!(validate_refresh_preferences(&value).is_err());
        }
        value.traffic_seconds = 0;
        value.cache_seconds = 0;
        value.system_info_seconds = 0;
        assert!(validate_refresh_preferences(&value).is_ok());
        value.system_info_seconds = 16;
        assert!(validate_refresh_preferences(&value).is_err());
        assert!(serde_json::from_str::<RefreshPreferences>(r#"{"unexpected":1}"#).is_err());
    }
