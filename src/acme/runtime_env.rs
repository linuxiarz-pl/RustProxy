use std::{
    env,
    ffi::OsString,
    path::{Path, PathBuf},
    process::Stdio,
    sync::Weak,
    time::Duration,
};
use tokio::{io::AsyncWriteExt, process::Command};

// No versions: pip installs the newest release that supports the local Python.
const CERTBOT_PACKAGES: &[&str] = &[
    "certbot",
    "certbot-dns-cloudflare",
    "certbot-dns-ovh",
    "certbot-dns-rfc2136",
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
    for directory in env::var_os("PATH")
        .into_iter()
        .flat_map(|paths| env::split_paths(&paths).collect::<Vec<_>>())
    {
        let path = directory.join(name);
        if path.is_file() {
            return Some(path);
        }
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

/// Minor version of a `python3.N` executable name (not `python3.12-config` and the like).
fn versioned_python_minor(name: &str) -> Option<u16> {
    let digits = name.strip_prefix("python3.")?;
    digits
        .bytes()
        .all(|byte| byte.is_ascii_digit())
        .then(|| digits.parse().ok())
        .flatten()
}

/// Every `python3.N` in the directories, newest first; the first directory wins for equal versions.
/// Listing them avoids a fixed set of names: FreeBSD's versioned packages install no `python3`.
fn versioned_pythons(directories: impl Iterator<Item = PathBuf>) -> Vec<PathBuf> {
    let mut found: Vec<(u16, PathBuf)> = Vec::new();
    for directory in directories {
        let Ok(entries) = std::fs::read_dir(&directory) else {
            continue;
        };
        for entry in entries.flatten() {
            let Some(minor) = entry.file_name().to_str().and_then(versioned_python_minor) else {
                continue;
            };
            let path = entry.path();
            if path.is_file() && !found.iter().any(|(known, _)| *known == minor) {
                found.push((minor, path));
            }
        }
    }
    found.sort_by_key(|(minor, _)| std::cmp::Reverse(*minor));
    found.into_iter().map(|(_, path)| path).collect()
}

fn python_candidates() -> impl Iterator<Item = PathBuf> {
    let paths = env::var_os("PATH").unwrap_or_default();
    find_on_path("python3")
        .into_iter()
        .chain(versioned_pythons(env::split_paths(&paths)))
        .chain(find_on_path("python"))
}

/// How to get Certbot when no managed environment exists yet.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
enum RuntimePlan {
    BuildManaged,
    UseSystem,
    InstallSystemPackages,
}

/// PyPI has no FreeBSD wheels for cffi and cryptography, so pip has to compile them and cannot
/// without a Rust compiler. There the packaged Certbot comes first and a hopeless build is skipped.
fn runtime_plan(freebsd: bool, system_certbot: bool, rust_compiler: bool) -> RuntimePlan {
    match (freebsd, system_certbot, rust_compiler) {
        (false, _, _) | (true, false, true) => RuntimePlan::BuildManaged,
        (true, true, _) => RuntimePlan::UseSystem,
        (true, false, false) => RuntimePlan::InstallSystemPackages,
    }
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

const FAILURE_LOG_BYTES: usize = 4096;

/// Last part of a tool's output as one printable log value.
fn output_tail(output: &[u8]) -> String {
    let start = output.len().saturating_sub(FAILURE_LOG_BYTES);
    String::from_utf8_lossy(&output[start..])
        .lines()
        .map(|line| {
            line.chars()
                .filter(|value| !value.is_control())
                .collect::<String>()
        })
        .map(|line| line.trim().to_owned())
        .filter(|line| !line.is_empty())
        .collect::<Vec<_>>()
        .join(" | ")
}

/// Like `command_success`, but returns the end of stderr when the command fails.
async fn command_success_or_tail(
    mut command: Command,
    timeout: Duration,
    shutdown: &tokio_util::sync::CancellationToken,
) -> Result<(), String> {
    use tokio::io::AsyncReadExt;
    command
        .stdin(Stdio::null())
        .stdout(Stdio::null())
        .stderr(Stdio::piped())
        .kill_on_drop(true);
    let mut child = command.spawn().map_err(|error| error.to_string())?;
    let mut stderr = child.stderr.take();
    let mut tail = Vec::new();
    let work = async {
        if let Some(stderr) = stderr.as_mut() {
            let mut chunk = [0u8; 4096];
            while let Ok(read) = stderr.read(&mut chunk).await {
                if read == 0 {
                    break;
                }
                tail.extend_from_slice(&chunk[..read]);
                if tail.len() > 2 * FAILURE_LOG_BYTES {
                    tail.drain(..tail.len() - FAILURE_LOG_BYTES);
                }
            }
        }
        child.wait().await
    };
    let result = tokio::select! {
        _ = shutdown.cancelled() => return Err("cancelled".into()),
        result = tokio::time::timeout(timeout, work) => result,
    };
    match result {
        Ok(Ok(status)) if status.success() => Ok(()),
        Ok(Ok(status)) => Err(format!("{status}: {}", output_tail(&tail))),
        Ok(Err(error)) => Err(error.to_string()),
        Err(_) => Err(format!(
            "timed out after {} s: {}",
            timeout.as_secs(),
            output_tail(&tail)
        )),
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
        let versions =
            runtime_versions(&venv_python(&managed), true, Some(&venv_certbot(&managed)));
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
        distro_certbot
            .as_deref()
            .filter(|_| distro_certbot_available),
    );
    let plan = runtime_plan(
        cfg!(target_os = "freebsd"),
        distro_certbot_available,
        find_on_path("rustc").is_some(),
    );
    if plan != RuntimePlan::BuildManaged {
        let ready = plan == RuntimePlan::UseSystem;
        let message = if ready {
            "acme.runtime_system"
        } else {
            tracing::info!("Certbot is not installed; it is optional and only needed for ACME certificates: pkg install security/py-certbot, then restart RustProxy");
            "acme.runtime_freebsd_packages_missing"
        };
        state.acme.set_runtime(RuntimeStatus {
            status: if ready { "ready" } else { "unavailable" },
            mode: if ready { "system" } else { "none" },
            message,
            managed_directory,
            python: true,
            pip: system_pip,
            certbot: ready,
            python_version: system_versions.python,
            pip_version: system_versions.pip,
            certbot_version: system_versions.certbot,
        });
        return if ready {
            Ok(RuntimeLaunch {
                python,
                prepend_path: None,
                managed_certbot_executable: None,
            })
        } else {
            Err(message.into())
        };
    }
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
        let versions =
            runtime_versions(&venv_python(&managed), true, Some(&venv_certbot(&managed)));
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
