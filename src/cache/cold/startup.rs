impl Cache {
    fn cold_root_for(&self, settings: &Settings) -> Option<PathBuf> {
        if !settings.cold_enabled {
            return None;
        }
        let data_root = self.data_root.as_ref()?;
        let path = Path::new(&settings.cold_path);
        if path.is_absolute() {
            external_cold_root(path)
        } else {
            Some(data_root.join(path))
        }
    }
    fn load_cold_startup(&self) {
        let settings = self
            .tier_settings
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .clone();
        let Some(root) = self.cold_root_for(&settings) else {
            return;
        };
        let revision = self
            .store
            .lock()
            .unwrap_or_else(|e| e.into_inner())
            .revision;
        let Ok(read_dir) = std::fs::read_dir(&root) else {
            return;
        };

        let mut shard_dirs = Vec::new();
        for item in read_dir.flatten() {
            let path = item.path();
            if path.is_file() {
                let extension = path
                    .extension()
                    .and_then(|v| v.to_str())
                    .unwrap_or_default();
                if matches!(extension, "json" | "body" | "tmp") {
                    let _ = std::fs::remove_file(path);
                }
                continue;
            }
            let Some(name) = path.file_name().and_then(|v| v.to_str()) else {
                continue;
            };
            if name.len() == 2 && name.bytes().all(|b| b.is_ascii_hexdigit()) {
                shard_dirs.push(path);
            }
        }

        let mut loaded = Vec::new();
        for shard in shard_dirs {
            let Some(shard_name) = shard.file_name().and_then(|v| v.to_str()) else {
                continue;
            };
            let Ok(items) = std::fs::read_dir(&shard) else {
                continue;
            };
            for item in items.flatten() {
                let path = item.path();
                if path.extension().and_then(|v| v.to_str()) != Some("json") {
                    continue;
                }
                let Ok(bytes) = std::fs::read(&path) else {
                    self.counters.cold_errors.fetch_add(1, Ordering::Relaxed);
                    continue;
                };
                let Ok(file) = serde_json::from_slice::<ColdFile>(&bytes) else {
                    self.counters.cold_errors.fetch_add(1, Ordering::Relaxed);
                    continue;
                };
                let body_path = shard.join(&file.body_file);
                let expected_scope_revision = self
                    .scope_revisions
                    .lock()
                    .unwrap_or_else(|e| e.into_inner())
                    .get(&file.scope)
                    .copied()
                    .unwrap_or(0);
                if file.format != COLD_FORMAT_VERSION
                    || file.revision != revision
                    || file.scope_revision != expected_scope_revision
                {
                    let _ = std::fs::remove_file(&path);
                    let _ = std::fs::remove_file(&body_path);
                    continue;
                }
                let Some(key) = parse_key_hex(&file.key) else {
                    continue;
                };
                if !file.key[..2].eq_ignore_ascii_case(shard_name) {
                    continue;
                }
                let Some(base_key) = parse_key_hex(&file.base_key) else {
                    continue;
                };
                let mut vary = file.vary.clone();
                if vary.len() > 64
                    || vary
                        .iter()
                        .any(|name| name.parse::<http::HeaderName>().is_err())
                {
                    continue;
                }
                vary.sort();
                vary.dedup();
                if path.file_stem().and_then(|v| v.to_str()) != Some(file.key.as_str()) {
                    continue;
                }
                let Some(stored_headers) = pairs_to_headers(&file.headers) else {
                    continue;
                };
                if body_path.parent() != Some(shard.as_path()) {
                    continue;
                }
                let Ok(body_meta) = std::fs::metadata(&body_path) else {
                    continue;
                };
                let Some(body_sha256) = parse_key_hex(&file.body_sha256) else {
                    continue;
                };
                if body_meta.len() != file.body_bytes as u64 {
                    continue;
                }
                let origin_etag = file
                    .origin_etag
                    .as_deref()
                    .and_then(|v| crate::headers::header_value(v).ok());
                let origin_last_modified = file
                    .origin_last_modified
                    .as_deref()
                    .and_then(|v| crate::headers::header_value(v).ok());
                let stored_at = system_time_ms(file.stored_at_ms);
                let current_age = file
                    .age_at_store_seconds
                    .saturating_add(stored_at.elapsed().unwrap_or_default().as_secs());
                if current_age
                    >= retention_deadline(
                        file.ttl,
                        file.stale_while_revalidate,
                        file.stale_if_error,
                        origin_etag.is_some() || origin_last_modified.is_some(),
                    )
                {
                    let _ = std::fs::remove_file(&path);
                    let _ = std::fs::remove_file(&body_path);
                    continue;
                }
                loaded.push((
                    key,
                    ColdEntry {
                        base_key,
                        vary,
                        revision,
                        scope: file.scope,
                        scheme: file.scheme,
                        authority: if file.authority.is_empty() {
                            file.domain.clone()
                        } else {
                            file.authority
                        },
                        domain: file.domain,
                        path: file.path.clone(),
                        target: if file.target.is_empty() {
                            file.path
                        } else {
                            file.target
                        },
                        tags: file.tags,
                        created_at: if file.created_at_ms == 0 {
                            stored_at
                        } else {
                            system_time_ms(file.created_at_ms)
                        },
                        body_path,
                        meta_path: path,
                        body_bytes: file.body_bytes,
                        body_sha256,
                        disk_bytes: body_meta.len().saturating_add(bytes.len() as u64),
                        stored_at,
                        last_access: if file.last_access_ms == 0 {
                            stored_at
                        } else {
                            system_time_ms(file.last_access_ms)
                        },
                        age_at_store_seconds: file.age_at_store_seconds,
                        resident_age_at_store_seconds: file.resident_age_at_store_seconds,
                        ttl: file.ttl,
                        stale_while_revalidate: file.stale_while_revalidate,
                        stale_if_error: file.stale_if_error,
                        must_revalidate: file.must_revalidate,
                        proxy_revalidate: file.proxy_revalidate,
                        has_validator: origin_etag.is_some() || origin_last_modified.is_some(),
                        hits: file.hits,
                        transformed: file.transformed,
                        sequence: 0,
                        generation: 0,
                        skip_compression: file.skip_compression,
                        requires_revalidation: file.requires_revalidation,
                        status: cached_status(&stored_headers).as_u16(),
                        pinned_reads: 0,
                    },
                ));
            }
        }
        loaded.sort_by_key(|(_, entry)| entry.last_access);
        let mut cold = self.cold.lock().unwrap_or_else(|e| e.into_inner());
        for (key, mut entry) in loaded {
            for key in incompatible_cold_variants(&cold, &entry.base_key, &entry.vary) {
                if let Some(old) = cold.remove(&key) {
                    let _ = std::fs::remove_file(old.meta_path);
                    let _ = std::fs::remove_file(old.body_path);
                }
            }
            while cold.entries.len() >= settings.cold_max_entries
                || cold.bytes.saturating_add(entry.disk_bytes) > settings.cold_max_bytes
            {
                let Some((_, key)) = cold.lru.first_key_value().map(|(seq, key)| (*seq, *key))
                else {
                    break;
                };
                if let Some(old) = cold.remove(&key) {
                    let _ = std::fs::remove_file(old.meta_path);
                    let _ = std::fs::remove_file(old.body_path);
                }
            }
            entry.sequence = cold.next_sequence();
            entry.generation = entry.sequence;
            cold.bytes = cold.bytes.saturating_add(entry.disk_bytes);
            cold.lru.insert(entry.sequence, key);
            cold.index_variant(entry.base_key, key);
            cold.entries.insert(key, entry);
        }
    }
}

/// Marker written into a COLD directory outside the data directory. RustProxy deletes `.json`,
/// `.body` and `.tmp` files in its COLD root, so it only adopts an external directory that is
/// empty or already carries this marker.
pub const COLD_DIRECTORY_MARKER: &str = ".rustproxy-cold";
const COLD_DIRECTORY_RETRY: std::time::Duration = std::time::Duration::from_secs(30);

fn external_cold_root(path: &Path) -> Option<PathBuf> {
    static VERIFIED: std::sync::LazyLock<
        std::sync::Mutex<HashMap<PathBuf, Result<(), std::time::Instant>>>,
    > = std::sync::LazyLock::new(Default::default);
    let mut verified = VERIFIED.lock().unwrap_or_else(|e| e.into_inner());
    match verified.get(path) {
        Some(Ok(())) => return Some(path.to_path_buf()),
        Some(Err(at)) if at.elapsed() < COLD_DIRECTORY_RETRY => return None,
        _ => {}
    }
    match prepare_external_cold_root(path) {
        Ok(()) => {
            verified.insert(path.to_path_buf(), Ok(()));
            Some(path.to_path_buf())
        }
        Err(error) => {
            tracing::warn!(
                path = %path.display(),
                %error,
                "COLD cache directory is not usable; COLD tier stays inactive (retried every 30 s)"
            );
            verified.insert(path.to_path_buf(), Err(std::time::Instant::now()));
            None
        }
    }
}

fn prepare_external_cold_root(path: &Path) -> std::io::Result<()> {
    let marker = path.join(COLD_DIRECTORY_MARKER);
    if marker.is_file() {
        return Ok(());
    }
    std::fs::create_dir_all(path)?;
    if std::fs::read_dir(path)?.next().is_some() {
        return Err(std::io::Error::other(format!(
            "directory is not empty and has no {COLD_DIRECTORY_MARKER} marker; use an empty directory"
        )));
    }
    std::fs::write(
        &marker,
        b"RustProxy COLD cache directory. Files here are managed and deleted by RustProxy.\n",
    )
}

/// Removes everything in a COLD root. An external root (with marker) keeps the directory itself
/// and its marker, so a mount point and its permissions survive a cache purge.
async fn purge_cold_directory(path: &Path) -> std::io::Result<()> {
    if !tokio::fs::try_exists(path.join(COLD_DIRECTORY_MARKER))
        .await
        .unwrap_or(false)
    {
        return tokio::fs::remove_dir_all(path).await;
    }
    let mut items = tokio::fs::read_dir(path).await?;
    let mut result = Ok(());
    while let Some(item) = items.next_entry().await? {
        if item.file_name() == COLD_DIRECTORY_MARKER {
            continue;
        }
        let outcome = if item.file_type().await?.is_dir() {
            tokio::fs::remove_dir_all(item.path()).await
        } else {
            tokio::fs::remove_file(item.path()).await
        };
        if let Err(error) = outcome {
            result = Err(error);
        }
    }
    result
}
