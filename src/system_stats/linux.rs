use super::View;
use std::fs;

fn key_value(text: &str, name: &str) -> Option<u64> {
    text.lines().find_map(|line| {
        let (key, rest) = line.split_once(':')?;
        (key == name)
            .then(|| rest.split_whitespace().next()?.parse().ok())
            .flatten()
    })
}

pub(crate) fn augment(view: &mut View) {
    if let Ok(stat) = fs::read_to_string("/proc/stat") {
        view.logical_cpus = Some(
            stat.lines()
                .filter(|line| line.starts_with("cpu") && line.as_bytes().get(3).is_some_and(u8::is_ascii_digit))
                .count(),
        )
        .filter(|count| *count > 0);
    }
    // Linux-specific augmentation preserves fields and units that existed before
    // the cross-platform library adapter. Generic CPU/load/network/process
    // metrics are deliberately collected by the shared API in mod.rs.
    if let Ok(mem) = fs::read_to_string("/proc/meminfo") {
        view.memory_total_bytes = key_value(&mem, "MemTotal").map(|n| n.saturating_mul(1024));
        view.memory_used_bytes = view
            .memory_total_bytes
            .zip(key_value(&mem, "MemAvailable"))
            .map(|(total, available)| total.saturating_sub(available.saturating_mul(1024)));
    }
    if let Ok(status) = fs::read_to_string("/proc/self/status") {
        view.process_rss_bytes = key_value(&status, "VmRSS").map(|n| n.saturating_mul(1024));
        view.process_rss_anon_bytes = key_value(&status, "RssAnon").map(|n| n.saturating_mul(1024));
        view.process_rss_file_bytes = key_value(&status, "RssFile").map(|n| n.saturating_mul(1024));
        view.process_rss_shmem_bytes = key_value(&status, "RssShmem").map(|n| n.saturating_mul(1024));
        view.process_data_bytes = key_value(&status, "VmData").map(|n| n.saturating_mul(1024));
        view.process_swap_bytes = key_value(&status, "VmSwap").map(|n| n.saturating_mul(1024));
        view.process_threads = key_value(&status, "Threads");
    }
    view.open_fds = fs::read_dir("/proc/self/fd")
        .ok()
        .map(|entries| entries.filter_map(Result::ok).count())
        .or(view.open_fds);
    if let Ok(io) = fs::read_to_string("/proc/self/io") {
        view.process_read_bytes = key_value(&io, "read_bytes");
        view.process_write_bytes = key_value(&io, "write_bytes");
    }
    if let Some(group) = fs::read_to_string("/proc/self/cgroup")
        .ok()
        .and_then(|text| {
            text.lines()
                .find_map(|line| line.strip_prefix("0::").map(str::to_owned))
        })
        .filter(|path| {
            path.starts_with('/') && !path.split('/').any(|part| part == ".." || part == ".")
        })
    {
        let directory = std::path::Path::new("/sys/fs/cgroup").join(group.trim_start_matches('/'));
        view.cgroup_memory_current_bytes = fs::read_to_string(directory.join("memory.current"))
            .ok()
            .and_then(|s| s.trim().parse().ok());
        view.cgroup_memory_max_bytes = fs::read_to_string(directory.join("memory.max"))
            .ok()
            .and_then(|s| s.trim().parse().ok());
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn proc_values_and_unavailable_are_distinct() {
        assert_eq!(
            key_value(
                "VmRSS:\t123 kB\nRssAnon:\t100 kB\nRssFile:\t20 kB\nRssShmem:\t3 kB\nThreads:\t2\n",
                "VmRSS"
            ),
            Some(123)
        );
        assert_eq!(key_value("", "VmRSS"), None);
    }
}
