async fn create_virtual_environment(
    python: &Path,
    staging: &Path,
    system_pip: bool,
    shutdown: &tokio_util::sync::CancellationToken,
) -> bool {
    let mut create = Command::new(python);
    create.arg("-m").arg("venv").arg(staging);
    if command_success(create, Duration::from_secs(180), shutdown).await {
        return true;
    }
    if !system_pip {
        return false;
    }
    let _ = tokio::fs::remove_dir_all(staging).await;
    // Fall back to an application-local virtualenv bootstrap.
    let bootstrap = staging.with_extension("virtualenv-bootstrap");
    let _ = tokio::fs::remove_dir_all(&bootstrap).await;
    let install_bootstrap = |break_system_packages: bool| {
        let mut install = Command::new(python);
        install.args([
            "-m",
            "pip",
            "install",
            "--disable-pip-version-check",
            "--no-input",
            "--no-cache-dir",
            "--retries",
            "3",
            "--timeout",
            "30",
        ]);
        // Some distro pip builds enforce PEP 668 even for --target. Retrying with
        // --break-system-packages is safe here because the destination is the
        // private bootstrap directory; distribution site-packages are untouched.
        if break_system_packages {
            install.arg("--break-system-packages");
        }
        install.arg("--target").arg(&bootstrap).arg("virtualenv>=20,<21");
        install
    };
    let installed = command_success(
        install_bootstrap(false),
        Duration::from_secs(300),
        shutdown,
    )
    .await;
    if !installed {
        let _ = tokio::fs::remove_dir_all(&bootstrap).await;
        if !command_success(
            install_bootstrap(true),
            Duration::from_secs(300),
            shutdown,
        )
        .await
        {
            let _ = tokio::fs::remove_dir_all(&bootstrap).await;
            return false;
        }
    }
    let mut create = Command::new(python);
    create
        .arg("-c")
        .arg("import runpy,sys; sys.path.insert(0,sys.argv[1]); sys.argv=['virtualenv',sys.argv[2]]; runpy.run_module('virtualenv',run_name='__main__')")
        .arg(&bootstrap)
        .arg(staging);
    let created = command_success(create, Duration::from_secs(180), shutdown).await;
    let _ = tokio::fs::remove_dir_all(&bootstrap).await;
    created
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum BuildFailure {
    CreateEnvironment,
    PreparePip,
    InstallPackages,
    Validate,
}

async fn build_managed_environment(
    python: &Path,
    target: &Path,
    system_pip: bool,
    shutdown: &tokio_util::sync::CancellationToken,
) -> Result<(), BuildFailure> {
    let legacy_stage = target.with_extension("installing");
    let _ = tokio::fs::remove_dir_all(&legacy_stage).await;
    let _ = tokio::fs::remove_dir_all(target).await;
    let _ = tokio::fs::remove_file(target).await;
    if !create_virtual_environment(python, target, system_pip, shutdown).await {
        let _ = tokio::fs::remove_dir_all(target).await;
        return Err(BuildFailure::CreateEnvironment);
    }
    let target_python = venv_python(target);
    let mut pip_check = Command::new(&target_python);
    pip_check.args(["-m", "pip", "--version"]);
    if !command_success(pip_check, Duration::from_secs(30), shutdown).await {
        let mut ensurepip = Command::new(&target_python);
        ensurepip.args(["-m", "ensurepip", "--upgrade"]);
        if !command_success(ensurepip, Duration::from_secs(120), shutdown).await {
            let _ = tokio::fs::remove_dir_all(target).await;
            return Err(BuildFailure::PreparePip);
        }
    }
    let mut pip = Command::new(&target_python);
    pip.args([
        "-m",
        "pip",
        "install",
        "--disable-pip-version-check",
        "--no-input",
        "--no-cache-dir",
        "--retries",
        "3",
        "--timeout",
        "30",
    ]);
    pip.args(CERTBOT_PACKAGES.iter().copied());
    if !command_success(pip, Duration::from_secs(600), shutdown).await {
        let _ = tokio::fs::remove_dir_all(target).await;
        return Err(BuildFailure::InstallPackages);
    }
    if !managed_environment_valid(target, shutdown).await {
        let _ = tokio::fs::remove_dir_all(target).await;
        return Err(BuildFailure::Validate);
    }
    Ok(())
}
