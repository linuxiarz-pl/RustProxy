fn excluded_file(name: &str) -> bool {
    name == "process.lock"
        || name == "config.sqlite3"
        || name == "config.sqlite3-wal"
        || name == "config.sqlite3-shm"
        || name == "master.key"
        || name == ".lock"
        || name.ends_with(".sock")
        || name.ends_with(".pid")
        || name.ends_with(".log")
        || name.ends_with(".jsonl")
}

fn collect_data_files(root: &Path, current: &Path, entries: &mut Vec<ArchiveEntry>) -> Result<()> {
    for item in fs::read_dir(current)? {
        let item = item?;
        let path = item.path();
        let meta = fs::symlink_metadata(&path)?;
        ensure!(!meta.file_type().is_symlink(), "backup refuses symlinks in the data directory: {}", path.display());
        let name = item.file_name();
        let name_text = name.to_string_lossy();
        if meta.is_dir() {
            if excluded_directory(&name_text) || (path == root.join("secrets")) {
                continue;
            }
            collect_data_files(root, &path, entries)?;
        } else if meta.is_file() {
            if excluded_file(&name_text) {
                continue;
            }
            let relative = path.strip_prefix(root)?;
            let archive_path = format!("data/{}", relative.to_string_lossy().replace('\\', "/"));
            let (size, sha256) = hash_file(&path)?;
            entries.push(ArchiveEntry {
                manifest: ManifestEntry { path: archive_path, size, sha256 },
                source: EntrySource::File(path),
            });
        }
    }
    Ok(())
}

fn write_inner_archive(path: &Path, manifest: &Manifest, entries: &[ArchiveEntry]) -> Result<()> {
    let mut file = private_file_options().create_new(true).open(path)?;
    file.write_all(ARCHIVE_MAGIC)?;
    let manifest_bytes = serde_json::to_vec(manifest)?;
    ensure!(manifest_bytes.len() <= MAX_MANIFEST_BYTES, "backup manifest is too large");
    file.write_all(&(manifest_bytes.len() as u32).to_be_bytes())?;
    file.write_all(&manifest_bytes)?;
    let mut buffer = [0u8; 1024 * 1024];
    for entry in entries {
        let path_bytes = entry.manifest.path.as_bytes();
        ensure!(!path_bytes.is_empty() && path_bytes.len() <= u16::MAX as usize, "backup path is too long");
        file.write_all(&(path_bytes.len() as u16).to_be_bytes())?;
        file.write_all(path_bytes)?;
        file.write_all(&entry.manifest.size.to_be_bytes())?;
        match &entry.source {
            EntrySource::File(source) => {
                let mut input = File::open(source)?;
                let mut remaining = entry.manifest.size;
                while remaining > 0 {
                    let take = usize::try_from(remaining.min(buffer.len() as u64))?;
                    let read = input.read(&mut buffer[..take])?;
                    ensure!(read > 0, "backup input changed while being read");
                    file.write_all(&buffer[..read])?;
                    remaining -= read as u64;
                }
                ensure!(input.read(&mut buffer[..1])? == 0, "backup input changed while being read");
            }
            EntrySource::Bytes(bytes) => file.write_all(bytes)?,
        }
    }
    file.sync_all()?;
    Ok(())
}

fn read_u16<R: Read>(reader: &mut R) -> Result<u16> {
    let mut bytes = [0u8; 2];
    reader.read_exact(&mut bytes)?;
    Ok(u16::from_be_bytes(bytes))
}
fn read_u32<R: Read>(reader: &mut R) -> Result<u32> {
    let mut bytes = [0u8; 4];
    reader.read_exact(&mut bytes)?;
    Ok(u32::from_be_bytes(bytes))
}
fn read_u64<R: Read>(reader: &mut R) -> Result<u64> {
    let mut bytes = [0u8; 8];
    reader.read_exact(&mut bytes)?;
    Ok(u64::from_be_bytes(bytes))
}

fn safe_relative(path: &str) -> Result<PathBuf> {
    ensure!(!path.is_empty() && path.len() <= 4096 && !path.contains('\\') && !path.contains(':'), "unsafe backup path");
    let value = Path::new(path);
    ensure!(!value.is_absolute(), "unsafe absolute backup path");
    for component in value.components() {
        ensure!(matches!(component, Component::Normal(_)), "unsafe backup path component");
    }
    Ok(value.to_path_buf())
}

fn extract_inner_archive(path: &Path, stage: &Path) -> Result<(Manifest, Vec<u8>)> {
    let mut file = File::open(path)?;
    let mut magic = [0u8; 8];
    file.read_exact(&mut magic)?;
    ensure!(&magic == ARCHIVE_MAGIC, "invalid decrypted RustProxy backup payload");
    let manifest_len = read_u32(&mut file)? as usize;
    ensure!(manifest_len > 0 && manifest_len <= MAX_MANIFEST_BYTES, "invalid backup manifest length");
    let mut manifest_bytes = vec![0u8; manifest_len];
    file.read_exact(&mut manifest_bytes)?;
    let manifest: Manifest = serde_json::from_slice(&manifest_bytes).context("invalid backup manifest")?;
    ensure!(manifest.archive_version == ARCHIVE_VERSION, "unsupported backup archive version");
    validate_backup_version(&manifest.rustproxy_version)?;
    ensure!(manifest.schema_version <= crate::db::SCHEMA_VERSION, "backup database schema is newer than this RustProxy binary");
    ensure!(manifest.entries.len() <= 100_000, "backup contains too many files");
    let mut wrapped_key = None;
    let mut buffer = vec![0u8; 1024 * 1024];
    for expected in &manifest.entries {
        let path_len = read_u16(&mut file)? as usize;
        ensure!(path_len > 0 && path_len <= 4096, "invalid backup path length");
        let mut path_bytes = vec![0u8; path_len];
        file.read_exact(&mut path_bytes)?;
        let archive_path = String::from_utf8(path_bytes).context("backup path is not UTF-8")?;
        ensure!(archive_path == expected.path, "backup manifest entry order/path mismatch");
        let size = read_u64(&mut file)?;
        ensure!(size == expected.size, "backup manifest size mismatch");
        let mut hasher = Sha256::new();
        if archive_path == "keys/secret-store-key.enc" {
            ensure!(size <= 256, "wrapped secret store key is too large");
            let mut bytes = vec![0u8; size as usize];
            file.read_exact(&mut bytes)?;
            hasher.update(&bytes);
            wrapped_key = Some(bytes);
        } else {
            let relative = archive_path
                .strip_prefix("data/")
                .ok_or_else(|| anyhow::anyhow!("unsupported backup entry"))?;
            let relative = safe_relative(relative)?;
            let target = stage.join(relative);
            if let Some(parent) = target.parent() {
                private_dir(parent)?;
            }
            let mut output = private_file_options().create_new(true).open(&target)?;
            let mut remaining = size;
            while remaining > 0 {
                let take = usize::try_from(remaining.min(buffer.len() as u64))?;
                file.read_exact(&mut buffer[..take])?;
                output.write_all(&buffer[..take])?;
                hasher.update(&buffer[..take]);
                remaining -= take as u64;
            }
            output.sync_all()?;
        }
        ensure!(format!("{:x}", hasher.finalize()) == expected.sha256, "backup entry checksum mismatch");
    }
    let mut extra = [0u8; 1];
    ensure!(file.read(&mut extra)? == 0, "trailing data in backup payload");
    let key = wrapped_key.context("backup is missing Secret Store key material")?;
    ensure!(stage.join("config.sqlite3").is_file(), "backup is missing database");
    Ok((manifest, key))
}

pub async fn create(data_dir: &Path, output: &Path, password: &str) -> Result<BackupSummary> {
    crate::auth::prepare_directory(data_dir)?;
    let _lock = crate::auth::lock_directory(data_dir)
        .context("stop RustProxy before creating a full backup")?;
    let database = data_dir.join("config.sqlite3");
    ensure!(database.is_file(), "database does not exist at {}", database.display());
    crate::auth::prepare_database(&database)?;
    let store = crate::db::Store::open(&database, &crate::config::Config::default()).await?;
    crate::secret_store::initialize(data_dir)?;
    let cert_dir = data_dir.join("certs");
    if cert_dir.is_dir() {
        crate::secret_store::migrate_acme_credentials(&store, data_dir, &cert_dir).await?;
    }
    let parent = parent_or_dot(output);
    let data_root = fs::canonicalize(data_dir).context("cannot resolve data directory")?;
    let output_parent = fs::canonicalize(parent).context("cannot resolve backup output directory")?;
    ensure!(
        !output_parent.starts_with(&data_root),
        "backup output must be outside the RustProxy data directory"
    );
    let temp = create_temp_root(parent, "rustproxy-backup")?;
    let snapshot = temp.0.join("config.sqlite3");
    store.backup_to(&snapshot).await?;
    let envelope = store.load().await?;
    let crypto = new_crypto(password)?;
    let master = crate::secret_store::read_master_key_for_backup(data_dir)?;
    let key_blob = seal_master_key(master.as_ref(), crypto.key.as_ref())?;

    let (db_size, db_hash) = hash_file(&snapshot)?;
    let mut entries = vec![ArchiveEntry {
        manifest: ManifestEntry {
            path: "data/config.sqlite3".into(),
            size: db_size,
            sha256: db_hash,
        },
        source: EntrySource::File(snapshot),
    }];
    collect_data_files(data_dir, data_dir, &mut entries)?;
    entries.push(ArchiveEntry {
        manifest: ManifestEntry {
            path: "keys/secret-store-key.enc".into(),
            size: key_blob.len() as u64,
            sha256: hash_bytes(&key_blob),
        },
        source: EntrySource::Bytes(key_blob),
    });
    entries.sort_by(|a, b| a.manifest.path.cmp(&b.manifest.path));
    let manifest = Manifest {
        archive_version: ARCHIVE_VERSION,
        rustproxy_version: env!("CARGO_PKG_VERSION").into(),
        schema_version: crate::db::SCHEMA_VERSION,
        configuration_revision: envelope.revision,
        created_at_unix: crate::auth::now(),
        secret_store_encryption_version: 1,
        backup_encryption: "Argon2id + AES-256-GCM chunked AEAD".into(),
        entries: entries.iter().map(|entry| entry.manifest.clone()).collect(),
    };
    let plaintext = temp.0.join("archive.rpa");
    write_inner_archive(&plaintext, &manifest, &entries)?;
    encrypt_archive(&plaintext, output, &crypto)?;
    store.close().await;
    Ok(BackupSummary {
        path: output.to_path_buf(),
        files: manifest.entries.len(),
        configuration_revision: manifest.configuration_revision,
    })
}

pub async fn restore(archive: &Path, data_dir: &Path, password: &str) -> Result<BackupSummary> {
    let archive_meta = fs::symlink_metadata(archive).context("backup archive does not exist")?;
    ensure!(archive_meta.is_file() && !archive_meta.file_type().is_symlink(), "backup archive must be a regular file");
    let parent = parent_or_dot(data_dir);
    ensure!(parent.is_dir(), "restore parent directory does not exist");
    let old_lock = if data_dir.exists() {
        crate::auth::prepare_directory(data_dir)?;
        Some(crate::auth::lock_directory(data_dir).context("stop RustProxy before restore")?)
    } else {
        None
    };
    let temp = create_temp_root(parent, "rustproxy-restore")?;
    let plaintext = temp.0.join("archive.rpa");
    let backup_key = decrypt_archive(archive, &plaintext, password)?;
    let stage = temp.0.join("stage");
    private_dir(&stage)?;
    let (manifest, wrapped_key) = extract_inner_archive(&plaintext, &stage)?;
    let master = open_master_key(&wrapped_key, backup_key.as_ref())?;
    crate::secret_store::write_restored_master_key(&stage, master.as_ref())?;
    harden_tree(&stage)?;

    crate::auth::prepare_directory(&stage)?;
    let stage_db = stage.join("config.sqlite3");
    crate::auth::prepare_database(&stage_db)?;
    let store = crate::db::Store::open(&stage_db, &crate::config::Config::default()).await?;
    let envelope = store.load().await.context("restored configuration is unreadable")?;
    crate::secret_store::validate_all(&store, &stage)
        .await
        .context("restored Secret Store cannot be decrypted")?;
    store.close().await;
    for suffix in ["-wal", "-shm"] {
        let mut name = stage_db.as_os_str().to_os_string();
        name.push(suffix);
        let _ = fs::remove_file(PathBuf::from(name));
    }
    let stage_lock = crate::auth::lock_directory(&stage)?;
    let previous = temp.0.join("previous-data");
    if data_dir.exists() {
        fs::rename(data_dir, &previous).context("could not move current data directory aside")?;
    }
    if let Err(error) = fs::rename(&stage, data_dir) {
        if previous.exists() {
            let _ = fs::rename(&previous, data_dir);
        }
        return Err(error).context("could not atomically activate restored data directory");
    }
    drop(old_lock);
    if previous.exists() {
        fs::remove_dir_all(&previous).context("restore succeeded but old data directory could not be removed")?;
    }
    drop(stage_lock);
    Ok(BackupSummary {
        path: archive.to_path_buf(),
        files: manifest.entries.len(),
        configuration_revision: envelope.revision,
    })
}

pub fn generated_password() -> String {
    let mut bytes = [0u8; 32];
    OsRng.fill_bytes(&mut bytes);
    base64::engine::general_purpose::URL_SAFE_NO_PAD.encode(bytes)
}
