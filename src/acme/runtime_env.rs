use std::{
    env,
    ffi::OsString,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Weak,
    time::Duration,
};
use tokio::{io::AsyncWriteExt, process::Command};

const CERTBOT_PACKAGES: &[&str] = &[
    "certbot==5.8.0",
    "certbot-dns-cloudflare==5.8.0",
    "certbot-dns-ovh==5.8.0",
    "certbot-dns-rfc2136==5.8.0",
];

#[derive(Debug, Clone, Serialize)]
pub struct RuntimeStatus {
    pub status: &'static str,
    pub mode: &'static str,
    pub message: &'static str,
    pub managed_directory: Option<String>,
    pub python: bool,
    pub pip: bool,
    pub certbot: bool,
    /// Versions of the executables actually selected for ACME, never a guessed system default.
    pub python_version: Option<String>,
    pub pip_version: Option<String>,
    pub certbot_version: Option<String>,
}

impl Default for RuntimeStatus {
    fn default() -> Self {
        Self {
            status: "checking",
            mode: "none",
            message: "acme.runtime_checking",
            managed_directory: None,
            python: false,
            pip: false,
            certbot: false,
            python_version: None,
            pip_version: None,
            certbot_version: None,
        }
    }
}

impl Manager {
    pub fn runtime_view(&self) -> RuntimeStatus {
        self.runtime
            .lock()
            .unwrap_or_else(|error| error.into_inner())
            .clone()
    }

    fn set_runtime(&self, value: RuntimeStatus) {
        *self
            .runtime
            .lock()
            .unwrap_or_else(|error| error.into_inner()) = value;
    }
}

#[derive(Debug)]
struct RuntimeLaunch {
    python: PathBuf,
    prepend_path: Option<PathBuf>,
    managed_certbot_executable: Option<PathBuf>,
}

fn find_on_path(name: &str) -> Option<PathBuf> {
    let candidate = Path::new(name);
    if candidate.components().count() > 1 {
        return candidate.is_file().then(|| candidate.to_owned());
    }
    for directory in env::var_os("PATH").into_iter().flat_map(|paths| env::split_paths(&paths).collect::<Vec<_>>()) {
        let path = directory.join(name);
        if path.is_file() {
            return Some(path);
        }
        // Windows PATH lookup uses PATHEXT; Path::is_file alone does not.
        // Python and Certbot are installed as .exe launchers on Windows.
        #[cfg(windows)]
        if path.extension().is_none() {
            let executable = path.with_extension("exe");
            if executable.is_file() {
                return Some(executable);
            }
        }
    }
    None
}

fn python_candidates() -> impl Iterator<Item = PathBuf> {
    [
        "python3",
        "python3.14",
        "python3.13",
        "python3.12",
        "python3.11",
        "python3.10",
        "python",
    ]
    .into_iter()
    .filter_map(find_on_path)
}

#[cfg(windows)]
fn venv_bin(directory: &Path) -> PathBuf {
    directory.join("Scripts")
}
#[cfg(not(windows))]
fn venv_bin(directory: &Path) -> PathBuf {
    directory.join("bin")
}

#[cfg(windows)]
fn venv_python(directory: &Path) -> PathBuf {
    venv_bin(directory).join("python.exe")
}
#[cfg(not(windows))]
fn venv_python(directory: &Path) -> PathBuf {
    venv_bin(directory).join("python")
}

#[cfg(windows)]
fn venv_certbot(directory: &Path) -> PathBuf {
    venv_bin(directory).join("certbot.exe")
}
#[cfg(not(windows))]
fn venv_certbot(directory: &Path) -> PathBuf {
    venv_bin(directory).join("certbot")
}

async fn command_success(
    mut command: Command,
    timeout: Duration,
    shutdown: &tokio_util::sync::CancellationToken,
) -> bool {
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    let Ok(mut child) = command.spawn() else {
        return false;
    };
    tokio::select! {
        _ = shutdown.cancelled() => false,
        result = tokio::time::timeout(timeout, child.wait()) => {
            matches!(result, Ok(Ok(status)) if status.success())
        }
    }
}

include!("runtime_versions.rs");

async fn managed_environment_valid(
    directory: &Path,
    shutdown: &tokio_util::sync::CancellationToken,
) -> bool {
    let python = venv_python(directory);
    if !python.is_file() {
        return false;
    }
    let mut imports = Command::new(&python);
    imports.args([
        "-I",
        "-c",
        "import certbot, certbot_dns_cloudflare, certbot_dns_ovh, certbot_dns_rfc2136",
    ]);
    if !command_success(imports, Duration::from_secs(20), shutdown).await {
        return false;
    }
    let certbot = venv_certbot(directory);
    if !certbot.is_file() {
        return false;
    }
    let mut version = Command::new(&certbot);
    version.arg("--version");
    command_success(version, Duration::from_secs(20), shutdown).await
}

async fn system_python(shutdown: &tokio_util::sync::CancellationToken) -> Option<PathBuf> {
    for python in python_candidates() {
        let mut command = Command::new(&python);
        command.args([
            "-I",
            "-c",
            "import sys;raise SystemExit(0 if sys.version_info >= (3,10) else 1)",
        ]);
        if command_success(command, Duration::from_secs(10), shutdown).await {
            return Some(python);
        }
    }
    None
}

async fn system_has_pip(python: &Path, shutdown: &tokio_util::sync::CancellationToken) -> bool {
    let mut command = Command::new(python);
    command.args(["-m", "pip", "--version"]);
    command_success(command, Duration::from_secs(20), shutdown).await
}

include!("runtime_bootstrap.rs");

async fn ensure_runtime(state: &App) -> Result<RuntimeLaunch, String> {
    let _permit = state
        .acme
        .runtime_slot
        .clone()
        .acquire_owned()
        .await
        .map_err(|_| "acme.runtime_setup_failed".to_owned())?;
    let Some(data_dir) = state.policy.data_dir.as_deref() else {
        state.acme.set_runtime(RuntimeStatus {
            status: "unavailable",
            mode: "none",
            message: "acme.runtime_data_dir_missing",
            managed_directory: None,
            python: false,
            pip: false,
            certbot: false,
            ..RuntimeStatus::default()
        });
        return Err("acme.runtime_data_dir_missing".into());
    };
    let managed = data_dir.join("acme-python");
    let managed_directory = Some(managed.to_string_lossy().into_owned());
    if managed_environment_valid(&managed, &state.shutdown).await {
        let versions = runtime_versions(&venv_python(&managed), true, Some(&venv_certbot(&managed)));
        state.acme.set_runtime(RuntimeStatus {
            status: "ready",
            mode: "managed",
            message: "acme.runtime_ready",
            managed_directory,
            python: true,
            pip: true,
            certbot: true,
            python_version: versions.python,
            pip_version: versions.pip,
            certbot_version: versions.certbot,
        });
        return Ok(RuntimeLaunch {
            python: venv_python(&managed),
            prepend_path: Some(venv_bin(&managed)),
            managed_certbot_executable: Some(venv_certbot(&managed)),
        });
    }
    let distro_certbot = find_on_path("certbot");
    let distro_certbot_available = if let Some(certbot) = distro_certbot.as_deref() {
        let mut version = Command::new(certbot);
        version.arg("--version");
        command_success(version, Duration::from_secs(20), &state.shutdown).await
    } else {
        false
    };
    let Some(python) = system_python(&state.shutdown).await else {
        state.acme.set_runtime(RuntimeStatus {
            status: "unavailable",
            mode: "none",
            message: "acme.runtime_python_missing",
            managed_directory,
            python: false,
            pip: false,
            certbot: distro_certbot_available,
            ..RuntimeStatus::default()
        });
        return Err("acme.runtime_python_missing".into());
    };
    let system_pip = system_has_pip(&python, &state.shutdown).await;
    let system_versions = runtime_versions(
        &python,
        system_pip,
        distro_certbot.as_deref().filter(|_| distro_certbot_available),
    );
    state.acme.set_runtime(RuntimeStatus {
        status: "initializing",
        mode: "managed",
        message: "acme.runtime_initializing",
        managed_directory: managed_directory.clone(),
        python: true,
        pip: system_pip,
        certbot: distro_certbot_available,
        python_version: system_versions.python.clone(),
        pip_version: system_versions.pip.clone(),
        certbot_version: system_versions.certbot.clone(),
    });
    let build = build_managed_environment(&python, &managed, system_pip, &state.shutdown).await;
    if build.is_ok() {
        tracing::info!(path = %managed.display(), "managed ACME runtime ready");
        let versions = runtime_versions(&venv_python(&managed), true, Some(&venv_certbot(&managed)));
        state.acme.set_runtime(RuntimeStatus {
            status: "ready",
            mode: "managed",
            message: "acme.runtime_ready",
            managed_directory,
            python: true,
            pip: true,
            certbot: true,
            python_version: versions.python,
            pip_version: versions.pip,
            certbot_version: versions.certbot,
        });
        return Ok(RuntimeLaunch {
            python: venv_python(&managed),
            prepend_path: Some(venv_bin(&managed)),
            managed_certbot_executable: Some(venv_certbot(&managed)),
        });
    }
    if distro_certbot_available {
        tracing::warn!(python = %python.display(), failure = ?build, "managed ACME runtime setup failed; using system Certbot fallback");
        state.acme.set_runtime(RuntimeStatus {
            status: "ready",
            mode: "system",
            message: "acme.runtime_fallback",
            managed_directory,
            python: true,
            pip: system_pip,
            certbot: true,
            python_version: system_versions.python,
            pip_version: system_versions.pip,
            certbot_version: system_versions.certbot,
        });
        return Ok(RuntimeLaunch {
            python,
            prepend_path: None,
            managed_certbot_executable: None,
        });
    }
    tracing::warn!(
        python = %python.display(),
        managed = %managed.display(),
        system_pip,
        failure = ?build,
        "managed ACME runtime setup failed; no system Certbot fallback available"
    );
    let message = match build {
        Err(BuildFailure::CreateEnvironment) if !system_pip => "acme.runtime_pip_missing",
        Err(BuildFailure::CreateEnvironment) => "acme.runtime_venv_failed",
        Err(BuildFailure::PreparePip) => "acme.runtime_venv_pip_failed",
        Err(BuildFailure::InstallPackages) => "acme.runtime_certbot_install_failed",
        Err(BuildFailure::Validate) => "acme.runtime_certbot_validation_failed",
        Ok(()) => "acme.runtime_setup_failed",
    };
    state.acme.set_runtime(RuntimeStatus {
        status: "unavailable",
        mode: "none",
        message,
        managed_directory,
        python: true,
        pip: system_pip,
        certbot: false,
        python_version: system_versions.python,
        pip_version: system_versions.pip,
        certbot_version: None,
    });
    Err(message.into())
}

pub async fn runtime_setup_once(state: Weak<App>) {
    let Some(state) = state.upgrade() else {
        return;
    };
    let setup_ok = ensure_runtime(&state).await.is_ok();
    let runtime = state.acme.runtime_view();
    tracing::info!(
        status = runtime.status,
        mode = runtime.mode,
        python = runtime.python,
        pip = runtime.pip,
        certbot = runtime.certbot,
        managed_env = runtime.managed_directory.as_deref().unwrap_or("-"),
        setup_ok,
        "ACME runtime check complete"
    );
}

struct ProcessGroup(Option<u32>);
impl Drop for ProcessGroup {
    fn drop(&mut self) {
        #[cfg(unix)]
        if let Some(id) = self.0 {
            // SAFETY: this process group belongs only to the managed child.
            unsafe {
                libc::kill(-(id as i32), libc::SIGKILL);
            }
        }
    }
}

fn merged_path(prepend: &Path) -> Result<OsString, String> {
    let mut values = vec![prepend.to_owned()];
    if let Some(current) = env::var_os("PATH") {
        values.extend(env::split_paths(&current));
    }
    env::join_paths(values).map_err(|_| "acme.runtime_setup_failed".to_owned())
}

async fn worker(state: &App, directory: PathBuf, raw: Zeroizing<String>) -> Result<Value, String> {
    let launch = ensure_runtime(state).await?;
    let mut command = Command::new(&launch.python);
    command
        .arg("-I")
        .arg("-c")
        .arg(include_str!("../../scripts/runtime/acme_provider.py"))
        .arg("--cert-dir")
        .arg(&directory)
        .stdin(Stdio::piped())
        .stdout(Stdio::piped())
        .stderr(Stdio::null())
        .kill_on_drop(true);
    command.env_remove("RUSTPROXY_CERTBOT_EXECUTABLE");
    command.env_remove("RUSTPROXY_CERTBOT_PYTHON");
    if let Some(prepend) = launch.prepend_path.as_deref() {
        command.env("PATH", merged_path(prepend)?);
    }
    if let Some(certbot) = launch.managed_certbot_executable.as_deref() {
        command.env("RUSTPROXY_CERTBOT_EXECUTABLE", certbot);
    }
    #[cfg(unix)]
    {
        use std::os::unix::process::CommandExt;
        command.as_std_mut().process_group(0);
    }
    let mut child = command
        .spawn()
        .map_err(|_| "acme.python_not_available".to_owned())?;
    let mut group = ProcessGroup(child.id());
    let stdin = child
        .stdin
        .take()
        .ok_or_else(|| "acme.worker_io".to_owned())?;
    let work = async move {
        let mut stdin = stdin;
        stdin
            .write_all(raw.as_bytes())
            .await
            .map_err(|_| "acme.worker_io".to_owned())?;
        stdin
            .shutdown()
            .await
            .map_err(|_| "acme.worker_io".to_owned())?;
        drop(stdin);
        drop(raw);
        child
            .wait_with_output()
            .await
            .map_err(|_| "acme.worker_io".to_owned())
    };
    let output = tokio::select! {
        _ = state.shutdown.cancelled() => return Err("acme.cancelled".into()),
        result = tokio::time::timeout(Duration::from_secs(2160), work) => result.map_err(|_| "acme.provider_timeout".to_owned())??,
    };
    group.0 = None;
    if output.stdout.len() > 16384 {
        return Err("acme.invalid_worker_response".into());
    }
    let value: Value = serde_json::from_slice(&output.stdout)
        .map_err(|_| "acme.invalid_worker_response".to_owned())?;
    if !output.status.success() {
        let reason = value.get("error").and_then(Value::as_str).filter(|value| {
            value.starts_with("acme.")
                && value.len() < 96
                && value
                    .bytes()
                    .all(|byte| byte.is_ascii_lowercase() || byte == b'_' || byte == b'.')
        });
        return Err(reason.unwrap_or("acme.worker_failed").to_owned());
    }
    Ok(value)
}
