mod hash_tests {
    use super::*;

    fn policy() -> crate::config::ValidationPolicy {
        crate::config::ValidationPolicy {
            proxy_addr: "127.0.0.1:8080".parse().unwrap(),
            admin_addr: "127.0.0.1:9090".parse().unwrap(),
            tls_addr: None,
            cert_dir: None,
            data_dir: None,
        }
    }
    fn compile(value: serde_json::Value) -> anyhow::Result<crate::config::Snapshot> {
        let cfg = serde_json::from_value(value)?;
        crate::config::compile(cfg, 0, &policy())
    }
    fn shards(load_balancing: serde_json::Value) -> Arc<Pool> {
        compile(serde_json::json!({
            "listeners":{"endpoints":[{"id":"http","binding":{"address":"127.0.0.1:8080"}}]},
            "vhosts":[{
                "id":"files","frontend":{"hosts":["files.localhost"],"listener_ids":["http"]},
                "backends":[
                    {"id":"s1","url":"http://127.0.0.1:9001","allow_private":true},
                    {"id":"s2","url":"http://127.0.0.1:9002","allow_private":true},
                    {"id":"s3","url":"http://127.0.0.1:9003","allow_private":true}],
                "load_balancing":load_balancing
            }]
        }))
        .unwrap()
        .pools[0]
            .clone()
    }
    fn uri(value: &str) -> http::Uri {
        value.parse().unwrap()
    }
    fn peer() -> IpAddr {
        "192.0.2.10".parse().unwrap()
    }
    fn pick(pool: &Pool, path: &str, headers: &HeaderMap) -> String {
        let selection = pool
            .select_uri(peer(), headers, Some(&uri(path)), false)
            .expect("selection");
        selection.lease.member.definition.id.clone()
    }

    #[test]
    fn hash_keys_follow_the_configured_source() {
        let mut headers = HeaderMap::new();
        headers.insert("host", "Files.Example.com:8443".parse().unwrap());
        headers.insert("x-tenant", "Acme".parse().unwrap());
        headers.insert("cookie", "a=1; session=XYZ; b=2".parse().unwrap());
        let request = uri("/music/Album/track.MP3?user=42&x");
        let key = |value: serde_json::Value| {
            let settings: HashSettings = serde_json::from_value(value).unwrap();
            settings.validate().unwrap();
            settings.key(peer(), &headers, Some(&request))
        };
        assert_eq!(key(serde_json::json!({})).as_deref(), Some("/music/Album/track.MP3"));
        assert_eq!(
            key(serde_json::json!({"ignore_case":true})).as_deref(),
            Some("/music/album/track.mp3")
        );
        assert_eq!(key(serde_json::json!({"path_depth":1})).as_deref(), Some("/music"));
        assert_eq!(key(serde_json::json!({"path_depth":2})).as_deref(), Some("/music/Album"));
        assert_eq!(
            key(serde_json::json!({"path_depth":9})).as_deref(),
            Some("/music/Album/track.MP3")
        );
        assert_eq!(
            key(serde_json::json!({"source":"uri"})).as_deref(),
            Some("/music/Album/track.MP3?user=42&x")
        );
        assert_eq!(
            key(serde_json::json!({"source":"host"})).as_deref(),
            Some("files.example.com")
        );
        assert_eq!(key(serde_json::json!({"source":"ip"})).as_deref(), Some("192.0.2.10"));
        assert_eq!(
            key(serde_json::json!({"source":"header","name":"X-Tenant"})).as_deref(),
            Some("Acme")
        );
        assert_eq!(
            key(serde_json::json!({"source":"cookie","name":"session"})).as_deref(),
            Some("XYZ")
        );
        assert_eq!(
            key(serde_json::json!({"source":"query","name":"user"})).as_deref(),
            Some("42")
        );
        assert_eq!(key(serde_json::json!({"source":"query","name":"x"})), None);
        assert_eq!(key(serde_json::json!({"source":"query","name":"missing"})), None);
        assert_eq!(key(serde_json::json!({"source":"cookie","name":"missing"})), None);
        assert_eq!(key(serde_json::json!({"source":"header","name":"x-missing"})), None);
        // HTTP/2 requests carry the authority in the URI.
        let settings: HashSettings = serde_json::from_value(serde_json::json!({"source":"host"})).unwrap();
        assert_eq!(
            settings
                .key(peer(), &HeaderMap::new(), Some(&uri("https://[2001:db8::1]:443/x")))
                .as_deref(),
            Some("2001:db8::1")
        );
        let mut v6 = HeaderMap::new();
        v6.insert("host", "[2001:db8::1]:8443".parse().unwrap());
        assert_eq!(settings.key(peer(), &v6, None).as_deref(), Some("2001:db8::1"));
    }

    #[test]
    fn hash_settings_are_validated() {
        let invalid = [
            serde_json::json!({"source":"header"}),
            serde_json::json!({"source":"header","name":"bad header"}),
            serde_json::json!({"source":"cookie","name":"a;b"}),
            serde_json::json!({"source":"path","name":"x"}),
            serde_json::json!({"path_depth":33}),
            serde_json::json!({"balance_factor":100}),
            serde_json::json!({"balance_factor":1001}),
            serde_json::json!({"fallback":"hash"}),
            serde_json::json!({"fallback":"ip_hash"}),
        ];
        for value in invalid {
            let settings: HashSettings = serde_json::from_value(value.clone()).unwrap();
            assert!(settings.validate().is_err(), "{value} should be rejected");
        }
        assert!(serde_json::from_value::<HashSettings>(serde_json::json!({"unknown":1})).is_err());
        let ok: HashSettings =
            serde_json::from_value(serde_json::json!({"balance_factor":125,"fallback":"random"})).unwrap();
        ok.validate().unwrap();
    }

    #[test]
    fn default_settings_serialize_without_hash_block() {
        let value = serde_json::to_value(Settings::default()).unwrap();
        assert!(value.get("hash").is_none());
        let mut settings = Settings::default();
        settings.algorithm = Algorithm::Hash;
        settings.hash.source = HashSource::Cookie;
        settings.hash.name = Some("sid".into());
        let value = serde_json::to_value(&settings).unwrap();
        assert_eq!(value["algorithm"], "hash");
        assert_eq!(value["hash"]["source"], "cookie");
        let back: Settings = serde_json::from_value(value).unwrap();
        assert_eq!(back.hash, settings.hash);
    }

    #[test]
    fn path_hash_is_stable_and_spreads_keys() {
        let pool = shards(serde_json::json!({"algorithm":"hash","health_check":{"mode":"off"}}));
        let mut counts = std::collections::HashMap::<String, usize>::new();
        for n in 0..3000 {
            let path = format!("/media/{n}.mp3");
            let first = pick(&pool, &path, &HeaderMap::new());
            for _ in 0..3 {
                assert_eq!(pick(&pool, &path, &HeaderMap::new()), first);
            }
            *counts.entry(first).or_default() += 1;
        }
        assert_eq!(counts.len(), 3);
        for (member, count) in counts {
            assert!((800..=1200).contains(&count), "{member} got {count} of 3000 keys");
        }
    }

    #[test]
    fn removing_a_member_only_moves_its_own_keys() {
        let pool = shards(serde_json::json!({"algorithm":"hash","health_check":{"mode":"off"}}));
        let paths: Vec<String> = (0..600).map(|n| format!("/f/{n}")).collect();
        let before: Vec<String> = paths.iter().map(|p| pick(&pool, p, &HeaderMap::new())).collect();
        let down = pool.members.iter().find(|m| m.definition.id == "s2").unwrap();
        down.state.set_healthy_for_test(false);
        for (path, previous) in paths.iter().zip(&before) {
            let now = pick(&pool, path, &HeaderMap::new());
            if previous == "s2" {
                assert_ne!(now, "s2");
            } else {
                assert_eq!(&now, previous, "{path} moved although its member stayed up");
            }
        }
        down.state.set_healthy_for_test(true);
        for (path, previous) in paths.iter().zip(&before) {
            assert_eq!(&pick(&pool, path, &HeaderMap::new()), previous);
        }
    }

    #[test]
    fn weights_shift_the_share_of_keys() {
        let pool = compile(serde_json::json!({
            "listeners":{"endpoints":[{"id":"http","binding":{"address":"127.0.0.1:8080"}}]},
            "vhosts":[{
                "id":"w","frontend":{"hosts":["w.localhost"],"listener_ids":["http"]},
                "backends":[
                    {"id":"big","url":"http://127.0.0.1:9001","allow_private":true,"weight":3},
                    {"id":"small","url":"http://127.0.0.1:9002","allow_private":true,"weight":1}],
                "load_balancing":{"algorithm":"hash","health_check":{"mode":"off"}}
            }]
        }))
        .unwrap()
        .pools[0]
            .clone();
        let big = (0..4000)
            .filter(|n| pick(&pool, &format!("/k/{n}"), &HeaderMap::new()) == "big")
            .count();
        assert!((2700..=3300).contains(&big), "weight 3:1 gave {big} of 4000");
    }

    #[test]
    fn missing_key_uses_fallback_algorithm() {
        let pool = shards(serde_json::json!({
            "algorithm":"hash","slow_start_seconds":0,
            "hash":{"source":"cookie","name":"sid","fallback":"round_robin"},
            "health_check":{"mode":"off"}
        }));
        let mut seen = std::collections::HashSet::new();
        for _ in 0..6 {
            seen.insert(pick(&pool, "/", &HeaderMap::new()));
        }
        assert_eq!(seen.len(), 3, "round robin fallback should visit every member");
        let mut headers = HeaderMap::new();
        headers.insert("cookie", "sid=user-7".parse().unwrap());
        let first = pick(&pool, "/", &headers);
        for _ in 0..10 {
            assert_eq!(pick(&pool, "/other", &headers), first);
        }
        assert_eq!(pool.preview(peer(), &headers, None).0.as_deref(), Some(first.as_str()));
        assert!(!pool.hashes_request_uri());
    }

    #[test]
    fn bounded_load_moves_overflow_to_the_next_member_for_the_key() {
        let pool = shards(serde_json::json!({
            "algorithm":"hash","hash":{"balance_factor":125},"health_check":{"mode":"off"}
        }));
        let path = "/hot/object.mp3";
        let owner = pool.preview(peer(), &HeaderMap::new(), Some(&uri(path))).0.unwrap();
        let mut leases = Vec::new();
        // Keep the owner busy: with 125% and 3 members its cap is soon exceeded.
        for _ in 0..4 {
            let selection = pool.select_uri(peer(), &HeaderMap::new(), Some(&uri(path)), false).unwrap();
            leases.push(selection);
        }
        let owners: std::collections::HashSet<_> = leases
            .iter()
            .map(|s| s.lease.member.definition.id.clone())
            .collect();
        assert!(owners.contains(&owner));
        assert!(owners.len() > 1, "bounded load should spill a hot key: {owners:?}");
        drop(leases);
        assert_eq!(pick(&pool, path, &HeaderMap::new()), owner);
    }

    #[test]
    fn random_two_choices_only_uses_eligible_members() {
        let pool = shards(serde_json::json!({"algorithm":"random","slow_start_seconds":0,"health_check":{"mode":"off"}}));
        pool.members[0].state.set_healthy_for_test(false);
        let mut seen = std::collections::HashSet::new();
        for _ in 0..200 {
            let selection = pool.select(peer(), &HeaderMap::new(), false).unwrap();
            seen.insert(selection.lease.member.definition.id.clone());
        }
        assert!(!seen.contains("s1"));
        assert_eq!(seen.len(), 2);
    }

    #[test]
    fn ip_hash_keeps_previous_member_mapping() {
        // Same inputs and formula as before 0.40.2: pool id | client IP | member id.
        let pool = shards(serde_json::json!({"algorithm":"ip_hash","health_check":{"mode":"off"}}));
        let expected = pool
            .members
            .iter()
            .min_by(|a, b| {
                rendezvous_score("files", "192.0.2.10", &a.definition.id, 1)
                    .total_cmp(&rendezvous_score("files", "192.0.2.10", &b.definition.id, 1))
            })
            .unwrap()
            .definition
            .id
            .clone();
        let selection = pool.select(peer(), &HeaderMap::new(), false).unwrap();
        assert_eq!(selection.lease.member.definition.id, expected);
    }

    /// Reference values shared with `tools/dev/test_balance_simulator.js` (fixture `tests/fixtures/balance_rendezvous_vectors.txt`), which checks
    /// that the panel simulator ranks members exactly like the proxy.
    #[test]
    fn rendezvous_reference_vectors() {
        let order = |key: &str| {
            let mut ids = vec![("s1", 1u16), ("s2", 1), ("s3", 2)];
            ids.sort_by(|a, b| {
                rendezvous_score("files", key, a.0, a.1).total_cmp(&rendezvous_score("files", key, b.0, b.1))
            });
            ids.into_iter().map(|(id, _)| id).collect::<Vec<_>>().join(",")
        };
        let vectors: Vec<(String, String)> = ["/a.mp3", "/music/b.mp3", "/c", "tenant-42", "192.0.2.10"]
            .iter()
            .map(|key| (key.to_string(), order(key)))
            .collect();
        let rendered = vectors
            .iter()
            .map(|(k, v)| format!("{k}={v}"))
            .collect::<Vec<_>>()
            .join(";");
        let expected = include_str!("../../tests/fixtures/balance_rendezvous_vectors.txt").trim();
        assert_eq!(rendered, expected);
    }

    #[test]
    fn location_backend_group_balances_by_path_and_shares_member_state() {
        let snapshot = compile(serde_json::json!({
            "listeners":{"endpoints":[{"id":"http","binding":{"address":"127.0.0.1:8080"}}]},
            "vhosts":[{
                "id":"site","frontend":{"hosts":["site.localhost"],"listener_ids":["http"]},
                "backends":[
                    {"id":"app","url":"http://127.0.0.1:9000","allow_private":true},
                    {"id":"mp3_1","url":"http://127.0.0.1:9011","allow_private":true,"pool_eligible":false},
                    {"id":"mp3_2","url":"http://127.0.0.1:9012","allow_private":true,"pool_eligible":false},
                    {"id":"mp3_3","url":"http://127.0.0.1:9013","allow_private":true,"pool_eligible":false}],
                "load_balancing":{"algorithm":"least_connections","health_check":{"mode":"off"},
                    "sticky":{"mode":"cookie"}},
                "routes":[{
                    "id":"mp3","path_prefix":"\\.mp3$","match_type":"regex_insensitive",
                    "backend_ids":["mp3_1","mp3_2","mp3_3"],
                    "load_balancing":{"algorithm":"hash","hash":{"source":"path"}}
                }]
            }]
        }))
        .unwrap();
        let vhost_pool = snapshot.pools[0].clone();
        let route = snapshot.select("site.localhost", "/music/song.MP3").expect("mp3 route");
        let pool = route.pool.clone().unwrap();
        assert_eq!(pool.route.as_deref(), Some("mp3"));
        assert_eq!(pool.members.len(), 3);
        assert!(!pool.cookie_affinity(), "location balancing replaces vhost affinity");
        assert!(pool.hashes_request_uri());
        for member in &pool.members {
            let shared = vhost_pool
                .members
                .iter()
                .find(|m| m.definition.id == member.definition.id)
                .unwrap();
            assert!(Arc::ptr_eq(&member.state, &shared.state));
        }
        let mut owners = std::collections::HashSet::new();
        for n in 0..60 {
            let path = format!("/music/{n}.mp3");
            let a = pick(&pool, &path, &HeaderMap::new());
            assert_eq!(pick(&pool, &path, &HeaderMap::new()), a);
            assert!(a.starts_with("mp3_"));
            owners.insert(a);
        }
        assert_eq!(owners.len(), 3);
        // The vhost pool itself never uses location-only backends.
        for _ in 0..10 {
            let selection = vhost_pool.select(peer(), &HeaderMap::new(), false).unwrap();
            assert_eq!(selection.lease.member.definition.id, "app");
        }
        // Main pages still go to the vhost pool.
        let main = snapshot.select("site.localhost", "/index.html").unwrap();
        assert!(Arc::ptr_eq(main.pool.as_ref().unwrap(), &vhost_pool));
        // Affinity cookies of the vhost pool are not forwarded by the location pool.
        let mut headers = HeaderMap::new();
        headers.insert("cookie", "RP_AFFINITY_site=abc; keep=1".parse().unwrap());
        pool.strip_affinity(&mut headers);
        assert_eq!(headers.get("cookie").unwrap(), "keep=1");
    }

    #[test]
    fn location_group_without_override_inherits_vhost_balancing() {
        let snapshot = compile(serde_json::json!({
            "listeners":{"endpoints":[{"id":"http","binding":{"address":"127.0.0.1:8080"}}]},
            "vhosts":[{
                "id":"site","frontend":{"hosts":["site.localhost"],"listener_ids":["http"]},
                "backends":[
                    {"id":"a","url":"http://127.0.0.1:9001","allow_private":true},
                    {"id":"b","url":"http://127.0.0.1:9002","allow_private":true},
                    {"id":"c","url":"http://127.0.0.1:9003","allow_private":true}],
                "load_balancing":{"algorithm":"round_robin","slow_start_seconds":0,"health_check":{"mode":"off"},
                    "sticky":{"mode":"cookie"}},
                "routes":[{"id":"api","path_prefix":"/api","backend_ids":["b","c"]}]
            }]
        }))
        .unwrap();
        let pool = snapshot.select("site.localhost", "/api/x").unwrap().pool.clone().unwrap();
        assert_eq!(pool.settings.algorithm, Algorithm::RoundRobin);
        assert!(pool.cookie_affinity());
        let selection = pool.select(peer(), &HeaderMap::new(), false).unwrap();
        let cookie = selection.cookie.unwrap();
        assert!(cookie.to_str().unwrap().starts_with("RP_AFFINITY_site__api="));
        // The vhost pool strips location affinity cookies before the origin.
        let mut headers = HeaderMap::new();
        headers.insert("cookie", "RP_AFFINITY_site__api=x; app=1".parse().unwrap());
        snapshot.pools[0].strip_affinity(&mut headers);
        assert_eq!(headers.get("cookie").unwrap(), "app=1");
    }

    #[test]
    fn invalid_location_groups_are_rejected() {
        let base = |route: serde_json::Value| {
            serde_json::json!({
                "listeners":{"endpoints":[{"id":"http","binding":{"address":"127.0.0.1:8080"}}]},
                "vhosts":[{
                    "id":"site","frontend":{"hosts":["site.localhost"],"listener_ids":["http"]},
                    "backends":[
                        {"id":"a","url":"http://127.0.0.1:9001","allow_private":true},
                        {"id":"b","url":"http://127.0.0.1:9002","allow_private":true}],
                    "load_balancing":{"health_check":{"mode":"off"}},
                    "routes":[route]
                }]
            })
        };
        for route in [
            serde_json::json!({"id":"x","path_prefix":"/x","backend_ids":["missing"]}),
            serde_json::json!({"id":"x","path_prefix":"/x","backend_ids":["a","a"]}),
            serde_json::json!({"id":"x","path_prefix":"/x","backend_id":"a","backend_ids":["b"]}),
            serde_json::json!({"id":"x","path_prefix":"/x","backend_id":"a","load_balancing":{"algorithm":"hash"}}),
            serde_json::json!({"id":"x","path_prefix":"/x","load_balancing":{"algorithm":"hash","hash":{"source":"header"}}}),
            serde_json::json!({"id":"x","path_prefix":"/x","load_balancing":{"algorithm":"hash","hash":{"balance_factor":50}}}),
        ] {
            assert!(compile(base(route.clone())).is_err(), "{route} should be rejected");
        }
        assert!(compile(base(serde_json::json!({
            "id":"x","path_prefix":"/x","backend_ids":["a","b"],
            "load_balancing":{"algorithm":"hash","hash":{"source":"query","name":"id","fallback":"least_connections"}}
        })))
        .is_ok());
    }
}
