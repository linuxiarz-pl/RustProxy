mod tests {
    use super::*;

    fn host(kind: crate::pages::Kind, status: u16) -> Host {
        Host {
            id: "missing".into(),
            name: "Missing".into(),
            enabled: true,
            http2_enabled: true,
            http3_enabled: true,
            frontend: crate::vhost::Frontend {
                hosts: vec!["missing.example".into()],
                listener_ids: vec!["http".into()],
            },
            certificate_id: None,
            page: crate::pages::Page {
                kind,
                status: Some(status),
                html: if matches!(kind, crate::pages::Kind::Html) {
                    "<h1>missing</h1>".into()
                } else {
                    String::new()
                },
                redirect_to: String::new(),
            },
        }
    }

    #[test]
    fn local_hosts_accept_only_known_error_statuses() {
        assert!(host(crate::pages::Kind::Welcome, 404).validate().is_ok());
        assert!(host(crate::pages::Kind::Empty, 502).validate().is_ok());
        assert!(host(crate::pages::Kind::Html, 418).validate().is_err());
    }

    #[test]
    fn cloudflare_hosts_accept_all_pre_generated_error_codes() {
        for code in crate::pages::BUILTIN_ERROR_CODES {
            assert!(
                host(crate::pages::Kind::Cloudflare, code)
                    .validate()
                    .is_ok(),
                "{code}"
            );
        }
        assert!(host(crate::pages::Kind::Cloudflare, 418)
            .validate()
            .is_err());
    }

    #[test]
    fn styled_welcome_and_placeholder_keep_404_host_error_status_restrictions() {
        for kind in [crate::pages::Kind::CloudflareWelcome, crate::pages::Kind::CloudflarePlaceholder] {
            assert!(host(kind, 404).validate().is_ok());
            assert!(host(kind, 503).validate().is_ok());
            assert!(host(kind, 200).validate().is_err());
            assert!(host(kind, 204).validate().is_err());
        }
    }

    #[test]
    fn application_style_hosts_require_a_bundled_template() {
        for status in crate::pages::BUILTIN_ERROR_CODES {
            assert!(
                host(crate::pages::Kind::Builtin, status).validate().is_ok(),
                "{status}"
            );
        }
        assert!(host(crate::pages::Kind::Builtin, 418).validate().is_err());
    }
}
