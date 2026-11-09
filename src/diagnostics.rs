use crate::system_stats::{self, Counters, View};
use std::{
    sync::{Arc, RwLock},
    time::Duration,
};

#[derive(Default)]
pub struct Diagnostics {
    latest: RwLock<View>,
}
impl Diagnostics {
    pub fn view(&self) -> View {
        self.latest
            .read()
            .unwrap_or_else(|e| e.into_inner())
            .clone()
    }
    pub fn start(stop: tokio_util::sync::CancellationToken) -> Arc<Self> {
        let this = Arc::new(Self::default());
        let sampler = this.clone();
        tokio::spawn(async move {
            let mut previous: Option<(View, Counters)> = None;
            loop {
                let sample =
                    tokio::task::spawn_blocking(move || system_stats::sample(previous)).await;
                if let Ok((view, counters)) = sample {
                    *sampler.latest.write().unwrap_or_else(|e| e.into_inner()) = view.clone();
                    previous = Some((view, counters));
                } else {
                    previous = None;
                }
                tokio::select! { _ = stop.cancelled() => break, _ = tokio::time::sleep(Duration::from_secs(2)) => {} }
            }
        });
        this
    }

    pub fn prometheus(&self) -> String {
        let v = self.view();
        let mut text = String::new();
        text.push_str(&format!(
            "# TYPE rust_proxy_diagnostics_source_info gauge\nrust_proxy_diagnostics_source_info{{source=\"{}\"}} 1\n",
            v.source
        ));
        text.push_str(&format!(
            "# TYPE rust_proxy_platform_info gauge\nrust_proxy_platform_info{{platform=\"{}\"}} 1\n",
            v.platform
        ));
        let mut gauge = |name: &str, value: Option<f64>| {
            if let Some(value) = value {
                text.push_str(&format!(
                    "# TYPE rust_proxy_{name} gauge\nrust_proxy_{name} {value}\n"
                ));
            }
        };
        gauge(
            "diagnostics_sampled_at_seconds",
            Some(v.sampled_at_ms as f64 / 1000.0),
        );
        gauge("system_cpu_percent", v.cpu_percent);
        gauge("process_cpu_percent", v.process_cpu_percent);
        gauge("system_logical_cpus", v.logical_cpus.map(|v| v as f64));
        gauge(
            "system_memory_total_bytes",
            v.memory_total_bytes.map(|v| v as f64),
        );
        gauge(
            "system_memory_used_bytes",
            v.memory_used_bytes.map(|v| v as f64),
        );
        gauge(
            "system_swap_total_bytes",
            v.system_swap_total_bytes.map(|v| v as f64),
        );
        gauge(
            "system_swap_used_bytes",
            v.system_swap_used_bytes.map(|v| v as f64),
        );
        gauge(
            "system_uptime_seconds",
            v.system_uptime_seconds.map(|v| v as f64),
        );
        gauge("process_rss_bytes", v.process_rss_bytes.map(|v| v as f64));
        gauge(
            "process_virtual_memory_bytes",
            v.process_virtual_memory_bytes.map(|v| v as f64),
        );
        gauge(
            "process_virtual_memory_max_bytes",
            v.process_virtual_memory_max_bytes.map(|v| v as f64),
        );
        gauge(
            "process_start_time_seconds",
            v.process_start_time_seconds.map(|v| v as f64),
        );
        gauge(
            "process_rss_anon_bytes",
            v.process_rss_anon_bytes.map(|v| v as f64),
        );
        gauge(
            "process_rss_file_bytes",
            v.process_rss_file_bytes.map(|v| v as f64),
        );
        gauge(
            "process_rss_shmem_bytes",
            v.process_rss_shmem_bytes.map(|v| v as f64),
        );
        gauge("process_data_bytes", v.process_data_bytes.map(|v| v as f64));
        gauge("process_swap_bytes", v.process_swap_bytes.map(|v| v as f64));
        gauge("process_open_fds", v.open_fds.map(|v| v as f64));
        gauge("process_max_fds", v.max_fds.map(|v| v as f64));
        gauge("process_threads", v.process_threads.map(|v| v as f64));
        if let Some(load) = v.load_average {
            gauge("system_load1", Some(load[0]));
            gauge("system_load5", Some(load[1]));
            gauge("system_load15", Some(load[2]));
        }
        gauge(
            "system_network_rx_bytes",
            v.network_rx_bytes.map(|v| v as f64),
        );
        gauge(
            "system_network_tx_bytes",
            v.network_tx_bytes.map(|v| v as f64),
        );
        gauge(
            "system_network_rx_bytes_per_second",
            v.network_rx_bytes_per_second,
        );
        gauge(
            "system_network_tx_bytes_per_second",
            v.network_tx_bytes_per_second,
        );
        gauge("process_read_bytes", v.process_read_bytes.map(|v| v as f64));
        gauge(
            "process_write_bytes",
            v.process_write_bytes.map(|v| v as f64),
        );
        gauge(
            "cgroup_memory_current_bytes",
            v.cgroup_memory_current_bytes.map(|v| v as f64),
        );
        gauge(
            "cgroup_memory_max_bytes",
            v.cgroup_memory_max_bytes.map(|v| v as f64),
        );
        text
    }
}

/// Heap statistics reported by the glibc allocator (`mallinfo2`).
///
/// `free_bytes` is memory the allocator keeps for reuse (fragmentation and
/// not-yet-returned pages). Part of it may already be released to the kernel
/// by `malloc_trim`, so it is an upper bound of the resident share.
#[derive(Debug, Clone, Copy, serde::Serialize)]
pub struct AllocatorStats {
    pub allocator: &'static str,
    pub heap_bytes: u64,
    pub in_use_bytes: u64,
    pub free_bytes: u64,
    pub releasable_bytes: u64,
    pub mmap_bytes: u64,
    pub mmap_blocks: u64,
}

/// Returns glibc heap statistics, sampled at most every two seconds because
/// `mallinfo2` walks every arena under its lock. `None` on other allocators
/// (musl, non-Linux or the optional mimalloc build).
pub fn allocator_stats() -> Option<AllocatorStats> {
    #[cfg(all(target_os = "linux", target_env = "gnu", not(feature = "mimalloc")))]
    {
        use std::sync::Mutex;
        use std::time::{Duration, Instant};
        static LAST: Mutex<Option<(Instant, AllocatorStats)>> = Mutex::new(None);
        let mut last = LAST.lock().unwrap_or_else(|e| e.into_inner());
        if let Some((at, stats)) = *last {
            if at.elapsed() < Duration::from_secs(2) {
                return Some(stats);
            }
        }
        // SAFETY: mallinfo2 has no preconditions and only reads allocator state.
        let info = unsafe { libc::mallinfo2() };
        let stats = AllocatorStats {
            allocator: "glibc",
            heap_bytes: info.arena as u64,
            in_use_bytes: info.uordblks as u64,
            free_bytes: info.fordblks as u64,
            releasable_bytes: info.keepcost as u64,
            mmap_bytes: info.hblkhd as u64,
            mmap_blocks: info.hblks as u64,
        };
        *last = Some((Instant::now(), stats));
        Some(stats)
    }
    #[cfg(not(all(target_os = "linux", target_env = "gnu", not(feature = "mimalloc"))))]
    {
        None
    }
}

pub fn trim_allocator() -> bool {
    #[cfg(all(target_os = "linux", target_env = "gnu"))]
    unsafe {
        libc::malloc_trim(0) != 0
    }
    #[cfg(not(all(target_os = "linux", target_env = "gnu")))]
    {
        false
    }
}
