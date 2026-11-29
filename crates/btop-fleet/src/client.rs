//! Synchronous HTTP/1.1 client for polling `GET /v1/samples?since_ms=<cursor>` from
//! Tailscale Fleet Agents using strictly `std::net` with bounded deadlines and response sizes.

use std::collections::HashMap;
use std::fmt;
use std::io::{self, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Condvar, Mutex, OnceLock};
use std::thread;
use std::time::{Duration, Instant};

use btop_model::{
    DataState, FleetSamplesResponse, MAX_AGENT_RETENTION_MINS, MIN_AGENT_INTERVAL_SECS, NodeSample,
    is_compatible_fleet_schema,
};
use serde::de::{self, SeqAccess, Visitor};
use serde::{Deserialize, Deserializer};
use thiserror::Error;

/// Default total deadline for one synchronous Fleet Agent HTTP poll.
pub const DEFAULT_POLL_TIMEOUT: Duration = Duration::from_secs(2);

/// Maximum accepted HTTP response header block size (16 KiB).
pub const MAX_HEADER_BYTES: usize = 16 * 1024;

/// Maximum accepted HTTP response body size (4 MiB).
///
/// Covers the largest supported Agent `Ring` (`1s` interval x `60m` retention = 3,600 samples,
/// roughly 1.4 MiB serialized) with headroom while bounding client memory strictly.
pub const MAX_RESPONSE_BYTES: usize = 4 * 1024 * 1024;

/// Maximum number of [`NodeSample`] items accepted in one response during JSON decoding.
///
/// Matches the maximum supported Agent ring capacity (`60m / 1s = 3,600` samples), preventing a
/// small wire payload full of `{}` defaults from amplifying into huge decoded allocations.
pub const MAX_RESPONSE_SAMPLES: usize = 3_600;

const _: () =
    assert!(MAX_RESPONSE_SAMPLES as u64 == MAX_AGENT_RETENTION_MINS * 60 / MIN_AGENT_INTERVAL_SECS);

/// Maximum UTF-8 byte length retained for Agent metadata strings (`agent_version`, `os`, `arch`).
pub const MAX_AGENT_META_STRING_BYTES: usize = 64;

/// Maximum UTF-8 byte length retained for any remote `DataState::Unavailable` reason string.
pub const MAX_UNAVAILABLE_REASON_BYTES: usize = 128;

const CANCEL_POLL_SLICE: Duration = Duration::from_millis(100);

type DnsResult = Result<Vec<SocketAddr>, String>;

/// Shared single-flight DNS lookup slot keyed by `(host_lowercase, port)` so neither poll retries
/// nor repeated Fleet View toggles ever spawn overlapping resolver threads for the same host.
#[derive(Debug)]
struct InFlightDns {
    state: Mutex<Option<DnsResult>>,
    done: Condvar,
}

impl InFlightDns {
    fn new() -> Self {
        Self {
            state: Mutex::new(None),
            done: Condvar::new(),
        }
    }

    fn complete(&self, result: DnsResult) {
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        *guard = Some(result);
        self.done.notify_all();
    }

    fn wait_until(
        &self,
        host: &str,
        port: u16,
        deadline: Instant,
        stop: Option<&AtomicBool>,
    ) -> Result<Vec<SocketAddr>, PollError> {
        let mut guard = self
            .state
            .lock()
            .unwrap_or_else(std::sync::PoisonError::into_inner);
        loop {
            if let Some(ref res) = *guard {
                return match res {
                    Ok(addrs) if !addrs.is_empty() => Ok(addrs.clone()),
                    Ok(_) => Err(PollError::ResolveFailed(format!(
                        "{host}:{port}: no addresses returned"
                    ))),
                    Err(msg) => Err(PollError::ResolveFailed(msg.clone())),
                };
            }
            if is_cancelled(stop) {
                return Err(PollError::Cancelled);
            }
            let Some(remaining) = remaining_until(deadline) else {
                return Err(PollError::Timeout(format!(
                    "DNS resolution timed out for '{host}:{port}'"
                )));
            };
            let wait = if stop.is_some() {
                remaining.min(CANCEL_POLL_SLICE)
            } else {
                remaining
            };
            let (next_guard, _) = self
                .done
                .wait_timeout(guard, wait)
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            guard = next_guard;
        }
    }
}

type DnsRegistry = Mutex<HashMap<(String, u16), Arc<InFlightDns>>>;

fn dns_registry() -> &'static DnsRegistry {
    static REGISTRY: OnceLock<DnsRegistry> = OnceLock::new();
    REGISTRY.get_or_init(|| Mutex::new(HashMap::new()))
}

/// Errors returned while polling a Fleet Agent over HTTP/1.1.
#[derive(Debug, Error)]
pub enum PollError {
    #[error("failed to resolve host '{0}'")]
    ResolveFailed(String),
    #[error("poll timed out: {0}")]
    Timeout(String),
    #[error("poll cancelled")]
    Cancelled,
    #[error("failed to connect: {0}")]
    ConnectFailed(String),
    #[error("I/O error: {0}")]
    Io(String),
    #[error("unexpected HTTP status {0}")]
    HttpStatus(u16),
    #[error("malformed HTTP response: {0}")]
    MalformedResponse(String),
    #[error("HTTP response exceeded {limit} byte limit")]
    ResponseTooLarge { limit: usize },
    #[error("failed to decode FleetSamplesResponse JSON: {0}")]
    Json(String),
}

impl PollError {
    /// Returns `true` when this error represents a network connect/read/write/DNS timeout.
    pub const fn is_timeout(&self) -> bool {
        matches!(self, Self::Timeout(_))
    }
}

/// Minimal version-only probe decoded before full v1 [`FleetSamplesResponse`] parsing so a newer
/// major `schema_version` with breaking metadata or sample field types still surfaces as an
/// incompatible agent.
#[derive(Debug, Deserialize)]
struct SchemaVersionProbe {
    #[serde(default)]
    schema_version: Option<u32>,
}

/// Wire mirror of [`FleetSamplesResponse`] that bounds the decoded `samples` vector to
/// [`MAX_RESPONSE_SAMPLES`] during streaming deserialization before full allocation occurs.
#[derive(Debug, Default, Deserialize)]
#[serde(default)]
struct BoundedFleetSamplesResponse {
    schema_version: u32,
    agent_version: String,
    os: String,
    arch: String,
    interval_ms: u64,
    now_ms: u64,
    #[serde(deserialize_with = "deserialize_bounded_samples")]
    samples: Vec<NodeSample>,
}

fn deserialize_bounded_samples<'de, D>(deserializer: D) -> Result<Vec<NodeSample>, D::Error>
where
    D: Deserializer<'de>,
{
    struct BoundedSamplesVisitor;

    impl<'de> Visitor<'de> for BoundedSamplesVisitor {
        type Value = Vec<NodeSample>;

        fn expecting(&self, formatter: &mut fmt::Formatter<'_>) -> fmt::Result {
            write!(
                formatter,
                "a sequence of at most {MAX_RESPONSE_SAMPLES} NodeSample objects"
            )
        }

        fn visit_seq<A>(self, mut seq: A) -> Result<Self::Value, A::Error>
        where
            A: SeqAccess<'de>,
        {
            let cap = seq.size_hint().unwrap_or(0).min(MAX_RESPONSE_SAMPLES);
            let mut out = Vec::with_capacity(cap);
            while let Some(sample) = seq.next_element::<NodeSample>()? {
                if out.len() >= MAX_RESPONSE_SAMPLES {
                    return Err(de::Error::custom(format!(
                        "samples array exceeded maximum capacity of {MAX_RESPONSE_SAMPLES} entries"
                    )));
                }
                out.push(sample);
            }
            Ok(out)
        }
    }

    deserializer.deserialize_seq(BoundedSamplesVisitor)
}

/// Polls `http://{host}:{port}/v1/samples?since_ms={since_ms}` synchronously within `timeout`.
pub fn poll_agent_samples(
    host: &str,
    port: u16,
    since_ms: u64,
    timeout: Duration,
) -> Result<FleetSamplesResponse, PollError> {
    poll_agent_samples_cancellable(host, port, since_ms, timeout, None)
}

/// Polls a Fleet Agent within `timeout`, aborting promptly if `stop` becomes `true` and sharing
/// process-wide single-flight DNS lookups per `(host, port)`.
pub(crate) fn poll_agent_samples_cancellable(
    host: &str,
    port: u16,
    since_ms: u64,
    timeout: Duration,
    stop: Option<&AtomicBool>,
) -> Result<FleetSamplesResponse, PollError> {
    let effective_timeout = if timeout.is_zero() {
        Duration::from_millis(1)
    } else {
        timeout
    };
    let deadline = Instant::now() + effective_timeout;

    let addrs = resolve_target_addrs_within_deadline(host, port, deadline, stop)?;
    let mut stream = connect_within_deadline(&addrs, deadline, stop)?;
    let _ = stream.set_nodelay(true);

    let host_header = if host.contains(':') {
        format!("[{host}]:{port}")
    } else {
        format!("{host}:{port}")
    };
    let request = format!(
        "GET /v1/samples?since_ms={since_ms} HTTP/1.1\r\n\
         Host: {host_header}\r\n\
         Connection: close\r\n\
         Accept: application/json\r\n\r\n"
    );

    write_all_within_deadline(&mut stream, request.as_bytes(), deadline, stop)?;
    let raw = read_http_response(
        &mut stream,
        deadline,
        MAX_HEADER_BYTES,
        MAX_RESPONSE_BYTES,
        stop,
    )?;
    let body = parse_http_response_body(&raw, MAX_RESPONSE_BYTES)?;
    decode_fleet_samples_response(&body)
}

/// Decodes and validates a `GET /v1/samples` JSON body.
///
/// Probes `schema_version` first without requiring v1 metadata or sample field types so any future
/// major version still returns an incompatible [`FleetSamplesResponse`] instead of failing with a
/// JSON parse error. For compatible v1 payloads, enforces [`MAX_RESPONSE_SAMPLES`] during
/// streaming deserialization, verifies all floating-point percentages are finite, and caps remote
/// string lengths to bound client memory.
pub fn decode_fleet_samples_response(body: &[u8]) -> Result<FleetSamplesResponse, PollError> {
    if let Ok(probe) = serde_json::from_slice::<SchemaVersionProbe>(body)
        && let Some(ver) = probe.schema_version
        && !is_compatible_fleet_schema(ver)
    {
        let (agent_version, os, arch, interval_ms, now_ms) = extract_best_effort_v2_metadata(body);
        return Ok(FleetSamplesResponse {
            schema_version: ver,
            agent_version,
            os,
            arch,
            interval_ms,
            now_ms,
            samples: Vec::new(),
        });
    }

    let bounded: BoundedFleetSamplesResponse =
        serde_json::from_slice(body).map_err(|err| PollError::Json(err.to_string()))?;
    let mut resp = FleetSamplesResponse {
        schema_version: bounded.schema_version,
        agent_version: bounded.agent_version,
        os: bounded.os,
        arch: bounded.arch,
        interval_ms: bounded.interval_ms,
        now_ms: bounded.now_ms,
        samples: bounded.samples,
    };
    for sample in &resp.samples {
        validate_node_sample_finiteness(sample)?;
    }
    cap_fleet_response_strings(&mut resp);
    Ok(resp)
}

fn extract_best_effort_v2_metadata(body: &[u8]) -> (String, String, String, u64, u64) {
    let Ok(serde_json::Value::Object(map)) = serde_json::from_slice::<serde_json::Value>(body)
    else {
        return (String::new(), String::new(), String::new(), 0, 0);
    };
    let get_str = |key: &str| {
        map.get(key)
            .and_then(serde_json::Value::as_str)
            .map(|s| truncate_utf8_bytes(s, MAX_AGENT_META_STRING_BYTES))
            .unwrap_or_default()
    };
    let get_u64 = |key: &str| {
        map.get(key)
            .and_then(serde_json::Value::as_u64)
            .unwrap_or(0)
    };
    (
        get_str("agent_version"),
        get_str("os"),
        get_str("arch"),
        get_u64("interval_ms"),
        get_u64("now_ms"),
    )
}

/// Bounds all remote string fields inside a [`FleetSamplesResponse`] to prevent memory amplification.
pub(crate) fn cap_fleet_response_strings(resp: &mut FleetSamplesResponse) {
    cap_string_in_place(&mut resp.agent_version, MAX_AGENT_META_STRING_BYTES);
    cap_string_in_place(&mut resp.os, MAX_AGENT_META_STRING_BYTES);
    cap_string_in_place(&mut resp.arch, MAX_AGENT_META_STRING_BYTES);
    for sample in &mut resp.samples {
        cap_node_sample_strings(sample);
    }
}

/// Bounds any remote `DataState::Unavailable` reason strings inside one [`NodeSample`].
pub(crate) fn cap_node_sample_strings(sample: &mut NodeSample) {
    cap_data_state_reason(&mut sample.cpu_busy_pct);
    cap_data_state_reason(&mut sample.disk_max_used_pct);
    cap_data_state_reason(&mut sample.disk_io);
    cap_data_state_reason(&mut sample.net_io);
}

fn cap_data_state_reason<T>(state: &mut DataState<T>) {
    if let DataState::Unavailable(reason) = state {
        cap_string_in_place(reason, MAX_UNAVAILABLE_REASON_BYTES);
    }
}

pub(crate) fn cap_string_in_place(s: &mut String, max_bytes: usize) {
    if s.len() <= max_bytes {
        return;
    }
    let mut end = max_bytes;
    while end > 0 && !s.is_char_boundary(end) {
        end -= 1;
    }
    s.truncate(end);
    s.shrink_to_fit();
}

fn truncate_utf8_bytes(raw: &str, max_bytes: usize) -> String {
    let mut out = raw.to_owned();
    cap_string_in_place(&mut out, max_bytes);
    out
}

fn validate_node_sample_finiteness(sample: &NodeSample) -> Result<(), PollError> {
    if !data_state_f32_is_finite(&sample.cpu_busy_pct) {
        return Err(PollError::Json(
            "non-finite cpu_busy_pct value in NodeSample".to_owned(),
        ));
    }
    if !data_state_f32_is_finite(&sample.disk_max_used_pct) {
        return Err(PollError::Json(
            "non-finite disk_max_used_pct value in NodeSample".to_owned(),
        ));
    }
    Ok(())
}

fn data_state_f32_is_finite(state: &DataState<f32>) -> bool {
    match state {
        DataState::Available(v) | DataState::Stale { value: v, .. } => v.is_finite(),
        DataState::WarmingUp | DataState::Denied | DataState::Unavailable(_) => true,
    }
}

fn is_cancelled(stop: Option<&AtomicBool>) -> bool {
    stop.is_some_and(|flag| flag.load(Ordering::Acquire))
}

fn resolve_target_addrs_within_deadline(
    host: &str,
    port: u16,
    deadline: Instant,
    stop: Option<&AtomicBool>,
) -> Result<Vec<SocketAddr>, PollError> {
    if is_cancelled(stop) {
        return Err(PollError::Cancelled);
    }
    if let Ok(ip) = host.parse::<IpAddr>() {
        return Ok(vec![SocketAddr::new(ip, port)]);
    }

    let key = (host.to_ascii_lowercase(), port);
    let slot = get_or_spawn_in_flight_dns(dns_registry(), key, host, port)?;
    slot.wait_until(host, port, deadline, stop)
}

fn get_or_spawn_in_flight_dns(
    registry: &'static DnsRegistry,
    key: (String, u16),
    host: &str,
    port: u16,
) -> Result<Arc<InFlightDns>, PollError> {
    let mut map = registry
        .lock()
        .unwrap_or_else(std::sync::PoisonError::into_inner);
    if let Some(existing) = map.get(&key) {
        return Ok(Arc::clone(existing));
    }

    let slot = Arc::new(InFlightDns::new());
    let worker_slot = Arc::clone(&slot);
    let host_owned = host.to_owned();
    let remove_key = key.clone();

    let spawn_res = thread::Builder::new()
        .name("btop-fleet-dns".to_owned())
        .spawn(move || {
            let result = (host_owned.as_str(), port)
                .to_socket_addrs()
                .map(Iterator::collect)
                .map_err(|err| format!("{host_owned}:{port}: {err}"));
            {
                let mut reg = registry
                    .lock()
                    .unwrap_or_else(std::sync::PoisonError::into_inner);
                if reg
                    .get(&remove_key)
                    .is_some_and(|entry| Arc::ptr_eq(entry, &worker_slot))
                {
                    reg.remove(&remove_key);
                }
            }
            worker_slot.complete(result);
        });

    if let Err(err) = spawn_res {
        return Err(PollError::ResolveFailed(format!(
            "{host}:{port}: failed to spawn DNS worker: {err}"
        )));
    }
    map.insert(key, Arc::clone(&slot));
    Ok(slot)
}

fn connect_within_deadline(
    addrs: &[SocketAddr],
    deadline: Instant,
    stop: Option<&AtomicBool>,
) -> Result<TcpStream, PollError> {
    let mut last_err: Option<PollError> = None;
    for (idx, addr) in addrs.iter().enumerate() {
        if is_cancelled(stop) {
            return Err(PollError::Cancelled);
        }
        let Some(remaining) = remaining_until(deadline) else {
            return Err(PollError::Timeout("connect deadline exceeded".to_owned()));
        };
        let remaining_addrs = addrs.len().saturating_sub(idx);
        let slice = if remaining_addrs > 1 {
            let per_addr = remaining / u32::try_from(remaining_addrs).unwrap_or(1);
            per_addr.max(Duration::from_millis(200)).min(remaining)
        } else {
            remaining
        };
        match TcpStream::connect_timeout(addr, slice) {
            Ok(stream) => return Ok(stream),
            Err(err) => {
                if is_timeout_io(&err) {
                    last_err = Some(PollError::Timeout(format!("connect to {addr}: {err}")));
                } else {
                    last_err = Some(PollError::ConnectFailed(format!("{addr}: {err}")));
                }
            }
        }
    }
    Err(last_err.unwrap_or_else(|| PollError::ConnectFailed("no target addresses".to_owned())))
}

fn write_all_within_deadline(
    stream: &mut TcpStream,
    mut buf: &[u8],
    deadline: Instant,
    stop: Option<&AtomicBool>,
) -> Result<(), PollError> {
    while !buf.is_empty() {
        if is_cancelled(stop) {
            return Err(PollError::Cancelled);
        }
        let Some(remaining) = remaining_until(deadline) else {
            return Err(PollError::Timeout("write deadline exceeded".to_owned()));
        };
        let wait = if stop.is_some() {
            remaining.min(CANCEL_POLL_SLICE)
        } else {
            remaining
        };
        let _ = stream.set_write_timeout(Some(wait));
        match stream.write(buf) {
            Ok(0) => {
                return Err(PollError::Io(
                    "peer closed connection during request write".to_owned(),
                ));
            }
            Ok(n) => buf = &buf[n..],
            Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
            Err(err) if is_timeout_io(&err) => {
                if is_cancelled(stop) {
                    return Err(PollError::Cancelled);
                }
                if remaining_until(deadline).is_none() {
                    return Err(PollError::Timeout(format!(
                        "request write timed out: {err}"
                    )));
                }
            }
            Err(err) => return Err(PollError::Io(err.to_string())),
        }
    }
    Ok(())
}

fn read_http_response(
    stream: &mut TcpStream,
    deadline: Instant,
    max_header_bytes: usize,
    max_body_bytes: usize,
    stop: Option<&AtomicBool>,
) -> Result<Vec<u8>, PollError> {
    let max_total = max_header_bytes.saturating_add(max_body_bytes);
    let mut buf = Vec::with_capacity(4096);
    let mut header_end: Option<usize> = None;
    let mut expected_total: Option<usize> = None;
    let mut chunk = [0u8; 8192];

    loop {
        if is_cancelled(stop) {
            return Err(PollError::Cancelled);
        }
        if let Some(target_len) = expected_total
            && buf.len() >= target_len
        {
            buf.truncate(target_len);
            break;
        }

        let Some(remaining) = remaining_until(deadline) else {
            return Err(PollError::Timeout(
                "response read deadline exceeded".to_owned(),
            ));
        };
        let wait = if stop.is_some() {
            remaining.min(CANCEL_POLL_SLICE)
        } else {
            remaining
        };
        let _ = stream.set_read_timeout(Some(wait));

        match stream.read(&mut chunk) {
            Ok(0) => break,
            Ok(n) => {
                if buf.len().saturating_add(n) > max_total {
                    return Err(PollError::ResponseTooLarge {
                        limit: max_body_bytes,
                    });
                }
                buf.extend_from_slice(&chunk[..n]);

                if header_end.is_none() {
                    if let Some(pos) = find_header_end(&buf) {
                        if pos > max_header_bytes {
                            return Err(PollError::ResponseTooLarge {
                                limit: max_header_bytes,
                            });
                        }
                        let body_start = pos + 4;
                        header_end = Some(body_start);
                        let meta = inspect_response_headers(&buf[..pos], max_body_bytes)?;
                        if let Some(content_len) = meta.content_length {
                            expected_total = Some(body_start.saturating_add(content_len));
                        }
                    } else if buf.len() > max_header_bytes {
                        return Err(PollError::ResponseTooLarge {
                            limit: max_header_bytes,
                        });
                    }
                }
            }
            Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
            Err(err) if is_timeout_io(&err) => {
                if is_cancelled(stop) {
                    return Err(PollError::Cancelled);
                }
                if remaining_until(deadline).is_none() {
                    return Err(PollError::Timeout(format!(
                        "response read timed out: {err}"
                    )));
                }
            }
            Err(err) => return Err(PollError::Io(err.to_string())),
        }
    }

    Ok(buf)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
struct ResponseHeaders {
    status: u16,
    content_length: Option<usize>,
    chunked: bool,
}

fn inspect_response_headers(
    header_bytes: &[u8],
    max_body_bytes: usize,
) -> Result<ResponseHeaders, PollError> {
    let text = std::str::from_utf8(header_bytes)
        .map_err(|_| PollError::MalformedResponse("non-UTF-8 response headers".to_owned()))?;
    let mut lines = text.split("\r\n");
    let status_line = lines
        .next()
        .ok_or_else(|| PollError::MalformedResponse("missing HTTP status line".to_owned()))?;
    let mut parts = status_line.split_whitespace();
    let version = parts
        .next()
        .ok_or_else(|| PollError::MalformedResponse("missing HTTP version".to_owned()))?;
    if !version.starts_with("HTTP/1.") {
        return Err(PollError::MalformedResponse(format!(
            "unsupported HTTP version '{version}'"
        )));
    }
    let status_str = parts
        .next()
        .ok_or_else(|| PollError::MalformedResponse("missing HTTP status code".to_owned()))?;
    let status: u16 = status_str.parse().map_err(|_| {
        PollError::MalformedResponse(format!("invalid HTTP status code '{status_str}'"))
    })?;

    let mut content_length: Option<usize> = None;
    let mut chunked = false;

    for line in lines {
        let Some((name, raw_val)) = line.split_once(':') else {
            return Err(PollError::MalformedResponse(format!(
                "malformed header line '{line}'"
            )));
        };
        let key = name.trim().to_ascii_lowercase();
        let val = raw_val.trim();
        if key == "content-length" {
            let parsed: usize = val.parse().map_err(|_| {
                PollError::MalformedResponse(format!("invalid Content-Length '{val}'"))
            })?;
            if parsed > max_body_bytes {
                return Err(PollError::ResponseTooLarge {
                    limit: max_body_bytes,
                });
            }
            if let Some(prev) = content_length
                && prev != parsed
            {
                return Err(PollError::MalformedResponse(
                    "conflicting Content-Length headers".to_owned(),
                ));
            }
            content_length = Some(parsed);
        } else if key == "transfer-encoding"
            && val
                .split(',')
                .any(|tok| tok.trim().eq_ignore_ascii_case("chunked"))
        {
            chunked = true;
        }
    }

    if chunked && content_length.is_some() {
        return Err(PollError::MalformedResponse(
            "response specified both Transfer-Encoding: chunked and Content-Length".to_owned(),
        ));
    }

    Ok(ResponseHeaders {
        status,
        content_length,
        chunked,
    })
}

/// Parses a raw HTTP/1.x response buffer and returns the validated HTTP 200 body bytes.
pub fn parse_http_response_body(raw: &[u8], max_body_bytes: usize) -> Result<Vec<u8>, PollError> {
    let header_end = find_header_end(raw).ok_or_else(|| {
        PollError::MalformedResponse("incomplete HTTP response headers".to_owned())
    })?;
    let meta = inspect_response_headers(&raw[..header_end], max_body_bytes)?;
    if meta.status != 200 {
        return Err(PollError::HttpStatus(meta.status));
    }
    let body_slice = &raw[header_end + 4..];

    if meta.chunked {
        decode_chunked_body(body_slice, max_body_bytes)
    } else if let Some(expected_len) = meta.content_length {
        if body_slice.len() < expected_len {
            return Err(PollError::MalformedResponse(format!(
                "truncated HTTP body: expected {expected_len} bytes, got {}",
                body_slice.len()
            )));
        }
        Ok(body_slice[..expected_len].to_vec())
    } else {
        if body_slice.len() > max_body_bytes {
            return Err(PollError::ResponseTooLarge {
                limit: max_body_bytes,
            });
        }
        Ok(body_slice.to_vec())
    }
}

fn decode_chunked_body(mut input: &[u8], max_body_bytes: usize) -> Result<Vec<u8>, PollError> {
    let mut out = Vec::new();
    loop {
        let crlf = find_crlf(input).ok_or_else(|| {
            PollError::MalformedResponse("incomplete chunked size header".to_owned())
        })?;
        let size_line = std::str::from_utf8(&input[..crlf])
            .map_err(|_| PollError::MalformedResponse("non-UTF-8 chunk size".to_owned()))?;
        let size_hex = size_line.split(';').next().unwrap_or("").trim();
        let chunk_len = usize::from_str_radix(size_hex, 16).map_err(|_| {
            PollError::MalformedResponse(format!("invalid chunk size '{size_hex}'"))
        })?;
        input = &input[crlf + 2..];

        if chunk_len == 0 {
            if input.starts_with(b"\r\n") || find_header_end(input).is_some() {
                return Ok(out);
            }
            return Err(PollError::MalformedResponse(
                "missing terminating CRLF after zero chunk".to_owned(),
            ));
        }

        if out.len().saturating_add(chunk_len) > max_body_bytes {
            return Err(PollError::ResponseTooLarge {
                limit: max_body_bytes,
            });
        }
        if input.len() < chunk_len + 2 {
            return Err(PollError::MalformedResponse(
                "truncated chunk payload".to_owned(),
            ));
        }
        out.extend_from_slice(&input[..chunk_len]);
        if &input[chunk_len..chunk_len + 2] != b"\r\n" {
            return Err(PollError::MalformedResponse(
                "missing CRLF after chunk payload".to_owned(),
            ));
        }
        input = &input[chunk_len + 2..];
    }
}

fn find_header_end(buf: &[u8]) -> Option<usize> {
    buf.windows(4).position(|w| w == b"\r\n\r\n")
}

fn find_crlf(buf: &[u8]) -> Option<usize> {
    buf.windows(2).position(|w| w == b"\r\n")
}

fn remaining_until(deadline: Instant) -> Option<Duration> {
    let now = Instant::now();
    if now >= deadline {
        None
    } else {
        Some(deadline.saturating_duration_since(now))
    }
}

fn is_timeout_io(err: &io::Error) -> bool {
    matches!(
        err.kind(),
        io::ErrorKind::TimedOut | io::ErrorKind::WouldBlock
    )
}

#[cfg(test)]
mod tests {
    use btop_model::{DiskIoRate, FLEET_SCHEMA_VERSION, NetIoRate};

    use super::*;

    #[test]
    fn parses_content_length_chunked_and_eof_responses() {
        let cl = b"HTTP/1.1 200 OK\r\nContent-Type: application/json\r\nContent-Length: 13\r\n\r\n{\"ok\":true}!!";
        let body = parse_http_response_body(cl, MAX_RESPONSE_BYTES).expect("content-length");
        assert_eq!(body, b"{\"ok\":true}!!");

        let chunked = b"HTTP/1.1 200 OK\r\nTransfer-Encoding: chunked\r\n\r\n6\r\n{\"ok\":\r\n5\r\ntrue}\r\n0\r\n\r\n";
        let body = parse_http_response_body(chunked, MAX_RESPONSE_BYTES).expect("chunked");
        assert_eq!(body, b"{\"ok\":true}");

        let eof = b"HTTP/1.1 200 OK\r\nConnection: close\r\n\r\n{\"eof\":1}";
        let body = parse_http_response_body(eof, MAX_RESPONSE_BYTES).expect("eof");
        assert_eq!(body, b"{\"eof\":1}");
    }

    #[test]
    fn rejects_non_200_oversized_conflicting_and_truncated_responses() {
        let err = parse_http_response_body(
            b"HTTP/1.1 404 Not Found\r\nContent-Length: 0\r\n\r\n",
            MAX_RESPONSE_BYTES,
        )
        .expect_err("404 must error");
        assert!(matches!(err, PollError::HttpStatus(404)));

        let err = parse_http_response_body(
            b"HTTP/1.1 200 OK\r\nContent-Length: 100\r\n\r\nshort",
            MAX_RESPONSE_BYTES,
        )
        .expect_err("truncated body must error");
        assert!(matches!(err, PollError::MalformedResponse(_)));

        let err = parse_http_response_body(
            b"HTTP/1.1 200 OK\r\nContent-Length: 10\r\nContent-Length: 20\r\n\r\n0123456789",
            MAX_RESPONSE_BYTES,
        )
        .expect_err("conflicting content-length must error");
        assert!(matches!(err, PollError::MalformedResponse(_)));

        let err = parse_http_response_body(
            b"HTTP/1.1 200 OK\r\nContent-Length: 20\r\n\r\n01234567890123456789",
            10,
        )
        .expect_err("oversized body must error");
        assert!(matches!(err, PollError::ResponseTooLarge { limit: 10 }));
    }

    #[test]
    fn rejects_f32_overflowing_percentages_that_would_serialize_as_null() {
        let overflow_cpu = br#"{
            "schema_version": 1,
            "agent_version": "0.3.0",
            "os": "linux",
            "arch": "x86_64",
            "interval_ms": 5000,
            "now_ms": 10000,
            "samples": [{
                "timestamp_ms": 9000,
                "cpu_busy_pct": {"state": "available", "data": 1e40},
                "mem_used_bytes": 100,
                "mem_total_bytes": 200,
                "disk_max_used_pct": {"state": "available", "data": 50.0},
                "disk_io": {"state": "warming_up"},
                "net_io": {"state": "warming_up"},
                "uptime_secs": 10
            }]
        }"#;
        let err = decode_fleet_samples_response(overflow_cpu)
            .expect_err("1e40 overflowing f32 to infinity must be rejected");
        assert!(matches!(err, PollError::Json(_)));

        let overflow_disk = br#"{
            "schema_version": 1,
            "agent_version": "0.3.0",
            "os": "linux",
            "arch": "x86_64",
            "interval_ms": 5000,
            "now_ms": 10000,
            "samples": [{
                "timestamp_ms": 9000,
                "cpu_busy_pct": {"state": "available", "data": 25.0},
                "mem_used_bytes": 100,
                "mem_total_bytes": 200,
                "disk_max_used_pct": {"state": "stale", "data": {"value": 1e40, "age_ms": 100}},
                "disk_io": {"state": "warming_up"},
                "net_io": {"state": "warming_up"},
                "uptime_secs": 10
            }]
        }"#;
        let err = decode_fleet_samples_response(overflow_disk)
            .expect_err("stale 1e40 overflowing f32 to infinity must be rejected");
        assert!(matches!(err, PollError::Json(_)));
    }

    #[test]
    fn incompatible_major_version_with_breaking_metadata_and_sample_shapes_surfaces_mismatch() {
        let breaking_v2 = br#"{
            "schema_version": 2,
            "agent_version": {"major": 2, "minor": 0},
            "os": {"family": "linux"},
            "arch": "aarch64",
            "interval_ms": "5s",
            "now_ms": "2026-11-29T00:00:00Z",
            "samples": [{
                "timestamp_ms": 15000,
                "cpu_busy_pct": "ninety-percent",
                "mem_used_bytes": "not-a-u64"
            }]
        }"#;
        let decoded = decode_fleet_samples_response(breaking_v2)
            .expect("version probe must catch incompatible v2 even if metadata types changed");
        assert_eq!(decoded.schema_version, 2);
        assert!(!decoded.is_schema_compatible());
        assert_eq!(decoded.arch, "aarch64");
        assert_eq!(decoded.samples.len(), 0);
    }

    #[test]
    fn caps_oversized_remote_unavailable_reason_and_metadata_strings() {
        let huge_reason = "x".repeat(65_536);
        let huge_meta = "m".repeat(1_024);
        let payload = serde_json::json!({
            "schema_version": FLEET_SCHEMA_VERSION,
            "agent_version": huge_meta,
            "os": huge_meta,
            "arch": huge_meta,
            "interval_ms": 5000,
            "now_ms": 10000,
            "samples": [{
                "timestamp_ms": 9000,
                "cpu_busy_pct": {"state": "unavailable", "data": huge_reason},
                "mem_used_bytes": 100,
                "mem_total_bytes": 200,
                "disk_max_used_pct": {"state": "available", "data": 50.0},
                "disk_io": {"state": "unavailable", "data": huge_reason},
                "net_io": {"state": "unavailable", "data": huge_reason},
                "uptime_secs": 10
            }]
        });
        let bytes = serde_json::to_vec(&payload).expect("serialize");
        let decoded = decode_fleet_samples_response(&bytes).expect("decode capped payload");
        assert!(decoded.agent_version.len() <= MAX_AGENT_META_STRING_BYTES);
        assert!(decoded.os.len() <= MAX_AGENT_META_STRING_BYTES);
        assert!(decoded.arch.len() <= MAX_AGENT_META_STRING_BYTES);
        let sample = &decoded.samples[0];
        if let DataState::Unavailable(ref msg) = sample.cpu_busy_pct {
            assert!(msg.len() <= MAX_UNAVAILABLE_REASON_BYTES);
        } else {
            panic!("expected Unavailable cpu_busy_pct");
        }
        if let DataState::Unavailable(ref msg) = sample.disk_io {
            assert!(msg.len() <= MAX_UNAVAILABLE_REASON_BYTES);
        } else {
            panic!("expected Unavailable disk_io");
        }
    }

    #[test]
    fn rejects_decoded_samples_exceeding_max_response_samples_cap() {
        // 3,601 minimal `{}` objects sit well under the 4 MiB wire cap (~11 KiB) yet would
        // amplify into full NodeSample structs if not rejected during streaming deserialization.
        let mut json = String::from(
            r#"{"schema_version":1,"agent_version":"0.3.0","os":"linux","arch":"x86_64","interval_ms":1000,"now_ms":5000,"samples":["#,
        );
        for i in 0..=MAX_RESPONSE_SAMPLES {
            if i > 0 {
                json.push(',');
            }
            json.push_str("{}");
        }
        json.push_str("]}");
        assert!(json.len() < MAX_RESPONSE_BYTES);

        let err = decode_fleet_samples_response(json.as_bytes())
            .expect_err("more than MAX_RESPONSE_SAMPLES entries must be rejected during decode");
        assert!(matches!(err, PollError::Json(_)));
    }

    #[test]
    fn process_wide_dns_registry_reuses_in_flight_slot_across_reopened_callers() {
        let key = ("stalled-fleet-host.invalid".to_owned(), 9127);
        let slot = Arc::new(InFlightDns::new());
        {
            let mut reg = dns_registry()
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            reg.insert(key.clone(), Arc::clone(&slot));
        }

        // First call times out against the existing in-flight lookup.
        let err1 = resolve_target_addrs_within_deadline(
            "stalled-fleet-host.invalid",
            9127,
            Instant::now() + Duration::from_millis(15),
            None,
        )
        .expect_err("first stalled lookup must time out");
        assert!(err1.is_timeout());

        // Second call (e.g. after reopening Fleet View) shares the exact same in-flight slot.
        let shared = get_or_spawn_in_flight_dns(
            dns_registry(),
            key.clone(),
            "stalled-fleet-host.invalid",
            9127,
        )
        .expect("reuse slot");
        assert!(Arc::ptr_eq(&slot, &shared));

        // Clean up test entry from process-wide registry.
        {
            let mut reg = dns_registry()
                .lock()
                .unwrap_or_else(std::sync::PoisonError::into_inner);
            reg.remove(&key);
        }
    }

    #[test]
    fn max_supported_agent_ring_3600_samples_fits_inside_max_response_bytes() {
        let mut samples = Vec::with_capacity(3_600);
        for i in 0..3_600u64 {
            samples.push(NodeSample {
                timestamp_ms: 1_795_000_000_000 + i * 1_000,
                cpu_busy_pct: DataState::Available(42.5),
                mem_used_bytes: 16 * 1024 * 1024 * 1024,
                mem_total_bytes: 64 * 1024 * 1024 * 1024,
                disk_max_used_pct: DataState::Available(71.2),
                disk_io: DataState::Available(DiskIoRate {
                    read_bytes_per_sec: 12_345_678,
                    write_bytes_per_sec: 6_789_012,
                }),
                net_io: DataState::Available(NetIoRate {
                    rx_bytes_per_sec: 5_000_000,
                    tx_bytes_per_sec: 1_000_000,
                }),
                uptime_secs: 123_456 + i,
            });
        }
        let resp = FleetSamplesResponse {
            schema_version: FLEET_SCHEMA_VERSION,
            agent_version: "0.3.0".to_owned(),
            os: "linux".to_owned(),
            arch: "x86_64".to_owned(),
            interval_ms: 1_000,
            now_ms: 1_795_003_600_000,
            samples,
        };
        let bytes = serde_json::to_vec(&resp).expect("serialize full 3600-sample ring");
        assert!(
            bytes.len() < MAX_RESPONSE_BYTES,
            "full 1s x 60m ring ({} bytes) must fit inside MAX_RESPONSE_BYTES ({MAX_RESPONSE_BYTES})",
            bytes.len()
        );
    }
}
