//! Platform-independent telemetry snapshot models and JSONL serialization for
//! deterministic `--record` / `--replay` testing.

#![forbid(unsafe_code)]

pub mod diagnose;
pub mod fixtures;
pub mod fleet;
pub mod json_output;
pub mod jsonl;
pub mod proc_query;
pub mod schema;
pub mod summary;

pub use diagnose::{
    DiagnosticCategory, DiagnosticEntity, DiagnosticEvidence, DiagnosticFinding,
    DiagnosticSeverity, DiagnosticsReport, HealthStatus, SkippedCheck, diagnose_fleet,
    diagnose_snapshot, diagnose_window,
};
pub use fleet::{
    DEFAULT_AGENT_INTERVAL_SECS, DEFAULT_AGENT_RETENTION_MINS, DEFAULT_FLEET_PORT, DiskIoRate,
    FLEET_SCHEMA_VERSION, FleetNodeSnapshot, FleetSamplesResponse, FleetViewNode,
    FleetViewSnapshot, INCOMPATIBLE_AGENT_REASON, JsonFleetEnvelope, MAX_AGENT_INTERVAL_SECS,
    MAX_AGENT_RETENTION_MINS, MIN_AGENT_INTERVAL_SECS, MIN_AGENT_RETENTION_MINS, NetIoRate,
    NodeSample, NodeStatus, classify_node_status, is_compatible_fleet_schema,
};

pub use json_output::{
    JSON_SCHEMA_VERSION, JsonErrorBody, JsonErrorEnvelope, JsonSections, JsonSnapshotEnvelope,
    VALID_SECTION_NAMES,
};
pub use jsonl::{
    JsonlError, RecordStats, SnapshotRecorder, parse_jsonl_file, parse_jsonl_reader,
    write_snapshot_line,
};
pub use proc_query::{
    HeadlessQuery, ProcSortField, ProcessTreeNode, ProcsQueryMeta, QueryFilter, ServiceJsonEntry,
    ServiceLinkedProcess, ServiceStateFilter, ServicesQueryMeta, build_acyclic_adjacency,
};
pub use schema::{
    JSON_SCHEMA_DRAFT_2020_12, SchemaMode, VALID_SCHEMA_MODES, build_json_schema,
    validate_against_schema,
};
pub use summary::{
    BatterySummary, CpuSummary, DEFAULT_SUMMARY_TOP, DiskSummary, GpuSummary, JsonSummaryEnvelope,
    MemSummary, NetSummary, ProcessWindowEntry, ProcsWindowSummary, ScalarStats,
    SummarySeriesPoint, U64Stats,
};

use serde::{Deserialize, Serialize};

/// Canonical `DataState::Unavailable` reason emitted by Unix collectors where OS service manager
/// telemetry (`systemd`/`launchd`) is intentionally unsupported in v1 (distinct from Windows
/// on-demand inactive state or transient Windows SCM API errors).
pub const UNIX_SERVICES_UNAVAILABLE_REASON: &str =
    "OS service manager telemetry is unavailable on Linux and macOS in v1";

/// Canonical `DataState::Unavailable` reason emitted by Unix collectors where bespoke GPU
/// telemetry is intentionally unsupported in v1 (distinct from transient Windows DXGI errors).
pub const UNIX_GPUS_UNAVAILABLE_REASON: &str =
    "GPU telemetry is unavailable on Linux and macOS in v1";

/// Explicit availability and freshness state for any optional or async subsystem.
#[derive(Debug, Clone, PartialEq, Eq, Default, Serialize, Deserialize)]
#[serde(tag = "state", content = "data", rename_all = "snake_case")]
pub enum DataState<T> {
    /// Waiting for an initial pair of samples to compute deltas or rates.
    #[default]
    WarmingUp,
    /// Fresh telemetry sample within expected cadence.
    Available(T),
    /// Last known sample when a slow worker timed out or paused.
    Stale { value: T, age_ms: u64 },
    /// Caller lacks sufficient Windows privileges (e.g., PPL or non-elevated SCM).
    Denied,
    /// Hardware, sensor, or provider is absent or unsupported on this machine.
    Unavailable(String),
}

/// Identifies a logical CPU across Windows processor groups (>64 logical processors).
#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
pub struct LogicalCpuId {
    pub group: u16,
    pub number: u8,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum CoreKind {
    Uniform,
    Performance,
    Efficiency,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct CoreSample {
    pub id: LogicalCpuId,
    pub busy_pct: f32,
    pub kind: CoreKind,
    pub temp_celsius: Option<f32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct CpuSnapshot {
    pub model_name: String,
    pub total_busy_pct: f32,
    pub utility_pct: Option<f32>,
    pub freq_mhz: Option<u32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub freq_range_mhz: Option<(u32, u32)>,
    pub package_temp_celsius: Option<f32>,
    pub package_watts: Option<f32>,
    /// Emulated 1/5/15m Ready/Running thread EWMA (displayed as `RunQ`).
    pub run_queue_ewma: [f32; 3],
    pub uptime_secs: u64,
    pub cores: Vec<CoreSample>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct MemSnapshot {
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub available_bytes: u64,
    pub cached_bytes: u64,
    pub free_bytes: u64,
    pub commit_used_bytes: u64,
    pub commit_limit_bytes: u64,
    pub pagefile_used_bytes: u64,
    pub pagefile_total_bytes: u64,
    pub compressed_bytes: Option<u64>,
}

/// Capacity and optional live throughput metrics for one local fixed Windows volume (`DRIVE_FIXED`).
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct DiskSnapshot {
    pub mount: String,
    pub label: String,
    pub fs_type: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub physical_drive: Option<u32>,
    pub total_bytes: u64,
    pub used_bytes: u64,
    pub free_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub read_bytes_per_sec: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub write_bytes_per_sec: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub busy_pct: Option<f32>,
}

/// Live 64-bit IP Helper telemetry for one hardware Windows network interface keyed by `NET_LUID`.
#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize, Default)]
pub struct NetInterfaceSnapshot {
    pub luid: u64,
    pub name: String,
    pub description: String,
    pub is_up: bool,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ipv4: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub ipv6: Option<String>,
    pub rx_bytes_per_sec: u64,
    pub tx_bytes_per_sec: u64,
    pub rx_total_bytes: u64,
    pub tx_total_bytes: u64,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub link_speed_bps: Option<u64>,
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, PartialOrd, Ord, Serialize, Deserialize)]
pub struct ProcessIdentity {
    pub pid: u32,
    /// 100-nanosecond intervals since 1601-01-01 UTC (`FILETIME`), preventing PID reuse bugs.
    pub create_time_100ns: u64,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct ProcessEntry {
    pub identity: ProcessIdentity,
    pub parent_pid: u32,
    pub name: String,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub image_path: Option<String>,
    pub command_line: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub command_line_denied: bool,
    pub user: Option<String>,
    #[serde(default, skip_serializing_if = "is_false")]
    pub user_denied: bool,
    pub threads: u32,
    pub cpu_pct: f32,
    pub working_set_private_bytes: u64,
    pub io_read_bytes: u64,
    pub io_write_bytes: u64,
    pub is_protected: bool,
}

#[allow(clippy::trivially_copy_pass_by_ref)]
fn is_false(value: &bool) -> bool {
    !*value
}

impl ProcessEntry {
    /// Explicit availability state for the process command line (`DataState::Denied` on PPL).
    pub fn command_line_state(&self) -> DataState<&str> {
        if let Some(ref cmd) = self.command_line
            && !cmd.is_empty()
        {
            return DataState::Available(cmd.as_str());
        }
        if self.command_line_denied || self.is_protected {
            DataState::Denied
        } else {
            DataState::Unavailable("no command line".to_owned())
        }
    }

    /// Explicit availability state for the process owner user (`DataState::Denied` on PPL).
    pub fn user_state(&self) -> DataState<&str> {
        if let Some(ref user) = self.user
            && !user.is_empty()
        {
            return DataState::Available(user.as_str());
        }
        if self.user_denied || self.is_protected {
            DataState::Denied
        } else {
            DataState::Unavailable("unknown user".to_owned())
        }
    }

    /// Explicit availability state for the full image path (`SystemProcessIdInformation`, class 88).
    pub fn image_path_state(&self) -> DataState<&str> {
        if let Some(ref path) = self.image_path
            && !path.is_empty()
        {
            return DataState::Available(path.as_str());
        }
        if self.is_protected {
            DataState::Denied
        } else {
            DataState::Unavailable("image path unavailable".to_owned())
        }
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
pub struct ServiceEntry {
    pub name: String,
    pub display_name: String,
    pub state: String,
    pub start_type: String,
    pub pid: Option<u32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct GpuSnapshot {
    pub index: u8,
    pub name: String,
    pub vendor: String,
    pub pci_bdf: Option<String>,
    pub utilization_pct: Option<f32>,
    pub vram_used_bytes: Option<u64>,
    pub vram_total_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared_vram_used_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub shared_vram_total_bytes: Option<u64>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub luid: Option<u64>,
    pub core_clock_mhz: Option<u32>,
    pub mem_clock_mhz: Option<u32>,
    pub temp_celsius: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub temp_max_celsius: Option<f32>,
    pub power_watts: Option<f32>,
    pub power_limit_watts: Option<f32>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub pstate: Option<String>,
    pub pcie_tx_kbs: Option<u64>,
    pub pcie_rx_kbs: Option<u64>,
    pub encoder_pct: Option<f32>,
    pub decoder_pct: Option<f32>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
pub struct BatterySnapshot {
    pub charge_pct: u8,
    pub status: String,
    pub watts: Option<f32>,
    pub remaining_secs: Option<u64>,
}

/// Complete immutable telemetry snapshot published per collection tick.
#[derive(Debug, Clone, PartialEq, Serialize, Deserialize, Default)]
pub struct Snapshot {
    pub timestamp_ms: u64,
    pub hostname: String,
    pub username: String,
    /// Total physical RAM in bytes when known independently of full memory counter collection.
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub total_phys_mem_bytes: Option<u64>,
    pub cpu: DataState<CpuSnapshot>,
    pub mem: DataState<MemSnapshot>,
    #[serde(default)]
    pub disks: DataState<Vec<DiskSnapshot>>,
    #[serde(default)]
    pub net: DataState<Vec<NetInterfaceSnapshot>>,
    pub processes: DataState<Vec<ProcessEntry>>,
    pub services: DataState<Vec<ServiceEntry>>,
    pub gpus: Vec<DataState<GpuSnapshot>>,
    pub battery: DataState<BatterySnapshot>,
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn snapshot_roundtrips_jsonl() {
        let snap = Snapshot {
            timestamp_ms: 1_700_000_000_000,
            hostname: "HOME".to_owned(),
            username: "franz".to_owned(),
            cpu: DataState::Available(CpuSnapshot {
                model_name: "AMD Ryzen 9".to_owned(),
                total_busy_pct: 42.5,
                uptime_secs: 3600,
                ..CpuSnapshot::default()
            }),
            ..Snapshot::default()
        };

        let line = serde_json::to_string(&snap).expect("serialize snapshot");
        assert!(!line.contains('\n'));
        let decoded: Snapshot = serde_json::from_str(&line).expect("deserialize snapshot");
        assert_eq!(snap, decoded);
    }
}
