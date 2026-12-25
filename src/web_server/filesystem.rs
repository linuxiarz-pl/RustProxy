use super::{CompiledService, SymlinkPolicy};
#[cfg(unix)]
use std::{ffi::CString, sync::Arc};
use std::{
    fs::File,
    io,
    path::{Path, PathBuf},
};

pub(super) struct FilesystemRoot {
    root: PathBuf,
    symlink_policy: SymlinkPolicy,
    #[cfg(unix)]
    root_handle: Arc<RootHandle>,
}

/// Lazily opened document-root directory descriptor.
///
/// The descriptor is opened when the configuration is compiled when possible, but a
/// missing directory is not a fatal error: requests get `404` (like nginx) and the
/// directory is re-opened on demand once it is created again. A descriptor of a
/// removed directory (`st_nlink == 0`) is dropped and re-resolved from the path.
#[cfg(unix)]
#[derive(Debug)]
pub(super) struct RootHandle {
    path: PathBuf,
    current: arc_swap::ArcSwapOption<File>,
}

#[cfg(unix)]
impl RootHandle {
    pub(super) fn new(path: &Path) -> Self {
        let current = open_root_directory(path).ok().map(Arc::new);
        Self {
            path: path.to_path_buf(),
            current: arc_swap::ArcSwapOption::new(current),
        }
    }

    /// The open directory, without the check for removal: lookups below a removed directory
    /// fail anyway.
    pub(super) fn opened(&self) -> Option<Arc<File>> {
        self.current.load_full()
    }

    pub(super) fn get(&self) -> io::Result<Arc<File>> {
        if let Some(handle) = self.current.load_full() {
            let removed = handle
                .metadata()
                .map(|metadata| {
                    use std::os::unix::fs::MetadataExt;
                    metadata.nlink() == 0
                })
                .unwrap_or(true);
            if !removed {
                return Ok(handle);
            }
        }
        match open_root_directory(&self.path) {
            Ok(file) => {
                let file = Arc::new(file);
                self.current.store(Some(file.clone()));
                Ok(file)
            }
            Err(error) => {
                self.current.store(None);
                Err(error)
            }
        }
    }
}

impl FilesystemRoot {
    pub(super) fn for_service(service: &CompiledService) -> Self {
        Self {
            root: service.root.clone(),
            symlink_policy: service.symlink_policy,
            #[cfg(unix)]
            root_handle: service.root_handle.clone(),
        }
    }
}

impl FilesystemRoot {
    pub(super) fn for_alias(service: &CompiledService, alias: &super::config::CompiledAlias) -> Self {
        Self {
            root: alias.directory.clone(),
            symlink_policy: service.symlink_policy,
            #[cfg(unix)]
            root_handle: alias.handle.clone(),
        }
    }
}

#[derive(Debug)]
pub(super) struct Opened {
    pub(super) file: File,
    pub(super) metadata: std::fs::Metadata,
}

#[derive(Debug, Clone)]
pub(super) struct DirectoryEntry {
    pub(super) name: String,
    pub(super) directory: bool,
}

#[cfg(unix)]
fn cstring_component(value: &str) -> io::Result<CString> {
    CString::new(value.as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path contains NUL"))
}

#[cfg(unix)]
pub(super) fn open_root_directory(path: &Path) -> io::Result<File> {
    use std::os::unix::{ffi::OsStrExt, io::FromRawFd};
    let path = CString::new(path.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path contains NUL"))?;
    let fd = unsafe {
        libc::open(
            path.as_ptr(),
            libc::O_RDONLY | libc::O_CLOEXEC | libc::O_DIRECTORY | libc::O_NOFOLLOW,
        )
    };
    if fd < 0 {
        Err(io::Error::last_os_error())
    } else {
        Ok(unsafe { File::from_raw_fd(fd) })
    }
}

/// Allocation-free equivalent of
/// `path_components(path).ok().is_some_and(|c| c.iter().any(protected))`: an ambiguous or
/// relative path is never reported as protected here (the caller rejects it elsewhere).
pub(super) fn any_component_matches(path: &str, protected: impl FnMut(&str) -> bool) -> bool {
    if !path.starts_with('/') {
        return false;
    }
    let parts = || path.split('/').filter(|part| !part.is_empty());
    if parts().any(|part| part == "." || part == ".." || part.contains('\\') || part.contains('\0')) {
        return false;
    }
    parts().any(protected)
}

pub(super) fn path_components(path: &str) -> io::Result<Vec<String>> {
    if !path.starts_with('/') {
        return Err(io::Error::new(
            io::ErrorKind::InvalidInput,
            "path is not absolute",
        ));
    }
    let mut result = Vec::with_capacity(path.bytes().filter(|byte| *byte == b'/').count());
    for part in path.split('/').filter(|part| !part.is_empty()) {
        if part == "." || part == ".." || part.contains('\\') || part.contains('\0') {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "ambiguous path",
            ));
        }
        result.push(part.to_owned());
    }
    Ok(result)
}

#[cfg(unix)]
pub(super) fn secure_open_sync(root: &FilesystemRoot, components: &[String]) -> io::Result<Opened> {
    use std::os::unix::io::{AsRawFd, FromRawFd};

    let root_file = root.root_handle.get()?;
    if components.is_empty() {
        let dot = cstring_component(".")?;
        let fd = unsafe {
            libc::openat(
                root_file.as_raw_fd(),
                dot.as_ptr(),
                libc::O_RDONLY | libc::O_CLOEXEC | libc::O_DIRECTORY | libc::O_NOFOLLOW,
            )
        };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        let current = unsafe { File::from_raw_fd(fd) };
        let metadata = current.metadata()?;
        return Ok(Opened {
            file: current,
            metadata,
        });
    }
    let mut current: Option<File> = None;
    for (index, component) in components.iter().enumerate() {
        let name = cstring_component(component)?;
        let intermediate = index + 1 != components.len();
        let mut flags = libc::O_RDONLY | libc::O_CLOEXEC;
        if root.symlink_policy == SymlinkPolicy::Deny {
            flags |= libc::O_NOFOLLOW;
        }
        if intermediate {
            flags |= libc::O_DIRECTORY;
        } else {
            flags |= libc::O_NONBLOCK;
        }
        let parent = current.as_ref().unwrap_or(root_file.as_ref());
        let fd = unsafe { libc::openat(parent.as_raw_fd(), name.as_ptr(), flags) };
        if fd < 0 {
            return Err(io::Error::last_os_error());
        }
        if root.symlink_policy == SymlinkPolicy::InsideRoot {
            #[cfg(target_os = "linux")]
            verify_linux_fd_beneath_root(root, fd)?;
            #[cfg(not(target_os = "linux"))]
            {
                unsafe { libc::close(fd) };
                return Err(io::Error::new(
                    io::ErrorKind::Unsupported,
                    "inside_root symlink policy requires Linux",
                ));
            }
        }
        current = Some(unsafe { File::from_raw_fd(fd) });
    }
    let current = current.expect("nonempty path opened its final component");
    let metadata = current.metadata()?;
    if !metadata.is_file() && !metadata.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Web Server serves only regular files and directories",
        ));
    }
    Ok(Opened {
        file: current,
        metadata,
    })
}

#[cfg(target_os = "linux")]
fn verify_linux_fd_beneath_root(root: &FilesystemRoot, fd: libc::c_int) -> io::Result<()> {
    let target = match std::fs::read_link(format!("/proc/self/fd/{fd}")) {
        Ok(target) => target,
        Err(error) => {
            unsafe { libc::close(fd) };
            return Err(error);
        }
    };
    if target.starts_with(&root.root) {
        Ok(())
    } else {
        unsafe { libc::close(fd) };
        Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "symlink target escaped document root",
        ))
    }
}

#[cfg(not(unix))]
pub(super) fn secure_open_sync(root: &FilesystemRoot, components: &[String]) -> io::Result<Opened> {
    let mut candidate = root.root.clone();
    for component in components {
        candidate.push(component);
    }
    let canonical = std::fs::canonicalize(&candidate)?;
    if !canonical.starts_with(&root.root) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "path escaped document root",
        ));
    }
    let file = File::open(&canonical)?;
    let metadata = file.metadata()?;
    if !metadata.is_file() && !metadata.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "Web Server serves only regular files and directories",
        ));
    }
    Ok(Opened { file, metadata })
}

#[cfg(unix)]
pub(super) fn list_directory_sync(
    root: &FilesystemRoot,
    components: &[String],
) -> io::Result<Vec<DirectoryEntry>> {
    use std::ffi::CStr;
    use std::os::unix::io::IntoRawFd;

    let opened = secure_open_sync(root, components)?;
    if !opened.metadata.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::NotADirectory,
            "not a directory",
        ));
    }
    let raw = opened.file.try_clone()?.into_raw_fd();
    let dir = unsafe { libc::fdopendir(raw) };
    if dir.is_null() {
        let error = io::Error::last_os_error();
        unsafe { libc::close(raw) };
        return Err(error);
    }
    let mut entries = Vec::new();
    loop {
        let entry = unsafe { libc::readdir(dir) };
        if entry.is_null() {
            break;
        }
        let name = unsafe { CStr::from_ptr((*entry).d_name.as_ptr()) }.to_bytes();
        if name == b"." || name == b".." {
            continue;
        }
        let Ok(name) = std::str::from_utf8(name) else {
            continue;
        };
        let mut child = components.to_vec();
        child.push(name.to_owned());
        let Ok(child_opened) = secure_open_sync(root, &child) else {
            continue;
        };
        entries.push(DirectoryEntry {
            name: name.to_owned(),
            directory: child_opened.metadata.is_dir(),
        });
    }
    unsafe { libc::closedir(dir) };
    entries.sort_by(|a, b| {
        b.directory
            .cmp(&a.directory)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.name.cmp(&b.name))
    });
    Ok(entries)
}

#[cfg(not(unix))]
pub(super) fn list_directory_sync(
    root: &FilesystemRoot,
    components: &[String],
) -> io::Result<Vec<DirectoryEntry>> {
    let opened = secure_open_sync(root, components)?;
    if !opened.metadata.is_dir() {
        return Err(io::Error::new(
            io::ErrorKind::NotADirectory,
            "not a directory",
        ));
    }
    let mut path = root.root.clone();
    for component in components {
        path.push(component);
    }
    let canonical = std::fs::canonicalize(path)?;
    if !canonical.starts_with(&root.root) {
        return Err(io::Error::new(
            io::ErrorKind::PermissionDenied,
            "path escaped document root",
        ));
    }
    let mut entries = Vec::new();
    for entry in std::fs::read_dir(canonical)? {
        let entry = entry?;
        let Some(name) = entry.file_name().to_str().map(str::to_owned) else {
            continue;
        };
        let mut child = components.to_vec();
        child.push(name.clone());
        let Ok(child_opened) = secure_open_sync(root, &child) else {
            continue;
        };
        entries.push(DirectoryEntry {
            name,
            directory: child_opened.metadata.is_dir(),
        });
    }
    entries.sort_by(|a, b| {
        b.directory
            .cmp(&a.directory)
            .then_with(|| a.name.to_lowercase().cmp(&b.name.to_lowercase()))
            .then_with(|| a.name.cmp(&b.name))
    });
    Ok(entries)
}
