mod renewal_regressions {
    use super::*;
    use crate::tls::AcmeCertificateKeyType;
    use crate::{
        auth::Auth,
        config::{self, Config, ValidationPolicy},
        db::Store,
    };
    fn fixture_pair(directory: &Path, source: &Path, name: &str, algorithm: AcmeCertificateKeyType) {
        let input_cert = source.join(format!("fixture-{name}.pem"));
        let input_key = source.join(format!("fixture-{name}.key"));
        if algorithm == AcmeCertificateKeyType::Rsa2048 {
            let result = std::process::Command::new("openssl")
                .args(["req", "-x509", "-newkey", "rsa:2048", "-sha256", "-nodes",
                    "-days", "7", "-subj", "/CN=example.org", "-addext",
                    "subjectAltName=DNS:example.org", "-keyout"])
                .arg(&input_key)
                .arg("-out")
                .arg(&input_cert)
                .output()
                .expect("OpenSSL is required by the RSA test fixture");
            assert!(result.status.success(), "OpenSSL RSA fixture generation failed");
        } else {
            let signature = match algorithm {
                AcmeCertificateKeyType::EcdsaP256 => &rcgen::PKCS_ECDSA_P256_SHA256,
                AcmeCertificateKeyType::EcdsaP384 => &rcgen::PKCS_ECDSA_P384_SHA384,
                AcmeCertificateKeyType::Rsa2048 => unreachable!(),
            };
            let signing_key = rcgen::KeyPair::generate_for(signature).unwrap();
            let certificate = rcgen::CertificateParams::new(vec!["example.org".into()])
                .unwrap()
                .self_signed(&signing_key)
                .unwrap();
            std::fs::write(&input_cert, certificate.pem()).unwrap();
            let mut options = std::fs::OpenOptions::new();
            options.write(true).create_new(true);
            #[cfg(unix)]
            {
                use std::os::unix::fs::OpenOptionsExt;
                options.mode(0o600);
            }
            use std::io::Write;
            options
                .open(&input_key)
                .unwrap()
                .write_all(signing_key.serialize_pem().as_bytes())
                .unwrap();
        }
        crate::tls::import(directory, name, input_cert, input_key).unwrap();
        let actual = crate::tls::certificate_metadata(directory, &format!("{name}.pem"))
            .unwrap()
            .key_algorithm;
        assert_eq!(actual.as_deref(), Some(algorithm.public_key_algorithm()));
    }

    pub(super) async fn configured_with_curves(
        automatic: bool,
        previous_curve: AcmeCertificateKeyType,
        next_curve: AcmeCertificateKeyType,
    ) -> (Arc<App>, tempfile::TempDir, Certificate, Value) {
        let directory = tempfile::tempdir().unwrap();
        let cert_dir = directory.path().join("certs");
        crate::tls::initialize_default(&cert_dir).unwrap();
        fixture_pair(&cert_dir, directory.path(), "acme-old", previous_curve);
        fixture_pair(&cert_dir, directory.path(), "acme-next", next_curve);
        let cert = Certificate {
            id: "site".into(),
            covered_hosts: Vec::new(),
            hosts: vec!["example.org".into()],
            cert_file: "acme-old.pem".into(),
            key_file: "acme-old.key".into(),
            issuer: Some(crate::tls::Issuer {
                provider: "cloudflare".into(),
                environment: "staging".into(),
                auto_renew: automatic,
                certificate_key_type: None,
            }),
        };
        let mut config = Config::default();
        config.tls.certificates.push(cert.clone());
        config.tls.default_certificate = Some(cert.id.clone());
        let policy = ValidationPolicy {
            proxy_addr: "127.0.0.1:8080".parse().unwrap(),
            admin_addr: "127.0.0.1:9090".parse().unwrap(),
            tls_addr: None,
            cert_dir: Some(cert_dir),
            data_dir: None,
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
            8,
            Duration::from_secs(2),
            Duration::from_secs(2),
            Duration::from_secs(30),
        );
        let output = serde_json::json!({"provider":"cloudflare", "environment":"staging", "certificate_id":"site",
            "domains":["example.org"], "cert_file":"acme-next.pem", "key_file":"acme-next.key", "changed":true});
        (app, directory, cert, output)
    }
    pub(super) async fn configured(
        automatic: bool,
    ) -> (Arc<App>, tempfile::TempDir, Certificate, Value) {
        configured_with_curves(
            automatic,
            AcmeCertificateKeyType::EcdsaP256,
            AcmeCertificateKeyType::EcdsaP256,
        )
        .await
    }
    async fn stop(app: Arc<App>) {
        app.shutdown.cancel();
        app.tunnels.close();
        app.tunnels.wait().await;
        app.store.close().await;
    }
    #[tokio::test]
    async fn docker_reconcile_skips_unchanged_effective_configuration() {
        let (app, directory, _original, _output) = configured(true).await;
        app.reconcile_docker().await.unwrap();
        let first = app.config.load_full();
        app.reconcile_docker().await.unwrap();
        assert!(Arc::ptr_eq(&first, &app.config.load_full()));
        std::thread::sleep(Duration::from_millis(20));
        let certs = directory.path().join("certs");
        for extension in ["pem", "key"] {
            std::fs::copy(
                certs.join(format!("acme-next.{extension}")),
                certs.join(format!("acme-old.{extension}")),
            )
            .unwrap();
        }
        app.reconcile_docker().await.unwrap();
        let reloaded = app.config.load_full();
        assert!(!Arc::ptr_eq(&first, &reloaded));
        app.reconcile_docker().await.unwrap();
        assert!(Arc::ptr_eq(&reloaded, &app.config.load_full()));
        app.reload_certificates().await.unwrap();
        let explicit = app.config.load_full();
        assert!(!Arc::ptr_eq(&reloaded, &explicit));
        app.reconcile_docker().await.unwrap();
        assert!(Arc::ptr_eq(&explicit, &app.config.load_full()));
        stop(app).await;
    }

    #[tokio::test]
    async fn renewed_pair_publishes_one_revision_and_preserves_bindings_and_old_files() {
        let (app, _directory, original, output) = configured(true).await;
        deploy_renewal(&app, &original, &output, true, None)
            .await
            .unwrap();
        let snapshot = app.config.load_full();
        assert_eq!(snapshot.envelope.revision, 1);
        let applied = &snapshot.envelope.config.tls.certificates[0];
        assert_eq!(applied.cert_file, "acme-next.pem");
        assert_eq!(applied.hosts, original.hosts);
        assert!(applied.issuer.as_ref().unwrap().auto_renew);
        assert_eq!(
            app.store.load().await.unwrap().config.tls.certificates[0].cert_file,
            "acme-next.pem"
        );
        assert!(app
            .policy
            .cert_dir
            .as_ref()
            .unwrap()
            .join("acme-old.key")
            .exists());
        stop(app).await;
    }
    #[tokio::test]
    async fn invalid_renewed_domain_never_changes_active_configuration() {
        let (app, _directory, original, mut output) = configured(true).await;
        output["domains"] = serde_json::json!(["unrelated.example.org"]);
        assert!(deploy_renewal(&app, &original, &output, true, None)
            .await
            .is_err());
        assert_eq!(app.config.load().envelope.revision, 0);
        assert_eq!(
            app.store.load().await.unwrap().config.tls.certificates[0].cert_file,
            original.cert_file
        );
        stop(app).await;
    }
    #[tokio::test]
    async fn operator_opt_out_wins_over_an_older_automatic_job() {
        let (app, _directory, mut original, output) = configured(false).await;
        original.issuer.as_mut().unwrap().auto_renew = true;
        assert_eq!(
            deploy_renewal(&app, &original, &output, true, None)
                .await
                .unwrap_err(),
            "acme.configuration_changed"
        );
        assert_eq!(app.config.load().envelope.revision, 0);
        deploy_renewal(&app, &original, &output, false, None)
            .await
            .unwrap();
        assert!(
            !app.config.load().envelope.config.tls.certificates[0]
                .issuer
                .as_ref()
                .unwrap()
                .auto_renew
        );
        stop(app).await;
    }
    #[tokio::test]
    async fn replacement_with_wrong_curve_does_not_replace_the_active_certificate() {
        let (app, _directory, original, output) = configured(true).await;
        let error = deploy_renewal(
            &app,
            &original,
            &output,
            false,
            Some(AcmeCertificateKeyType::EcdsaP384),
        )
        .await
        .unwrap_err();
        assert_eq!(error, "acme.certificate_key_mismatch");
        assert_eq!(app.config.load().envelope.revision, 0);
        assert_eq!(
            app.config.load().envelope.config.tls.certificates[0].cert_file,
            original.cert_file
        );
        assert_eq!(
            app.store.load().await.unwrap().config.tls.certificates[0].cert_file,
            original.cert_file
        );
        stop(app).await;
    }

    #[tokio::test]
    async fn key_change_requires_operator_forced_renewal_and_skips_identical_curve() {
        let (app, _directory, original, _) = configured(true).await;
        let error = Manager::renew(
            app.clone(),
            &original.id,
            "test".into(),
            false,
            false,
            false,
            Some(AcmeCertificateKeyType::EcdsaP384),
        )
        .await
        .unwrap_err();
        assert_eq!(error.1, "acme.key_change_requires_force");
        let error = Manager::renew(
            app.clone(),
            &original.id,
            "test".into(),
            false,
            true,
            false,
            Some(AcmeCertificateKeyType::EcdsaP256),
        )
        .await
        .unwrap_err();
        assert_eq!(error.1, "acme.key_change_same");
        stop(app).await;
    }

    #[tokio::test]
    async fn requesting_the_current_p384_curve_is_rejected_before_profile_loading() {
        let (app, _directory, original, _) = configured_with_curves(
            true,
            AcmeCertificateKeyType::EcdsaP384,
            AcmeCertificateKeyType::EcdsaP384,
        )
        .await;
        let error = Manager::renew(
            app.clone(),
            &original.id,
            "test".into(),
            false,
            true,
            false,
            Some(AcmeCertificateKeyType::EcdsaP384),
        )
        .await
        .unwrap_err();
        assert_eq!(error.1, "acme.key_change_same");
        stop(app).await;
    }

    #[tokio::test]
    async fn changing_from_p256_to_p384_persists_the_curve_and_keeps_old_files() {
        let (app, directory, original, output) = configured_with_curves(
            true,
            AcmeCertificateKeyType::EcdsaP256,
            AcmeCertificateKeyType::EcdsaP384,
        )
        .await;
        deploy_renewal(
            &app,
            &original,
            &output,
            false,
            Some(AcmeCertificateKeyType::EcdsaP384),
        )
        .await
        .unwrap();
        let snapshot = app.config.load_full();
        let installed = &snapshot.envelope.config.tls.certificates[0];
        assert_eq!(snapshot.envelope.revision, 1);
        assert_eq!(installed.cert_file, "acme-next.pem");
        assert_eq!(
            installed.issuer.as_ref().unwrap().certificate_key_type,
            Some(AcmeCertificateKeyType::EcdsaP384)
        );
        assert_eq!(
            crate::tls::certificate_metadata(&directory.path().join("certs"), &installed.cert_file)
                .unwrap()
                .key_algorithm
                .as_deref(),
            Some("ECDSA P-384")
        );
        let persisted = app.store.load().await.unwrap();
        assert_eq!(
            persisted.config.tls.certificates[0]
                .issuer
                .as_ref()
                .unwrap()
                .certificate_key_type,
            Some(AcmeCertificateKeyType::EcdsaP384)
        );
        assert!(directory.path().join("certs/acme-old.key").exists());
        stop(app).await;
    }

    #[tokio::test]
    async fn changing_from_p384_to_p256_persists_the_curve() {
        let (app, directory, original, output) = configured_with_curves(
            true,
            AcmeCertificateKeyType::EcdsaP384,
            AcmeCertificateKeyType::EcdsaP256,
        )
        .await;
        deploy_renewal(
            &app,
            &original,
            &output,
            false,
            Some(AcmeCertificateKeyType::EcdsaP256),
        )
        .await
        .unwrap();
        let snapshot = app.config.load_full();
        let installed = &snapshot.envelope.config.tls.certificates[0];
        assert_eq!(
            installed.issuer.as_ref().unwrap().certificate_key_type,
            Some(AcmeCertificateKeyType::EcdsaP256)
        );
        assert_eq!(
            crate::tls::certificate_metadata(&directory.path().join("certs"), &installed.cert_file)
                .unwrap()
                .key_algorithm
                .as_deref(),
            Some("ECDSA P-256")
        );
        stop(app).await;
    }

    #[tokio::test]
    async fn changing_from_ecdsa_to_rsa_2048_persists_the_algorithm() {
        let (app, directory, original, output) = configured_with_curves(
            true,
            AcmeCertificateKeyType::EcdsaP256,
            AcmeCertificateKeyType::Rsa2048,
        ).await;
        deploy_renewal(&app, &original, &output, false, Some(AcmeCertificateKeyType::Rsa2048))
            .await.unwrap();
        let snapshot = app.config.load_full();
        let installed = &snapshot.envelope.config.tls.certificates[0];
        assert_eq!(snapshot.envelope.revision, 1);
        assert_eq!(installed.issuer.as_ref().unwrap().certificate_key_type,
                   Some(AcmeCertificateKeyType::Rsa2048));
        assert_eq!(crate::tls::certificate_metadata(&directory.path().join("certs"), &installed.cert_file)
            .unwrap().key_algorithm.as_deref(), Some("RSA 2048"));
        assert_eq!(app.store.load().await.unwrap().config.tls.certificates[0]
            .issuer.as_ref().unwrap().certificate_key_type, Some(AcmeCertificateKeyType::Rsa2048));
        stop(app).await;
    }

    #[tokio::test]
    async fn rsa_to_ecdsa_migration_validates_and_preserves_old_certificate_on_error() {
        let (app, _directory, original, output) = configured_with_curves(
            true, AcmeCertificateKeyType::Rsa2048, AcmeCertificateKeyType::EcdsaP256,
        ).await;
        assert_eq!(deploy_renewal(&app, &original, &output, false,
                Some(AcmeCertificateKeyType::Rsa2048)).await.unwrap_err(),
            "acme.certificate_key_mismatch");
        assert_eq!(app.config.load().envelope.revision, 0);
        deploy_renewal(&app, &original, &output, false, Some(AcmeCertificateKeyType::EcdsaP256))
            .await.unwrap();
        assert_eq!(app.config.load().envelope.config.tls.certificates[0]
            .issuer.as_ref().unwrap().certificate_key_type,
            Some(AcmeCertificateKeyType::EcdsaP256));
        stop(app).await;
    }

    #[tokio::test]
    async fn renewal_rejects_a_curve_different_from_the_saved_choice() {
        let (app, _directory, mut original, output) = configured_with_curves(
            true,
            AcmeCertificateKeyType::EcdsaP384,
            AcmeCertificateKeyType::EcdsaP256,
        )
        .await;
        original.issuer.as_mut().unwrap().certificate_key_type =
            Some(AcmeCertificateKeyType::EcdsaP384);
        let error = deploy_renewal(&app, &original, &output, true, None)
            .await
            .unwrap_err();
        assert_eq!(error, "acme.certificate_key_mismatch");
        assert_eq!(app.config.load().envelope.revision, 0);
        stop(app).await;
    }

    #[test]
    fn legacy_issuers_accept_absent_certificate_key_type() {
        let old =
            serde_json::json!({"provider":"http01","environment":"production","auto_renew":true});
        let issuer: crate::tls::Issuer = serde_json::from_value(old).unwrap();
        assert_eq!(issuer.certificate_key_type, None);
        let mut current = issuer;
        current.certificate_key_type = Some(crate::tls::AcmeCertificateKeyType::EcdsaP384);
        assert_eq!(
            serde_json::to_value(current).unwrap()["certificate_key_type"],
            "ecdsa_p384"
        );
        let rsa: crate::tls::AcmeCertificateKeyType = serde_json::from_str("\"rsa_2048\"").unwrap();
        assert_eq!(rsa.public_key_algorithm(), "RSA 2048");
        assert_eq!(serde_json::to_value(rsa).unwrap(), "rsa_2048");
    }

    #[tokio::test]
    async fn saved_renewal_observations_are_persisted_in_sqlite_without_provider_credentials() {
        let (app, _directory, _original, _output) = configured(true).await;
        app.acme.renewals.lock().unwrap().insert(
            "site".into(),
            RenewalState {
                last_checked: 100,
                next_check: 43200,
                status: "complete".into(),
                message: "acme.not_due".into(),
                ..Default::default()
            },
        );
        app.acme.persist(&app.store).await;
        let saved = app.store.load_certificate_renewals().await.unwrap();
        let state = saved.get("site").unwrap();
        assert_eq!(state.next_check, 43200);
        assert_eq!(state.status, "complete");
        assert_eq!(state.message, "acme.not_due");
        stop(app).await;
    }
}

mod runtime_metadata_tests {
    use super::*;

    fn write_package(site: &Path, package: &str, version: &str, metadata: &str) {
        let folder = site.join(format!("{package}-{version}.dist-info"));
        std::fs::create_dir_all(&folder).unwrap();
        std::fs::write(folder.join("METADATA"), metadata).unwrap();
    }

    #[test]
    fn managed_python_pip_and_certbot_versions_use_metadata_only() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let python = venv_python(root);
        let certbot = venv_certbot(root);
        std::fs::create_dir_all(venv_bin(root)).unwrap();
        std::fs::write(&python, "").unwrap();
        std::fs::write(&certbot, "").unwrap();
        std::fs::write(
            root.join("pyvenv.cfg"),
            "home = /usr/bin\nversion = 3.13.5\n",
        )
        .unwrap();
        let site = if cfg!(windows) {
            root.join("Lib/site-packages")
        } else {
            root.join("lib/python3.13/site-packages")
        };
        write_package(
            &site,
            "pip",
            "25.2",
            "Metadata-Version: 2.3\nName: pip\nVersion: 25.2\n",
        );
        write_package(&site, "certbot", "5.8.0", "Name: certbot\nVersion: 5.8.0\n");
        let versions = runtime_versions(&python, true, Some(&certbot));
        assert_eq!(versions.python.as_deref(), Some("3.13.5"));
        assert_eq!(versions.pip.as_deref(), Some("25.2"));
        assert_eq!(versions.certbot.as_deref(), Some("5.8.0"));
    }

    #[test]
    fn absent_or_unverified_versions_are_not_invented() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let executable = root.join("bin/python3");
        std::fs::create_dir_all(root.join("bin")).unwrap();
        std::fs::write(&executable, "").unwrap();
        let site = root.join("lib/python3/dist-packages");
        write_package(&site, "pip", "99.0", "Name: other-package\nVersion: 99.0\n");
        let versions = runtime_versions(&executable, true, None);
        assert!(versions.python.is_none());
        assert!(versions.pip.is_none());
        assert!(versions.certbot.is_none());
    }

    #[test]
    fn conflicting_site_distributions_do_not_return_stale_versions() {
        let temp = tempfile::tempdir().unwrap();
        let root = temp.path();
        let executable = root.join("bin/python3");
        std::fs::create_dir_all(root.join("bin")).unwrap();
        std::fs::write(&executable, "").unwrap();
        write_package(
            &root.join("lib/python3/dist-packages"),
            "pip",
            "23.0",
            "Name: pip\nVersion: 23.0\n",
        );
        write_package(
            &root.join("lib/python3.13/site-packages"),
            "pip",
            "25.0",
            "Name: pip\nVersion: 25.0\n",
        );
        assert!(runtime_versions(&executable, true, None).pip.is_none());
    }
}

mod forced_renewal {
    use super::*;

    fn request(force: bool, targets: &[&str], requested_at: i64) -> HeadlessRenewRequest {
        HeadlessRenewRequest {
            force,
            targets: targets.iter().map(|t| t.to_string()).collect(),
            requested_at,
        }
    }

    #[test]
    fn headless_renew_request_round_trips_and_is_consumed_once() {
        let temp = tempfile::tempdir().unwrap();
        let now = crate::auth::now();
        let written = request(true, &["example.com"], now);
        let path = write_headless_renew_request(temp.path(), &written).unwrap();
        #[cfg(unix)]
        {
            use std::os::unix::fs::PermissionsExt;
            assert_eq!(
                std::fs::metadata(&path).unwrap().permissions().mode() & 0o777,
                0o600
            );
        }
        assert_eq!(
            take_headless_renew_request(temp.path(), now).unwrap(),
            Some(written)
        );
        assert!(!path.exists());
        assert_eq!(take_headless_renew_request(temp.path(), now).unwrap(), None);
    }

    #[test]
    fn stale_or_invalid_headless_renew_requests_are_discarded() {
        let temp = tempfile::tempdir().unwrap();
        let now = crate::auth::now();
        write_headless_renew_request(temp.path(), &request(true, &[], now - 3600)).unwrap();
        assert!(take_headless_renew_request(temp.path(), now).is_err());
        assert!(!temp.path().join(HEADLESS_ACME_RENEW_FILE).exists());

        assert!(write_headless_renew_request(temp.path(), &request(true, &["a b"], now)).is_err());
        std::fs::write(temp.path().join(HEADLESS_ACME_RENEW_FILE), b"{\"force\":1}").unwrap();
        assert!(take_headless_renew_request(temp.path(), now).is_err());
        assert!(!temp.path().join(HEADLESS_ACME_RENEW_FILE).exists());
    }

    #[test]
    fn headless_renew_request_selects_by_id_or_domain() {
        let names = vec!["example.com".to_owned(), "www.example.com".to_owned()];
        let id = crate::runtime::headless_acme_certificate_id(&names);
        assert!(request(true, &[], 0).selects(&id, &names));
        assert!(request(true, &["WWW.example.com"], 0).selects(&id, &names));
        assert!(request(true, &[id.as_str()], 0).selects(&id, &names));
        assert!(!request(true, &["other.example"], 0).selects(&id, &names));
    }

    #[tokio::test]
    async fn forced_renewal_cannot_be_a_dry_run_or_automatic() {
        let (app, _directory, cert, _) = super::renewal_regressions::configured(true).await;
        for (dry_run, automatic) in [(true, false), (false, true)] {
            let error = Manager::renew(
                app.clone(),
                &cert.id,
                "test".into(),
                dry_run,
                true,
                automatic,
                None,
            )
            .await
            .unwrap_err();
            assert_eq!(error.0, StatusCode::BAD_REQUEST);
            assert_eq!(error.1, "acme.force_invalid");
        }
    }
}

mod runtime_plan_tests {
    use super::*;

    #[test]
    fn freebsd_prefers_packaged_certbot_and_skips_hopeless_builds() {
        for certbot in [false, true] {
            for rustc in [false, true] {
                assert_eq!(runtime_plan(false, certbot, rustc), RuntimePlan::BuildManaged);
            }
        }
        assert_eq!(runtime_plan(true, true, false), RuntimePlan::UseSystem);
        assert_eq!(runtime_plan(true, true, true), RuntimePlan::UseSystem);
        assert_eq!(runtime_plan(true, false, true), RuntimePlan::BuildManaged);
        assert_eq!(
            runtime_plan(true, false, false),
            RuntimePlan::InstallSystemPackages
        );
    }

    #[test]
    fn versioned_pythons_are_found_without_a_fixed_list() {
        let temp = tempfile::tempdir().unwrap();
        let (first, second) = (temp.path().join("a"), temp.path().join("b"));
        for directory in [&first, &second] {
            std::fs::create_dir(directory).unwrap();
        }
        for name in ["python3.9", "python3.12", "python3.12-config", "python3", "python3."] {
            std::fs::write(first.join(name), "").unwrap();
        }
        for name in ["python3.12", "python3.27"] {
            std::fs::write(second.join(name), "").unwrap();
        }
        let missing = temp.path().join("missing");
        let found = versioned_pythons([missing, first.clone(), second.clone()].into_iter());
        assert_eq!(
            found,
            [
                second.join("python3.27"),
                first.join("python3.12"),
                first.join("python3.9")
            ]
        );
    }

    #[cfg(unix)]
    #[tokio::test]
    async fn failed_command_reports_the_end_of_its_stderr() {
        let shutdown = tokio_util::sync::CancellationToken::new();
        let run = |script: &str| {
            let mut command = Command::new("/bin/sh");
            command.args(["-c", script]);
            command
        };
        let timeout = Duration::from_secs(20);
        assert_eq!(
            command_success_or_tail(run("echo noise >&2"), timeout, &shutdown).await,
            Ok(())
        );
        let script = "i=0; while [ $i -lt 5000 ]; do echo filler-line >&2; i=$((i+1)); done; \
                      printf 'Rust not found\\n\\033[31merror\\n' >&2; exit 3";
        let detail = command_success_or_tail(run(script), timeout, &shutdown)
            .await
            .unwrap_err();
        assert!(detail.contains("Rust not found | [31merror"), "{detail}");
        assert!(detail.len() < 2 * FAILURE_LOG_BYTES);
    }
}
