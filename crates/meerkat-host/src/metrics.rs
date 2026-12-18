//! On-demand Host process and machine resource metrics for desktop clients.
//!
//! No background polling thread is started. The `sysinfo::System` instance is created lazily
//! on the first request and only refreshes this process's PID plus global CPU/memory.

use meerkat_protocol::view::{HostMetricsView, MachineMetrics, ProcessMetrics};
use std::sync::{Mutex, OnceLock};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use sysinfo::{
    CpuRefreshKind, MemoryRefreshKind, Pid, ProcessRefreshKind, ProcessesToUpdate, System,
};

/// Coalesces bursts when multiple desktop clients poll the same Host simultaneously.
const CACHE_TTL: Duration = Duration::from_secs(1);
/// Minimum interval required for delta-based CPU% to be meaningful.
const MIN_CPU_DELTA: Duration = Duration::from_millis(200);
/// Samples older than this are treated as a fresh baseline rather than a long-window average.
const MAX_CPU_WINDOW: Duration = Duration::from_secs(60);

pub struct MetricsSampler {
    system: Option<System>,
    pid: Pid,
    started_at: Instant,
    last_sampled_at: Option<Instant>,
    last_snapshot: Option<HostMetricsView>,
}

impl MetricsSampler {
    pub fn new() -> Self {
        Self::for_pid(Pid::from_u32(std::process::id()))
    }

    fn for_pid(pid: Pid) -> Self {
        Self {
            system: System::new().ok(),
            pid,
            started_at: Instant::now(),
            last_sampled_at: None,
            last_snapshot: None,
        }
    }

    /// Samples Host process and machine metrics. Reuses the cached snapshot within [`CACHE_TTL`].
    pub fn sample(&mut self, now: Instant) -> HostMetricsView {
        if let (Some(last_at), Some(cached)) = (self.last_sampled_at, self.last_snapshot)
            && now.saturating_duration_since(last_at) < CACHE_TTL
        {
            return cached;
        }
        self.sample_uncached(now)
    }

    fn sample_uncached(&mut self, now: Instant) -> HostMetricsView {
        let elapsed = self
            .last_sampled_at
            .map(|prev| now.saturating_duration_since(prev));
        let cpu_valid = elapsed.is_some_and(|dt| dt >= MIN_CPU_DELTA && dt <= MAX_CPU_WINDOW);

        let (
            process_cpu,
            memory_bytes,
            uptime_secs,
            machine_cpu,
            cpu_cores,
            memory_used_bytes,
            memory_total_bytes,
        ) = if let Some(system) = self.system.as_mut() {
            system.refresh_cpu_specifics(CpuRefreshKind::nothing().with_usage());
            system.refresh_memory_specifics(MemoryRefreshKind::nothing().with_ram());
            system.refresh_processes_specifics(
                ProcessesToUpdate::Some(&[self.pid]),
                true,
                ProcessRefreshKind::nothing().with_cpu().with_memory(),
            );

            let process_entry = system.process(self.pid);
            let process_cpu = if cpu_valid {
                process_entry.map(|p| percent_to_x10(p.cpu_usage()))
            } else {
                None
            };
            let memory_bytes = process_entry.map_or(0, |p| p.memory());
            let uptime_secs = process_entry
                .map(|p| p.run_time())
                .filter(|secs| *secs > 0)
                .unwrap_or_else(|| now.saturating_duration_since(self.started_at).as_secs());

            let machine_cpu = if cpu_valid {
                Some(percent_to_x10(system.global_cpu_usage().clamp(0.0, 100.0)))
            } else {
                None
            };
            let cpu_cores = u32::try_from(system.cpus().len()).unwrap_or(u32::MAX);
            (
                process_cpu,
                memory_bytes,
                uptime_secs,
                machine_cpu,
                cpu_cores,
                system.used_memory(),
                system.total_memory(),
            )
        } else {
            (
                None,
                0,
                now.saturating_duration_since(self.started_at).as_secs(),
                None,
                0,
                0,
                0,
            )
        };

        let snapshot = HostMetricsView {
            sampled_at_ms: now_ms(),
            process: ProcessMetrics {
                pid: self.pid.as_u32(),
                cpu_percent_x10: process_cpu,
                memory_bytes,
                uptime_secs,
            },
            machine: MachineMetrics {
                cpu_percent_x10: machine_cpu,
                cpu_cores,
                memory_used_bytes,
                memory_total_bytes,
            },
        };

        self.last_sampled_at = Some(now);
        self.last_snapshot = Some(snapshot);
        snapshot
    }
}

impl Default for MetricsSampler {
    fn default() -> Self {
        Self::new()
    }
}

/// Samples the current Host process and machine using a process-wide lazy sampler.
pub fn sample_host_metrics() -> HostMetricsView {
    static SAMPLER: OnceLock<Mutex<MetricsSampler>> = OnceLock::new();
    let mutex = SAMPLER.get_or_init(|| Mutex::new(MetricsSampler::new()));
    let mut guard = mutex.lock().unwrap_or_else(|e| e.into_inner());
    guard.sample(Instant::now())
}

fn percent_to_x10(percent: f32) -> u32 {
    if !percent.is_finite() || percent <= 0.0 {
        return 0;
    }
    (percent.min(100_000.0) * 10.0).round() as u32
}

fn now_ms() -> i64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .ok()
        .and_then(|d| i64::try_from(d.as_millis()).ok())
        .unwrap_or(0)
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn baseline_has_no_cpu_then_second_sample_produces_cpu_and_caches_within_ttl() {
        let mut sampler = MetricsSampler::new();
        let t0 = Instant::now();
        let first = sampler.sample(t0);
        assert_eq!(first.process.pid, std::process::id());
        assert_eq!(first.process.cpu_percent_x10, None);
        assert_eq!(first.machine.cpu_percent_x10, None);
        assert!(first.machine.cpu_cores >= 1);
        assert!(first.machine.memory_total_bytes > 0);

        // Within CACHE_TTL, returns the cached baseline snapshot without resampling.
        let cached = sampler.sample(t0 + Duration::from_millis(500));
        assert_eq!(cached, first);

        // After CACHE_TTL and within MAX_CPU_WINDOW, CPU percentages are populated.
        let second = sampler.sample(t0 + Duration::from_secs(2));
        assert!(second.process.cpu_percent_x10.is_some());
        assert!(second.machine.cpu_percent_x10.is_some());

        // After a long idle gap, treats the sample as a fresh baseline again.
        let stale = sampler.sample(t0 + Duration::from_secs(120));
        assert_eq!(stale.process.cpu_percent_x10, None);
        assert_eq!(stale.machine.cpu_percent_x10, None);
    }

    #[test]
    fn percent_to_x10_handles_edges() {
        assert_eq!(percent_to_x10(-1.0), 0);
        assert_eq!(percent_to_x10(f32::NAN), 0);
        assert_eq!(percent_to_x10(f32::INFINITY), 0);
        assert_eq!(percent_to_x10(12.34), 123);
        assert_eq!(percent_to_x10(99.96), 1000);
    }
}
