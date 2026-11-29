//! Synchronous HTTP/1.1 client for polling `GET /v1/samples?since_ms=<cursor>` from
//! Tailscale Fleet Agents using strictly `std::net` with bounded deadlines and response sizes.

use std::io::{self, Read, Write};
use std::net::{IpAddr, SocketAddr, TcpStream, ToSocketAddrs};
use std::time::{Duration, Instant};

use btop_model::FleetSamplesResponse;
use thiserror::Error;

/// Default total deadline for one synchronous Fleet Agent HTTP poll.
pub const DEFAULT_POLL_TIMEOUT: Duration = Duration::from_secs(2);

/// Maximum accepted HTTP response header block size (16 KiB).
pub const MAX_HEADER_BYTES: usize = 16 * 1024;

/// Maximum accepted HTTP response body size (1 MiB).
pub const MAX_RESPONSE_BYTES: usize = 1024 * 1024;

/// Errors returned while polling a Fleet Agent over HTTP/1.1.
#[derive(Debug, Error)]
pub enum PollError {
    #[error("failed to resolve host '{0}'")]
    ResolveFailed(String),
    #[error("poll timed out: {0}")]
    Timeout(String),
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
    /// Returns `true` when this error represents a network connect/read/write timeout.
    pub const fn is_timeout(&self) -> bool {
        matches!(self, Self::Timeout(_))
    }
}

/// Polls `http://{host}:{port}/v1/samples?since_ms={since_ms}` synchronously within `timeout`.
pub fn poll_agent_samples(
    host: &str,
    port: u16,
    since_ms: u64,
    timeout: Duration,
) -> Result<FleetSamplesResponse, PollError> {
    let effective_timeout = if timeout.is_zero() {
        Duration::from_millis(1)
    } else {
        timeout
    };
    let deadline = Instant::now() + effective_timeout;

    let addrs = resolve_target_addrs(host, port)?;
    let mut stream = connect_within_deadline(&addrs, deadline)?;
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

    write_all_within_deadline(&mut stream, request.as_bytes(), deadline)?;
    let raw = read_http_response(&mut stream, deadline, MAX_HEADER_BYTES, MAX_RESPONSE_BYTES)?;
    let body = parse_http_response_body(&raw, MAX_RESPONSE_BYTES)?;
    serde_json::from_slice(&body).map_err(|err| PollError::Json(err.to_string()))
}

fn resolve_target_addrs(host: &str, port: u16) -> Result<Vec<SocketAddr>, PollError> {
    if let Ok(ip) = host.parse::<IpAddr>() {
        return Ok(vec![SocketAddr::new(ip, port)]);
    }
    let addrs: Vec<SocketAddr> = (host, port)
        .to_socket_addrs()
        .map_err(|err| PollError::ResolveFailed(format!("{host}:{port}: {err}")))?
        .collect();
    if addrs.is_empty() {
        return Err(PollError::ResolveFailed(format!(
            "{host}:{port}: no addresses returned"
        )));
    }
    Ok(addrs)
}

fn connect_within_deadline(
    addrs: &[SocketAddr],
    deadline: Instant,
) -> Result<TcpStream, PollError> {
    let mut last_err: Option<PollError> = None;
    for (idx, addr) in addrs.iter().enumerate() {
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
) -> Result<(), PollError> {
    while !buf.is_empty() {
        let Some(remaining) = remaining_until(deadline) else {
            return Err(PollError::Timeout("write deadline exceeded".to_owned()));
        };
        let _ = stream.set_write_timeout(Some(remaining));
        match stream.write(buf) {
            Ok(0) => {
                return Err(PollError::Io(
                    "peer closed connection during request write".to_owned(),
                ));
            }
            Ok(n) => buf = &buf[n..],
            Err(err) if err.kind() == io::ErrorKind::Interrupted => {}
            Err(err) if is_timeout_io(&err) => {
                return Err(PollError::Timeout(format!(
                    "request write timed out: {err}"
                )));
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
) -> Result<Vec<u8>, PollError> {
    let max_total = max_header_bytes.saturating_add(max_body_bytes);
    let mut buf = Vec::with_capacity(4096);
    let mut header_end: Option<usize> = None;
    let mut expected_total: Option<usize> = None;
    let mut chunk = [0u8; 8192];

    loop {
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
        let _ = stream.set_read_timeout(Some(remaining));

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
                return Err(PollError::Timeout(format!(
                    "response read timed out: {err}"
                )));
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
            // Require terminating CRLF (or trailers ending in CRLFCRLF).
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
}
