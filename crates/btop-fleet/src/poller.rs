//! Independent per-node synchronous Fleet poller and one-shot headless snapshot collector.
//!
//! Each configured `Node` runs on its own dedicated synchronous polling thread so a slow,
//! unreachable, or sleeping machine never delays updates from healthy nodes.

use std::collections::VecDeque;
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
use std::sync::{Arc, Condvar, Mutex};
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant, SystemTime, UNIX_EPOCH};

use btop_model::{
    DEFAULT_AGENT_INTERVAL_SECS, DEFAULT_AGENT_RETENTION_MINS, DataState, FleetNodeSnapshot,
    FleetSamplesResponse, FleetViewNode, FleetViewSnapshot, INCOMPATIBLE_AGENT_REASON, NodeSample,
    NodeStatus, classify_node_status,
};

use crate::client::{
    DEFAULT_POLL_TIMEOUT, MAX_AGENT_META_STRING_BYTES, PollError, cap_node_sample_strings,
    cap_string_in_place, poll_agent_samples, poll_agent_samples_cancellable,
};

/// Default client-side in-memory history retention window (`10 minutes`).
pub const DEFAULT_CLIENT_RETENTION_MS: u64 = DEFAULT_AGENT_RETENTION_MINS * 60 * 1000;

/// Default hard cap on retained samples per node in Fleet View.
pub const DEFAULT_MAX_SAMPLES_PER_NODE: usize = 600;

/// One configured Tailscale Fleet Agent target for polling.
#[derive(Debug, Clone, PartialEq, Eq)]
pub struct FleetNodeConfig {
    pub name: String,
    pub host: String,
    pub port: u16,
}

/// Configuration for the background multi-node [`FleetPoller`].
#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct FleetPollerConfig {
    pub poll_interval: Duration,
    pub request_timeout: Duration,
    pub retention_ms: u64,
    pub max_samples_per_node: usize,
}

impl Default for FleetPollerConfig {
    fn default() -> Self {
        Self {
            poll_interval: Duration::from_secs(DEFAULT_AGENT_INTERVAL_SECS),
            request_timeout: DEFAULT_POLL_TIMEOUT,
            retention_ms: DEFAULT_CLIENT_RETENTION_MS,
            max_samples_per_node: DEFAULT_MAX_SAMPLES_PER_NODE,
        }
    }
}

/// Pure per-node state machine tracking Agent `Cursor`, retained 10-minute `Ring` history,
/// compatibility state, and `Online`/`Stale`/`Offline` classification.
#[derive(Debug, Clone)]
pub struct NodeTracker {
    target: FleetNodeConfig,
    retention_ms: u64,
    max_samples: usize,
    cursor_ms: u64,
    agent_now_ms: Option<u64>,
    last_sync_instant: Option<Instant>,
    last_seen_ms: Option<u64>,
    compatibility: DataState<u32>,
    schema_version: Option<u32>,
    agent_version: Option<String>,
    os: Option<String>,
    arch: Option<String>,
    interval_ms: Option<u64>,
    reachable: bool,
    timed_out: bool,
    last_error: Option<String>,
    history: VecDeque<NodeSample>,
}

impl NodeTracker {
    pub fn new(target: FleetNodeConfig, retention_ms: u64, max_samples: usize) -> Self {
        Self {
            target,
            retention_ms: retention_ms.max(1_000),
            max_samples: max_samples.max(1),
            cursor_ms: 0,
            agent_now_ms: None,
            last_sync_instant: None,
            last_seen_ms: None,
            compatibility: DataState::WarmingUp,
            schema_version: None,
            agent_version: None,
            os: None,
            arch: None,
            interval_ms: None,
            reachable: false,
            timed_out: false,
            last_error: None,
            history: VecDeque::new(),
        }
    }

    /// Returns the Agent-clock `since_ms` cursor to pass on the next incremental poll.
    pub const fn cursor_ms(&self) -> u64 {
        self.cursor_ms
    }

    /// Computes the effective sleep interval before the next poll, adapting down to the remote
    /// Agent's advertised `interval_ms` so fast Agents (for example `--interval 1`, whose stale
    /// threshold is 3s) are polled frequently enough to stay `Online`.
    pub fn effective_poll_interval(&self, default_interval: Duration) -> Duration {
        let floor = Duration::from_millis(250);
        let base = default_interval.max(floor);
        self.interval_ms
            .map_or(base, |ms| Duration::from_millis(ms).min(base).max(floor))
    }

    /// Applies one decoded HTTP 200 [`FleetSamplesResponse`] from the remote Agent.
    pub fn apply_response(
        &mut self,
        mut resp: FleetSamplesResponse,
        now_instant: Instant,
        local_wall_ms: u64,
    ) {
        cap_string_in_place(&mut resp.agent_version, MAX_AGENT_META_STRING_BYTES);
        cap_string_in_place(&mut resp.os, MAX_AGENT_META_STRING_BYTES);
        cap_string_in_place(&mut resp.arch, MAX_AGENT_META_STRING_BYTES);
        self.schema_version = Some(resp.schema_version);
        if !resp.agent_version.is_empty() {
            self.agent_version = Some(resp.agent_version.clone());
        }
        if !resp.os.is_empty() {
            self.os = Some(resp.os.clone());
        }
        if !resp.arch.is_empty() {
            self.arch = Some(resp.arch.clone());
        }
        if resp.interval_ms > 0 {
            self.interval_ms = Some(resp.interval_ms);
        }

        if !resp.is_schema_compatible() {
            self.compatibility = DataState::Unavailable(INCOMPATIBLE_AGENT_REASON.to_owned());
            self.reachable = true;
            self.timed_out = false;
            self.last_seen_ms = Some(local_wall_ms);
            self.last_error = Some(INCOMPATIBLE_AGENT_REASON.to_owned());
            self.cursor_ms = 0;
            self.agent_now_ms = None;
            self.last_sync_instant = Some(now_instant);
            self.history.clear();
            return;
        }

        self.compatibility = DataState::Available(resp.schema_version);
        self.reachable = true;
        self.timed_out = false;
        self.last_error = None;
        self.last_seen_ms = Some(local_wall_ms);
        self.agent_now_ms = Some(resp.now_ms);
        self.last_sync_instant = Some(now_instant);

        // If the remote Agent restarted or its clock jumped backward below our cursor, reset local
        // history and cursor so the next poll (or this payload) resyncs cleanly.
        if self.cursor_ms > 0 && resp.now_ms < self.cursor_ms {
            self.cursor_ms = 0;
            self.history.clear();
        }

        for mut sample in resp.samples {
            if sample.timestamp_ms <= self.cursor_ms {
                continue;
            }
            cap_node_sample_strings(&mut sample);
            self.cursor_ms = sample.timestamp_ms;
            self.history.push_back(sample);
        }

        self.prune_history();
    }

    /// Applies one failed or timed-out poll attempt, preserving retained samples and `last_seen_ms`.
    pub fn apply_error(&mut self, err: &PollError) {
        self.timed_out = err.is_timeout();
        self.reachable = false;
        self.last_error = Some(err.to_string());
    }

    fn prune_history(&mut self) {
        while self.history.len() > self.max_samples {
            self.history.pop_front();
        }
        if let Some(newest_ts) = self.history.back().map(|s| s.timestamp_ms) {
            let cutoff = newest_ts.saturating_sub(self.retention_ms);
            while self
                .history
                .front()
                .is_some_and(|s| s.timestamp_ms < cutoff)
            {
                self.history.pop_front();
            }
        }
    }

    /// Projects current node state into an immutable [`FleetViewNode`] at `now_instant`.
    pub fn snapshot(&self, now_instant: Instant) -> FleetViewNode {
        let latest = self.history.back().cloned();
        let sample_age_ms = latest.as_ref().map(|sample| {
            let agent_age = self
                .agent_now_ms
                .map_or(0, |agent_now| agent_now.saturating_sub(sample.timestamp_ms));
            let local_elapsed = self.last_sync_instant.map_or(0, |synced| {
                u64::try_from(now_instant.saturating_duration_since(synced).as_millis())
                    .unwrap_or(u64::MAX)
            });
            agent_age.saturating_add(local_elapsed)
        });

        let effective_interval_ms = self
            .interval_ms
            .unwrap_or(DEFAULT_AGENT_INTERVAL_SECS * 1000)
            .max(1);

        let status = if matches!(self.compatibility, DataState::Unavailable(_)) {
            NodeStatus::Offline
        } else {
            classify_node_status(
                sample_age_ms,
                effective_interval_ms,
                self.reachable,
                self.timed_out,
            )
        };

        FleetViewNode {
            info: FleetNodeSnapshot {
                name: self.target.name.clone(),
                host: self.target.host.clone(),
                port: self.target.port,
                status,
                compatibility: self.compatibility.clone(),
                schema_version: self.schema_version,
                agent_version: self.agent_version.clone(),
                os: self.os.clone(),
                arch: self.arch.clone(),
                interval_ms: self.interval_ms,
                sample_age_ms,
                last_seen_ms: self.last_seen_ms,
                last_error: self.last_error.clone(),
                sample_count: self.history.len(),
                latest,
            },
            history: self.history.iter().cloned().collect(),
        }
    }
}

/// Multi-node synchronous background poller powering interactive `Fleet View`.
///
/// Spawns one dedicated OS thread per configured node so a slow or sleeping node never stalls
/// healthy peers. Cleanly joins all worker threads on [`Self::stop`] or [`Drop`].
#[derive(Debug)]
pub struct FleetPoller {
    trackers: Vec<Arc<Mutex<NodeTracker>>>,
    generation: Arc<AtomicU64>,
    stop_flag: Arc<AtomicBool>,
    wake: Arc<(Mutex<bool>, Condvar)>,
    workers: Vec<JoinHandle<()>>,
}

impl FleetPoller {
    /// Starts independent synchronous polling threads for every target in `nodes`.
    pub fn start(nodes: Vec<FleetNodeConfig>, config: FleetPollerConfig) -> Self {
        let generation = Arc::new(AtomicU64::new(0));
        let stop_flag = Arc::new(AtomicBool::new(false));
        let wake = Arc::new((Mutex::new(false), Condvar::new()));
        let mut trackers = Vec::with_capacity(nodes.len());
        let mut workers = Vec::with_capacity(nodes.len());

        for (idx, target) in nodes.into_iter().enumerate() {
            let host = target.host.clone();
            let port = target.port;
            let tracker = Arc::new(Mutex::new(NodeTracker::new(
                target,
                config.retention_ms,
                config.max_samples_per_node,
            )));
            trackers.push(Arc::clone(&tracker));

            let worker_tracker = Arc::clone(&tracker);
            let worker_gen = Arc::clone(&generation);
            let worker_stop = Arc::clone(&stop_flag);
            let worker_wake = Arc::clone(&wake);
            let poll_interval = config.poll_interval.max(Duration::from_millis(250));
            let request_timeout = config.request_timeout;

            let handle = thread::Builder::new()
                .name(format!("btop-fleet-poll-{idx}"))
                .spawn(move || {
                    run_node_poll_loop(
                        &host,
                        port,
                        poll_interval,
                        request_timeout,
                        &worker_tracker,
                        &worker_gen,
                        &worker_stop,
                        &worker_wake,
                    );
                });

            if let Ok(h) = handle {
                workers.push(h);
            }
        }

        Self {
            trackers,
            generation,
            stop_flag,
            wake,
            workers,
        }
    }

    /// Monotonically incremented each time any node thread completes a poll attempt.
    pub fn generation(&self) -> u64 {
        self.generation.load(Ordering::Acquire)
    }

    /// Captures an immutable [`FleetViewSnapshot`] across all configured nodes in deterministic order.
    pub fn snapshot(&self) -> FleetViewSnapshot {
        let now_instant = Instant::now();
        let captured_at_ms = unix_wall_ms();
        let nodes = self
            .trackers
            .iter()
            .filter_map(|t| t.lock().ok().map(|guard| guard.snapshot(now_instant)))
            .collect();
        FleetViewSnapshot {
            captured_at_ms,
            nodes,
        }
    }

    /// Signals all per-node polling threads to stop without blocking on joins.
    pub fn signal_stop(&self) {
        self.stop_flag.store(true, Ordering::Release);
        if let Ok(mut stopped) = self.wake.0.lock() {
            *stopped = true;
            self.wake.1.notify_all();
        }
    }

    /// Signals all per-node polling threads to stop and waits for them to exit cleanly.
    pub fn stop(mut self) {
        self.shutdown_inner();
    }

    /// Signals all per-node polling threads to stop immediately and joins them on a short-lived
    /// background reaper thread so returning to the local TUI (`Tab`) never pauses on an in-flight
    /// TCP connect handshake.
    pub fn stop_in_background(mut self) {
        self.signal_stop();
        let handles = std::mem::take(&mut self.workers);
        if handles.is_empty() {
            return;
        }
        let _ = thread::Builder::new()
            .name("btop-fleet-reaper".to_owned())
            .spawn(move || {
                for handle in handles {
                    let _ = handle.join();
                }
            });
    }

    fn shutdown_inner(&mut self) {
        self.signal_stop();
        for handle in self.workers.drain(..) {
            let _ = handle.join();
        }
    }
}

impl Drop for FleetPoller {
    fn drop(&mut self) {
        self.shutdown_inner();
    }
}

#[allow(clippy::too_many_arguments)]
fn run_node_poll_loop(
    host: &str,
    port: u16,
    poll_interval: Duration,
    request_timeout: Duration,
    tracker: &Mutex<NodeTracker>,
    generation: &AtomicU64,
    stop_flag: &AtomicBool,
    wake: &(Mutex<bool>, Condvar),
) {
    while !stop_flag.load(Ordering::Acquire) {
        let since_ms = tracker.lock().map_or(0, |guard| guard.cursor_ms());

        let result =
            poll_agent_samples_cancellable(host, port, since_ms, request_timeout, Some(stop_flag));
        if matches!(result, Err(PollError::Cancelled)) || stop_flag.load(Ordering::Acquire) {
            break;
        }
        let now_instant = Instant::now();
        let wall_ms = unix_wall_ms();

        let sleep_interval = if let Ok(mut guard) = tracker.lock() {
            match result {
                Ok(resp) => guard.apply_response(resp, now_instant, wall_ms),
                Err(err) => guard.apply_error(&err),
            }
            guard.effective_poll_interval(poll_interval)
        } else {
            poll_interval
        };
        generation.fetch_add(1, Ordering::AcqRel);

        if stop_flag.load(Ordering::Acquire) {
            break;
        }
        if let Ok(guard) = wake.0.lock()
            && !*guard
        {
            let _ = wake.1.wait_timeout(guard, sleep_interval);
        }
    }
}

/// Polls every node in `nodes` once concurrently (one scoped thread per node) with bounded
/// `timeout` and returns their [`FleetNodeSnapshot`]s in the original configured order.
pub fn poll_fleet_once(nodes: &[FleetNodeConfig], timeout: Duration) -> Vec<FleetNodeSnapshot> {
    if nodes.is_empty() {
        return Vec::new();
    }

    let slots: Vec<Mutex<Option<FleetNodeSnapshot>>> =
        (0..nodes.len()).map(|_| Mutex::new(None)).collect();

    thread::scope(|scope| {
        for (idx, target) in nodes.iter().enumerate() {
            let slot = &slots[idx];
            scope.spawn(move || {
                let mut tracker = NodeTracker::new(
                    target.clone(),
                    DEFAULT_CLIENT_RETENTION_MS,
                    DEFAULT_MAX_SAMPLES_PER_NODE,
                );
                let result = poll_agent_samples(&target.host, target.port, 0, timeout);
                let now_instant = Instant::now();
                let wall_ms = unix_wall_ms();
                match result {
                    Ok(resp) => tracker.apply_response(resp, now_instant, wall_ms),
                    Err(err) => tracker.apply_error(&err),
                }
                let snap = tracker.snapshot(now_instant).info;
                if let Ok(mut guard) = slot.lock() {
                    *guard = Some(snap);
                }
            });
        }
    });

    slots
        .into_iter()
        .zip(nodes.iter())
        .map(|(slot, target)| {
            slot.into_inner().ok().flatten().unwrap_or_else(|| {
                NodeTracker::new(
                    target.clone(),
                    DEFAULT_CLIENT_RETENTION_MS,
                    DEFAULT_MAX_SAMPLES_PER_NODE,
                )
                .snapshot(Instant::now())
                .info
            })
        })
        .collect()
}

fn unix_wall_ms() -> u64 {
    SystemTime::now()
        .duration_since(UNIX_EPOCH)
        .map_or(0, |d| u64::try_from(d.as_millis()).unwrap_or(u64::MAX))
}

#[cfg(test)]
mod tests {
    use std::io::{Read, Write};
    use std::net::{IpAddr, Ipv4Addr, SocketAddr, TcpListener};

    use btop_model::{DiskIoRate, FLEET_SCHEMA_VERSION, NetIoRate};

    use super::*;
    use crate::ring::RingConfig;
    use crate::server::{AgentMetadata, AgentServer, ServerConfig, SharedRing};

    fn make_sample(ts: u64, cpu: f32) -> NodeSample {
        NodeSample {
            timestamp_ms: ts,
            cpu_busy_pct: DataState::Available(cpu),
            mem_used_bytes: 8 * 1024 * 1024 * 1024,
            mem_total_bytes: 32 * 1024 * 1024 * 1024,
            disk_max_used_pct: DataState::Available(55.0),
            disk_io: DataState::Available(DiskIoRate {
                read_bytes_per_sec: 1024,
                write_bytes_per_sec: 2048,
            }),
            net_io: DataState::Available(NetIoRate {
                rx_bytes_per_sec: 4096,
                tx_bytes_per_sec: 1024,
            }),
            uptime_secs: 7200,
        }
    }

    #[test]
    fn tracker_advances_cursor_handles_stale_offline_reset_and_incompatible_agent() {
        let mut tracker = NodeTracker::new(
            FleetNodeConfig {
                name: "mini".to_owned(),
                host: "127.0.0.1".to_owned(),
                port: 9127,
            },
            60_000,
            60,
        );
        let t0 = Instant::now();

        tracker.apply_response(
            FleetSamplesResponse {
                schema_version: FLEET_SCHEMA_VERSION,
                agent_version: "0.3.0".to_owned(),
                os: "linux".to_owned(),
                arch: "x86_64".to_owned(),
                interval_ms: 5_000,
                now_ms: 105_000,
                samples: vec![make_sample(100_000, 20.0), make_sample(105_000, 30.0)],
            },
            t0,
            1_700_000_000_000,
        );
        assert_eq!(tracker.cursor_ms(), 105_000);
        let s1 = tracker.snapshot(t0);
        assert_eq!(s1.info.status, NodeStatus::Online);
        assert_eq!(s1.history.len(), 2);
        assert_eq!(s1.info.compatibility, DataState::Available(1));

        // Incremental poll with duplicate timestamp + one new sample.
        tracker.apply_response(
            FleetSamplesResponse {
                schema_version: FLEET_SCHEMA_VERSION,
                agent_version: "0.3.0".to_owned(),
                os: "linux".to_owned(),
                arch: "x86_64".to_owned(),
                interval_ms: 5_000,
                now_ms: 110_000,
                samples: vec![make_sample(105_000, 30.0), make_sample(110_000, 45.0)],
            },
            t0,
            1_700_000_005_000,
        );
        assert_eq!(tracker.cursor_ms(), 110_000);
        assert_eq!(tracker.snapshot(t0).history.len(), 3);

        // Timeout retains history and transitions to Stale.
        tracker.apply_error(&PollError::Timeout("read timeout".to_owned()));
        let s_stale = tracker.snapshot(t0);
        assert_eq!(s_stale.info.status, NodeStatus::Stale);
        assert_eq!(s_stale.history.len(), 3);
        assert_eq!(s_stale.info.last_seen_ms, Some(1_700_000_005_000));

        // Connection refusal transitions to Offline while keeping last_seen_ms.
        tracker.apply_error(&PollError::ConnectFailed("connection refused".to_owned()));
        let s_offline = tracker.snapshot(t0);
        assert_eq!(s_offline.info.status, NodeStatus::Offline);
        assert_eq!(s_offline.info.last_seen_ms, Some(1_700_000_005_000));

        // Agent restart (now_ms < cursor) resets cursor & history cleanly.
        tracker.apply_response(
            FleetSamplesResponse {
                schema_version: FLEET_SCHEMA_VERSION,
                agent_version: "0.3.0".to_owned(),
                os: "linux".to_owned(),
                arch: "x86_64".to_owned(),
                interval_ms: 5_000,
                now_ms: 15_000,
                samples: vec![make_sample(15_000, 10.0)],
            },
            t0,
            1_700_000_010_000,
        );
        assert_eq!(tracker.cursor_ms(), 15_000);
        assert_eq!(tracker.snapshot(t0).history.len(), 1);
        assert_eq!(tracker.snapshot(t0).info.status, NodeStatus::Online);

        // Incompatible major schema_version surfaces DataState::Unavailable("incompatible agent").
        tracker.apply_response(
            FleetSamplesResponse {
                schema_version: 2,
                agent_version: "2.0.0".to_owned(),
                os: "linux".to_owned(),
                arch: "x86_64".to_owned(),
                interval_ms: 5_000,
                now_ms: 20_000,
                samples: vec![make_sample(20_000, 99.0)],
            },
            t0,
            1_700_000_015_000,
        );
        let s_incompat = tracker.snapshot(t0);
        assert_eq!(
            s_incompat.info.compatibility,
            DataState::Unavailable(INCOMPATIBLE_AGENT_REASON.to_owned())
        );
        assert_eq!(s_incompat.info.status, NodeStatus::Offline);
        assert_eq!(s_incompat.history.len(), 0);
    }

    #[test]
    fn effective_poll_interval_adapts_down_for_one_second_agents() {
        let t0 = Instant::now();
        let mut fast_tracker = NodeTracker::new(
            FleetNodeConfig {
                name: "fast".to_owned(),
                host: "127.0.0.1".to_owned(),
                port: 9127,
            },
            60_000,
            60,
        );
        assert_eq!(
            fast_tracker.effective_poll_interval(Duration::from_secs(5)),
            Duration::from_secs(5)
        );
        fast_tracker.apply_response(
            FleetSamplesResponse {
                schema_version: FLEET_SCHEMA_VERSION,
                agent_version: "0.3.0".to_owned(),
                os: "linux".to_owned(),
                arch: "x86_64".to_owned(),
                interval_ms: 1_000,
                now_ms: 5_000,
                samples: vec![make_sample(5_000, 12.0)],
            },
            t0,
            1_700_000_020_000,
        );
        assert_eq!(
            fast_tracker.effective_poll_interval(Duration::from_secs(5)),
            Duration::from_secs(1)
        );
    }

    #[test]
    fn poll_fleet_once_isolates_slow_and_offline_nodes_from_healthy_and_incompatible_peers() {
        // 1. Live compatible loopback AgentServer.
        let ring = SharedRing::new(
            RingConfig::new(5, 10).expect("ring cfg"),
            AgentMetadata {
                agent_version: "0.3.0".to_owned(),
                os: "linux".to_owned(),
                arch: "x86_64".to_owned(),
            },
        );
        let ts1 = ring.next_sample_timestamp_ms();
        ring.push_sample(make_sample(ts1, 31.5), Some(5_000));
        let ts2 = ring.next_sample_timestamp_ms();
        ring.push_sample(make_sample(ts2, 42.0), Some(5_000));
        let stop_flag = Arc::new(AtomicBool::new(false));
        let server = AgentServer::start(
            SocketAddr::new(IpAddr::V4(Ipv4Addr::LOCALHOST), 0),
            &ring,
            Arc::clone(&stop_flag),
            ServerConfig::default(),
        )
        .expect("bind loopback agent");
        let healthy_port = server.local_addr().port();

        // 2. Incompatible schema_version=2 server with additive unknown fields.
        let incompat_listener = TcpListener::bind("127.0.0.1:0").expect("bind incompat");
        let incompat_port = incompat_listener.local_addr().expect("addr").port();
        let incompat_handle = thread::spawn(move || {
            if let Ok((mut stream, _)) = incompat_listener.accept() {
                let mut req = [0u8; 512];
                let _ = stream.read(&mut req);
                let body = r#"{"schema_version":2,"agent_version":"2.0.0","os":"macos","arch":"aarch64","interval_ms":5000,"now_ms":10000,"extra_field":true,"samples":[{"cpu_busy_pct":"incompatible-type"}]}"#;
                let resp = format!(
                    "HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: {}\r\nConnection: close\r\n\r\n{}",
                    body.len(),
                    body
                );
                let _ = stream.write_all(resp.as_bytes());
            }
        });

        // 3. Stalling server that accepts and never responds (triggers timeout).
        let stall_listener = TcpListener::bind("127.0.0.1:0").expect("bind stall");
        let stall_port = stall_listener.local_addr().expect("addr").port();
        let stall_handle = thread::spawn(move || {
            if let Ok((_stream, _)) = stall_listener.accept() {
                thread::sleep(Duration::from_millis(600));
            }
        });

        // 4. Closed port for immediate Offline refusal.
        let closed_port = {
            let tmp = TcpListener::bind("127.0.0.1:0").expect("bind temp");
            tmp.local_addr().expect("addr").port()
        };

        let targets = vec![
            FleetNodeConfig {
                name: "healthy".to_owned(),
                host: "127.0.0.1".to_owned(),
                port: healthy_port,
            },
            FleetNodeConfig {
                name: "incompat".to_owned(),
                host: "127.0.0.1".to_owned(),
                port: incompat_port,
            },
            FleetNodeConfig {
                name: "stalled".to_owned(),
                host: "127.0.0.1".to_owned(),
                port: stall_port,
            },
            FleetNodeConfig {
                name: "offline".to_owned(),
                host: "127.0.0.1".to_owned(),
                port: closed_port,
            },
        ];

        let snaps = poll_fleet_once(&targets, Duration::from_millis(250));
        assert_eq!(snaps.len(), 4);

        assert_eq!(snaps[0].name, "healthy");
        assert_eq!(snaps[0].status, NodeStatus::Online);
        assert_eq!(snaps[0].sample_count, 2);
        assert_eq!(snaps[0].latest.as_ref().map(|s| s.timestamp_ms), Some(ts2));

        assert_eq!(snaps[1].name, "incompat");
        assert_eq!(
            snaps[1].compatibility,
            DataState::Unavailable(INCOMPATIBLE_AGENT_REASON.to_owned())
        );
        assert_eq!(snaps[1].schema_version, Some(2));

        assert_eq!(snaps[2].name, "stalled");
        assert_eq!(snaps[2].status, NodeStatus::Offline);
        assert!(
            snaps[2]
                .last_error
                .as_deref()
                .unwrap_or("")
                .contains("timed out")
        );

        assert_eq!(snaps[3].name, "offline");
        assert_eq!(snaps[3].status, NodeStatus::Offline);

        stop_flag.store(true, Ordering::Release);
        drop(server);
        let _ = incompat_handle.join();
        let _ = stall_handle.join();
    }
}
