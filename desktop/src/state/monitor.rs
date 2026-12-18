//! On-demand status monitoring state for Desktop itself and connected Hosts.
//!
//! Sampling is strictly driven by visible monitoring surfaces (the Status Monitor panel or a
//! Host's Overview page in Settings while the main window is open). No background polling runs
//! while hidden or closed.

use super::{HostTab, SettingsPage, State};
use meerkat_protocol::view::{HostId, ProcessMetrics};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};
use sysinfo::{Pid, ProcessRefreshKind, ProcessesToUpdate, System};

const MIN_CPU_DELTA: Duration = Duration::from_millis(200);
const MAX_CPU_WINDOW: Duration = Duration::from_secs(60);

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct DesktopMetrics {
    pub process: ProcessMetrics,
    pub sampled_at_ms: i64,
}

struct DesktopProcessSampler {
    system: Option<System>,
    pid: Pid,
    started_at: Instant,
    last_sampled_at: Option<Instant>,
}

impl std::fmt::Debug for DesktopProcessSampler {
    fn fmt(&self, f: &mut std::fmt::Formatter<'_>) -> std::fmt::Result {
        f.debug_struct("DesktopProcessSampler")
            .field("pid", &self.pid.as_u32())
            .field("last_sampled_at", &self.last_sampled_at)
            .finish()
    }
}

impl DesktopProcessSampler {
    fn new() -> Self {
        Self {
            system: System::new().ok(),
            pid: Pid::from_u32(std::process::id()),
            started_at: Instant::now(),
            last_sampled_at: None,
        }
    }

    fn sample(&mut self, now: Instant) -> DesktopMetrics {
        let elapsed = self
            .last_sampled_at
            .map(|prev| now.saturating_duration_since(prev));
        let cpu_valid = elapsed.is_some_and(|dt| dt >= MIN_CPU_DELTA && dt <= MAX_CPU_WINDOW);

        let (cpu_percent_x10, memory_bytes, uptime_secs) =
            if let Some(system) = self.system.as_mut() {
                system.refresh_processes_specifics(
                    ProcessesToUpdate::Some(&[self.pid]),
                    true,
                    ProcessRefreshKind::nothing().with_cpu().with_memory(),
                );

                let entry = system.process(self.pid);
                let cpu_percent_x10 = if cpu_valid {
                    entry.map(|p| percent_to_x10(p.cpu_usage()))
                } else {
                    None
                };
                let memory_bytes = entry.map_or(0, |p| p.memory());
                let uptime_secs = entry
                    .map(|p| p.run_time())
                    .filter(|secs| *secs > 0)
                    .unwrap_or_else(|| now.saturating_duration_since(self.started_at).as_secs());
                (cpu_percent_x10, memory_bytes, uptime_secs)
            } else {
                (
                    None,
                    0,
                    now.saturating_duration_since(self.started_at).as_secs(),
                )
            };

        self.last_sampled_at = Some(now);
        DesktopMetrics {
            process: ProcessMetrics {
                pid: self.pid.as_u32(),
                cpu_percent_x10,
                memory_bytes,
                uptime_secs,
            },
            sampled_at_ms: now_ms(),
        }
    }
}

#[derive(Debug, Default)]
pub struct MonitorState {
    pub open: bool,
    pub desktop: Option<DesktopMetrics>,
    sampler: Option<DesktopProcessSampler>,
}

impl MonitorState {
    pub fn sample_desktop(&mut self) -> DesktopMetrics {
        let sampler = self.sampler.get_or_insert_with(DesktopProcessSampler::new);
        let snapshot = sampler.sample(Instant::now());
        self.desktop = Some(snapshot);
        snapshot
    }
}

impl State {
    /// Whether any status-monitoring surface is currently visible in the main window.
    pub fn status_monitor_active(&self) -> bool {
        if !self.chat_open || !self.main_window_visible {
            return false;
        }
        self.monitor.open || self.host_overview_visible()
    }

    fn host_overview_visible(&self) -> bool {
        self.settings_open
            && matches!(self.settings_page, SettingsPage::Host(_))
            && self.host_tab == HostTab::Overview
    }

    /// Connected Hosts that should be sampled right now.
    pub fn metrics_poll_hosts(&self) -> Vec<HostId> {
        if !self.chat_open || !self.main_window_visible {
            return Vec::new();
        }
        if self.monitor.open {
            return self
                .usage_hosts()
                .into_iter()
                .map(|(host_id, _)| host_id)
                .collect();
        }
        if self.host_overview_visible()
            && self.settings_online()
            && let Some(host_id) = self.settings_host_id()
        {
            return vec![host_id];
        }
        Vec::new()
    }

    /// Triggers one on-demand metrics refresh for Desktop (when the panel is open) and all
    /// currently visible target Hosts.
    pub fn refresh_status_monitor(&mut self) {
        if !self.chat_open || !self.main_window_visible {
            return;
        }
        if self.monitor.open {
            self.monitor.sample_desktop();
        }
        for host_id in self.metrics_poll_hosts() {
            self.hosts.request_host_metrics(&host_id);
        }
    }

    /// Application-level summary shown in the Desktop card: (connected_hosts, open_tabs, open_panes).
    pub fn desktop_monitor_counts(&self) -> (usize, usize, usize) {
        let connected_hosts = self.usage_hosts().len();
        let tab_order = self.tab_order();
        let open_tabs = tab_order.len();
        let open_panes: usize = tab_order.iter().map(|tab| self.panes_of(tab).len()).sum();
        (connected_hosts, open_tabs, open_panes)
    }
}

pub fn format_cpu_percent(cpu_percent_x10: Option<u32>) -> String {
    match cpu_percent_x10 {
        Some(x10) => format!("{:.1}%", f64::from(x10) / 10.0),
        None => "—".into(),
    }
}

pub fn format_bytes(bytes: u64) -> String {
    const KB: f64 = 1024.0;
    const MB: f64 = KB * 1024.0;
    const GB: f64 = MB * 1024.0;
    let b = bytes as f64;
    if b >= GB {
        format!("{:.1} GB", b / GB)
    } else if b >= MB {
        format!("{:.1} MB", b / MB)
    } else if b >= KB {
        format!("{:.0} KB", b / KB)
    } else {
        format!("{bytes} B")
    }
}

pub fn format_uptime(secs: u64) -> String {
    if secs < 60 {
        format!("{secs}s")
    } else if secs < 3600 {
        format!("{}m", secs / 60)
    } else if secs < 86_400 {
        let hours = secs / 3600;
        let mins = (secs % 3600) / 60;
        if mins == 0 {
            format!("{hours}h")
        } else {
            format!("{hours}h {mins}m")
        }
    } else {
        let days = secs / 86_400;
        let hours = (secs % 86_400) / 3600;
        if hours == 0 {
            format!("{days}d")
        } else {
            format!("{days}d {hours}h")
        }
    }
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
    use crate::state::fixtures;
    use crate::tray::Action;
    use meerkat_protocol::view::{ClientOperation, HostMetricsView, MachineMetrics};

    #[test]
    fn formatting_helpers_handle_common_values() {
        assert_eq!(format_cpu_percent(None), "—");
        assert_eq!(format_cpu_percent(Some(0)), "0.0%");
        assert_eq!(format_cpu_percent(Some(125)), "12.5%");

        assert_eq!(format_bytes(512), "512 B");
        assert_eq!(format_bytes(2048), "2 KB");
        assert_eq!(format_bytes(64 * 1024 * 1024), "64.0 MB");
        assert_eq!(format_bytes(16 * 1024 * 1024 * 1024), "16.0 GB");

        assert_eq!(format_uptime(45), "45s");
        assert_eq!(format_uptime(125), "2m");
        assert_eq!(format_uptime(3600), "1h");
        assert_eq!(format_uptime(3600 + 15 * 60), "1h 15m");
        assert_eq!(format_uptime(86_400 * 2 + 3600 * 3), "2d 3h");
    }

    #[test]
    fn status_monitor_only_polls_when_visible_and_stops_when_closed_or_hidden() {
        let (mut state, _dir) = fixtures::connected();
        state.chat_open = true;
        state.main_window_visible = true;
        state.settings_open = false;
        assert!(!state.status_monitor_active());
        assert!(state.metrics_poll_hosts().is_empty());

        // Opening the Status Monitor panel activates polling and samples Desktop + Hosts.
        state.apply(Action::ToggleStatusMonitor);
        assert!(state.monitor.open);
        assert!(state.status_monitor_active());
        assert!(state.monitor.desktop.is_some());
        assert_eq!(state.metrics_poll_hosts().len(), 1);
        let ops = fixtures::operations(&mut state);
        assert!(
            ops.iter()
                .any(|(_, op)| matches!(op, ClientOperation::ReadHostMetrics))
        );

        // Hiding the main window immediately disables polling.
        state.main_window_visible = false;
        assert!(!state.status_monitor_active());
        assert!(state.metrics_poll_hosts().is_empty());

        // Closing the panel disables polling even when the window is visible again.
        state.main_window_visible = true;
        state.apply(Action::CloseStatusMonitor);
        assert!(!state.monitor.open);
        assert!(!state.status_monitor_active());
        assert!(state.metrics_poll_hosts().is_empty());
    }

    #[test]
    fn host_overview_page_polls_only_the_viewed_host() {
        let (mut state, _dir) = fixtures::connected();
        state.chat_open = true;
        state.main_window_visible = true;
        state.apply(Action::OpenSettingsPage(SettingsPage::Host(
            crate::state::HostKey::Local,
        )));
        state.apply(Action::SetHostTab(HostTab::Overview));
        assert!(state.status_monitor_active());
        assert_eq!(state.metrics_poll_hosts().len(), 1);

        // Switching to another Host tab stops metrics polling.
        state.apply(Action::SetHostTab(HostTab::Agents));
        assert!(!state.status_monitor_active());
        assert!(state.metrics_poll_hosts().is_empty());
    }

    #[test]
    fn unsupported_host_is_not_polled_and_reply_updates_slot() {
        let (mut state, _dir) = fixtures::connected();
        let host_id = state.hosts.local_id().expect("local host").clone();
        state.chat_open = true;
        state.main_window_visible = true;

        // Simulate a legacy Host that does not advertise `host_metrics`.
        state.hosts.set_host_metrics_supported(&host_id, false);
        assert!(!state.hosts.host_metrics_supported(&host_id));
        assert!(!state.hosts.request_host_metrics(&host_id));

        // Re-enable capability and verify request + reply lifecycle.
        state.hosts.set_host_metrics_supported(&host_id, true);
        assert!(state.hosts.request_host_metrics(&host_id));
        // Second call while in flight is coalesced.
        assert!(!state.hosts.request_host_metrics(&host_id));

        let sample = HostMetricsView {
            sampled_at_ms: 1234,
            process: ProcessMetrics {
                pid: 99,
                cpu_percent_x10: Some(42),
                memory_bytes: 32 * 1024 * 1024,
                uptime_secs: 600,
            },
            machine: MachineMetrics {
                cpu_percent_x10: Some(310),
                cpu_cores: 8,
                memory_used_bytes: 8 * 1024 * 1024 * 1024,
                memory_total_bytes: 16 * 1024 * 1024 * 1024,
            },
        };
        let ticket = fixtures::operations(&mut state)
            .into_iter()
            .find_map(|(ticket, op)| {
                matches!(op, ClientOperation::ReadHostMetrics).then_some(ticket)
            })
            .expect("metrics submit command");
        fixtures::answer(
            &mut state,
            ticket,
            meerkat_protocol::view::ClientReplyPayload::HostMetrics(Box::new(sample)),
        );
        let metrics_state = state.hosts.host_metrics(&host_id).expect("metrics state");
        assert!(!metrics_state.in_flight);
        assert_eq!(metrics_state.latest, Some(sample));
        assert!(metrics_state.error.is_none());
    }
}
