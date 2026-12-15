use super::super::ProtocolError;
use crate::v1 as pb;

/// Resource metrics for a single process (Desktop or Host itself, excluding Agent children).
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ProcessMetrics {
    pub pid: u32,
    /// CPU usage in tenths of a percent (e.g. `125` = `12.5%`). Absent on the initial baseline.
    pub cpu_percent_x10: Option<u32>,
    pub memory_bytes: u64,
    pub uptime_secs: u64,
}

impl From<pb::DesktopProcessMetrics> for ProcessMetrics {
    fn from(v: pb::DesktopProcessMetrics) -> Self {
        Self {
            pid: v.pid,
            cpu_percent_x10: v.cpu_percent_x10,
            memory_bytes: v.memory_bytes,
            uptime_secs: v.uptime_secs,
        }
    }
}

impl From<ProcessMetrics> for pb::DesktopProcessMetrics {
    fn from(v: ProcessMetrics) -> Self {
        Self {
            pid: v.pid,
            cpu_percent_x10: v.cpu_percent_x10,
            memory_bytes: v.memory_bytes,
            uptime_secs: v.uptime_secs,
        }
    }
}

/// Machine-wide resource overview where a Host runs.
#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct MachineMetrics {
    /// CPU usage in tenths of a percent (e.g. `342` = `34.2%`). Absent on the initial baseline.
    pub cpu_percent_x10: Option<u32>,
    pub cpu_cores: u32,
    pub memory_used_bytes: u64,
    pub memory_total_bytes: u64,
}

impl From<pb::DesktopMachineMetrics> for MachineMetrics {
    fn from(v: pb::DesktopMachineMetrics) -> Self {
        Self {
            cpu_percent_x10: v.cpu_percent_x10,
            cpu_cores: v.cpu_cores,
            memory_used_bytes: v.memory_used_bytes,
            memory_total_bytes: v.memory_total_bytes,
        }
    }
}

impl From<MachineMetrics> for pb::DesktopMachineMetrics {
    fn from(v: MachineMetrics) -> Self {
        Self {
            cpu_percent_x10: v.cpu_percent_x10,
            cpu_cores: v.cpu_cores,
            memory_used_bytes: v.memory_used_bytes,
            memory_total_bytes: v.memory_total_bytes,
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct HostMetricsView {
    pub sampled_at_ms: i64,
    pub process: ProcessMetrics,
    pub machine: MachineMetrics,
}

impl TryFrom<pb::DesktopHostMetrics> for HostMetricsView {
    type Error = ProtocolError;

    fn try_from(v: pb::DesktopHostMetrics) -> Result<Self, Self::Error> {
        let process = v
            .process
            .ok_or(ProtocolError::InvalidField("host_metrics.process"))?
            .into();
        let machine = v
            .machine
            .ok_or(ProtocolError::InvalidField("host_metrics.machine"))?
            .into();
        Ok(Self {
            sampled_at_ms: v.sampled_at_ms,
            process,
            machine,
        })
    }
}

impl From<HostMetricsView> for pb::DesktopHostMetrics {
    fn from(v: HostMetricsView) -> Self {
        Self {
            sampled_at_ms: v.sampled_at_ms,
            process: Some(v.process.into()),
            machine: Some(v.machine.into()),
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn host_metrics_round_trips_and_rejects_missing_parts() {
        let view = HostMetricsView {
            sampled_at_ms: 1_700_000_000_000,
            process: ProcessMetrics {
                pid: 4242,
                cpu_percent_x10: Some(35),
                memory_bytes: 64 * 1024 * 1024,
                uptime_secs: 3600,
            },
            machine: MachineMetrics {
                cpu_percent_x10: None,
                cpu_cores: 10,
                memory_used_bytes: 16 * 1024 * 1024 * 1024,
                memory_total_bytes: 32 * 1024 * 1024 * 1024,
            },
        };
        let wire: pb::DesktopHostMetrics = view.into();
        assert_eq!(HostMetricsView::try_from(wire), Ok(view));

        let missing_process = pb::DesktopHostMetrics {
            sampled_at_ms: 1,
            process: None,
            machine: Some(view.machine.into()),
        };
        assert_eq!(
            HostMetricsView::try_from(missing_process),
            Err(ProtocolError::InvalidField("host_metrics.process"))
        );

        let missing_machine = pb::DesktopHostMetrics {
            sampled_at_ms: 1,
            process: Some(view.process.into()),
            machine: None,
        };
        assert_eq!(
            HostMetricsView::try_from(missing_machine),
            Err(ProtocolError::InvalidField("host_metrics.machine"))
        );
    }
}
