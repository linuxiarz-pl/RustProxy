#[cfg(unix)]
#[derive(Clone, Copy)]
struct TreeOwner {
    uid: u32,
    gid: u32,
}

#[cfg(unix)]
fn tree_owner(path: &Path) -> Result<TreeOwner> {
    use std::os::unix::fs::MetadataExt;
    let metadata = fs::symlink_metadata(path)?;
    Ok(TreeOwner {
        uid: metadata.uid(),
        gid: metadata.gid(),
    })
}

#[cfg(not(unix))]
#[derive(Clone, Copy)]
struct TreeOwner;

#[cfg(not(unix))]
fn tree_owner(_path: &Path) -> Result<TreeOwner> {
    Ok(TreeOwner)
}

#[cfg(unix)]
fn set_tree_owner(path: &Path, owner: TreeOwner) -> Result<()> {
    use std::{ffi::CString, os::unix::ffi::OsStrExt};

    fn visit(path: &Path, owner: TreeOwner) -> Result<()> {
        let metadata = fs::symlink_metadata(path)?;
        if metadata.is_dir() && !metadata.file_type().is_symlink() {
            for entry in fs::read_dir(path)? {
                visit(&entry?.path(), owner)?;
            }
        }
        let raw = CString::new(path.as_os_str().as_bytes())
            .context("restore path contains an embedded NUL")?;
        // lchown changes the link itself instead of following a restored symlink.
        let rc = unsafe { libc::lchown(raw.as_ptr(), owner.uid, owner.gid) };
        if rc != 0 {
            return Err(std::io::Error::last_os_error())
                .with_context(|| format!("restore ownership update failed for {}", path.display()));
        }
        Ok(())
    }

    visit(path, owner)
}

#[cfg(not(unix))]
fn set_tree_owner(_path: &Path, _owner: TreeOwner) -> Result<()> {
    Ok(())
}

