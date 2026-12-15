//! Minimal blocking HTTP/1.1 server (plain loopback or TLS) for the relay.
//! Only Content-Length request bodies are supported, headers/bodies/timeouts
//! are capped, connections are `Connection: close`, and request logs contain
//! only method/status/stream_id/bytes/duration.

use crate::auth::{valid_session_id, valid_stream_id};
use crate::error::ApiError;
use crate::protocol::*;
use crate::server::{now_unix, parse_bearer, AppState, ObserveWireOutcome};
use anyhow::{anyhow, bail, Context, Result};
use base64::engine::general_purpose::STANDARD as B64;
use base64::Engine;
use rustls::pki_types::{
    CertificateDer, PrivateKeyDer, PrivatePkcs1KeyDer, PrivatePkcs8KeyDer, PrivateSec1KeyDer,
};
use rustls::{ServerConfig as RustlsServerConfig, ServerConnection, StreamOwned};
use serde::Serialize;
use std::fs;
use std::io::{self, Read, Write};
use std::net::{SocketAddr, TcpListener, TcpStream};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicBool, AtomicUsize, Ordering};
use std::sync::Arc;
use std::thread::{self, JoinHandle};
use std::time::{Duration, Instant};

pub const MAX_HEADER_BYTES: usize = 16 * 1024;
pub const MAX_HEADER_COUNT: usize = 64;
pub const MAX_REQUEST_TARGET: usize = 2048;
pub const MAX_BODY_BYTES: usize = MAX_COMPRESSED_BYTES;
pub const MAX_CONNECTIONS: usize = 256;
pub const IO_TIMEOUT: Duration = Duration::from_secs(5);

pub type LogSink = Arc<dyn Fn(&str) + Send + Sync>;

#[derive(Clone)]
pub struct ServerConfig {
    pub bind: String,
    pub state_dir: Option<PathBuf>,
    pub cert: Option<PathBuf>,
    pub key: Option<PathBuf>,
    pub loopback_http: bool,
    pub log: Option<LogSink>,
}

impl ServerConfig {
    pub fn new(bind: impl Into<String>) -> Self {
        Self {
            bind: bind.into(),
            state_dir: None,
            cert: None,
            key: None,
            loopback_http: false,
            log: None,
        }
    }
}

pub struct RelayServer {
    addr: SocketAddr,
    tls: bool,
    app: Arc<AppState>,
    shutdown: Arc<AtomicBool>,
    accept_thread: Option<JoinHandle<()>>,
    /// Duplicate handle to the listener used only to wake a blocking `accept`
    /// during shutdown.
    listener_ctl: Option<TcpListener>,
}

impl RelayServer {
    pub fn start(cfg: ServerConfig) -> Result<Self> {
        let addr: SocketAddr = cfg
            .bind
            .parse()
            .with_context(|| format!("invalid bind address {:?} (expected IP:port)", cfg.bind))?;
        let tls = decide_tls(addr, cfg.cert.is_some(), cfg.key.is_some(), cfg.loopback_http)
            .map_err(|e| anyhow!(e))?;
        let tls_config = if tls {
            let cert = cfg.cert.as_ref().ok_or_else(|| anyhow!("missing cert"))?;
            let key = cfg.key.as_ref().ok_or_else(|| anyhow!("missing key"))?;
            Some(load_tls_config(cert, key)?)
        } else {
            None
        };
        let app = Arc::new(AppState::open(cfg.state_dir.clone())?);
        let listener = TcpListener::bind(addr).with_context(|| format!("bind {addr}"))?;
        let local_addr = listener.local_addr().context("listener local_addr")?;
        let listener_ctl = listener.try_clone().context("clone listener handle")?;

        let shutdown = Arc::new(AtomicBool::new(false));
        let active = Arc::new(AtomicUsize::new(0));
        let log: LogSink = cfg
            .log
            .clone()
            .unwrap_or_else(|| Arc::new(|line: &str| println!("{line}")));

        let accept_shutdown = shutdown.clone();
        let accept_app = app.clone();
        let accept_log = log.clone();
        let accept_thread = thread::Builder::new()
            .name("relay-accept".into())
            .spawn(move || {
                accept_loop(listener, accept_app, tls_config, accept_log, accept_shutdown, active);
            })
            .context("spawn accept thread")?;

        Ok(Self {
            addr: local_addr,
            tls,
            app,
            shutdown,
            accept_thread: Some(accept_thread),
            listener_ctl: Some(listener_ctl),
        })
    }

    pub fn addr(&self) -> SocketAddr {
        self.addr
    }

    pub fn tls(&self) -> bool {
        self.tls
    }

    pub fn scheme(&self) -> &'static str {
        if self.tls {
            "https"
        } else {
            "http"
        }
    }

    pub fn app(&self) -> Arc<AppState> {
        self.app.clone()
    }

    pub fn stop(mut self) {
        self.stop_inner();
    }

    fn stop_inner(&mut self) {
        self.shutdown.store(true, Ordering::SeqCst);
        if let Some(ctl) = self.listener_ctl.take() {
            // Unblock a blocking accept(): switch the shared socket handle to
            // nonblocking and make a best-effort loopback self-connection to
            // wake the accept thread.  It sees `shutdown` and exits.
            let _ = ctl.set_nonblocking(true);
            let _ = TcpStream::connect_timeout(&wake_addr(self.addr), Duration::from_millis(200));
            drop(ctl);
        }
        if let Some(h) = self.accept_thread.take() {
            let _ = h.join();
        }
    }
}

impl Drop for RelayServer {
    fn drop(&mut self) {
        self.stop_inner();
    }
}

struct ActiveGuard(Arc<AtomicUsize>);

impl Drop for ActiveGuard {
    fn drop(&mut self) {
        self.0.fetch_sub(1, Ordering::SeqCst);
    }
}

fn try_acquire(active: &AtomicUsize) -> bool {
    let mut cur = active.load(Ordering::SeqCst);
    loop {
        if cur >= MAX_CONNECTIONS {
            return false;
        }
        match active.compare_exchange_weak(cur, cur + 1, Ordering::SeqCst, Ordering::SeqCst) {
            Ok(_) => return true,
            Err(actual) => cur = actual,
        }
    }
}

fn wake_addr(addr: SocketAddr) -> SocketAddr {
    if addr.ip().is_unspecified() {
        match addr {
            SocketAddr::V4(_) => SocketAddr::from(([127, 0, 0, 1], addr.port())),
            SocketAddr::V6(_) => SocketAddr::from(([0, 0, 0, 0, 0, 0, 0, 1], addr.port())),
        }
    } else {
        addr
    }
}

fn accept_loop(
    listener: TcpListener,
    app: Arc<AppState>,
    tls_config: Option<Arc<RustlsServerConfig>>,
    log: LogSink,
    shutdown: Arc<AtomicBool>,
    active: Arc<AtomicUsize>,
) {
    // Blocking accept avoids the old 5 ms poll loop (and its accept latency).
    // Shutdown wakes accept via `listener_ctl` in stop_inner.
    while !shutdown.load(Ordering::SeqCst) {
        match listener.accept() {
            Ok((tcp, _peer)) => {
                if shutdown.load(Ordering::SeqCst) {
                    break;
                }
                if !try_acquire(&active) {
                    drop(tcp);
                    continue;
                }
                // On Windows an accepted socket can inherit the listener's
                // nonblocking mode; force blocking mode so the first read waits
                // for the request instead of returning spurious 408/close.
                let _ = tcp.set_nonblocking(false);
                let _ = tcp.set_nodelay(true);
                let _ = tcp.set_read_timeout(Some(IO_TIMEOUT));
                let _ = tcp.set_write_timeout(Some(IO_TIMEOUT));
                let conn_app = app.clone();
                let conn_log = log.clone();
                let conn_active = active.clone();
                let conn_tls = tls_config.clone();
                // Construct the guard before spawning so a failed spawn drops
                // it and restores the active-connection count.
                let guard = ActiveGuard(conn_active);
                let spawned = thread::Builder::new()
                    .name("relay-conn".into())
                    .spawn(move || {
                        let _guard = guard;
                        if let Some(cfg) = conn_tls {
                            match ServerConnection::new(cfg) {
                                Ok(conn) => {
                                    let mut stream = StreamOwned::new(conn, tcp);
                                    serve_http(&mut stream, &conn_app, &conn_log);
                                }
                                Err(_) => {}
                            }
                        } else {
                            let mut stream = tcp;
                            serve_http(&mut stream, &conn_app, &conn_log);
                        }
                    });
                if spawned.is_err() {
                    // The closure (and its ActiveGuard) was dropped by the
                    // failed spawn, so the active count is already restored.
                }
            }
            Err(_) => {
                if shutdown.load(Ordering::SeqCst) {
                    break;
                }
                thread::sleep(Duration::from_millis(5));
            }
        }
    }
}

fn decide_tls(
    addr: SocketAddr,
    cert_given: bool,
    key_given: bool,
    loopback_http: bool,
) -> std::result::Result<bool, String> {
    if cert_given != key_given {
        return Err("--cert and --key must be provided together".to_string());
    }
    if cert_given {
        if loopback_http {
            return Err("--loopback-http cannot be combined with --cert/--key".to_string());
        }
        return Ok(true);
    }
    if addr.ip().is_loopback() || loopback_http {
        return Ok(false);
    }
    Err(format!(
        "refusing plaintext HTTP on non-loopback bind {addr}: provide --cert FILE --key FILE (TLS), or explicitly opt in with --loopback-http"
    ))
}

fn pem_blocks(pem: &str) -> Result<Vec<(String, Vec<u8>)>> {
    let mut blocks = Vec::new();
    let mut lines = pem.lines();
    while let Some(raw_line) = lines.next() {
        let line = raw_line.trim();
        let Some(rest) = line.strip_prefix("-----BEGIN ") else {
            continue;
        };
        let label = rest
            .strip_suffix("-----")
            .ok_or_else(|| anyhow!("malformed PEM BEGIN line"))?;
        if label.is_empty() {
            bail!("empty PEM label");
        }
        let end_marker = format!("-----END {label}-----");
        let mut b64 = String::new();
        let mut found_end = false;
        for inner in lines.by_ref() {
            let inner = inner.trim();
            if inner == end_marker {
                found_end = true;
                break;
            }
            if inner.starts_with("-----") {
                bail!("unexpected PEM marker inside {label} block");
            }
            b64.push_str(inner);
        }
        if !found_end {
            bail!("unterminated PEM block {label}");
        }
        let der = B64
            .decode(b64.as_bytes())
            .with_context(|| format!("base64 decode of {label} block"))?;
        if der.is_empty() {
            bail!("empty PEM block {label}");
        }
        blocks.push((label.to_string(), der));
    }
    Ok(blocks)
}

fn load_tls_config(cert_path: &Path, key_path: &Path) -> Result<Arc<RustlsServerConfig>> {
    let _ = rustls::crypto::ring::default_provider().install_default();
    let cert_pem = fs::read_to_string(cert_path)
        .with_context(|| format!("read cert {}", cert_path.display()))?;
    let cert_blocks = pem_blocks(&cert_pem)?;
    let certs: Vec<CertificateDer<'static>> = cert_blocks
        .iter()
        .filter(|(label, _)| label == "CERTIFICATE")
        .map(|(_, der)| CertificateDer::from(der.clone()))
        .collect();
    if certs.is_empty() {
        bail!("no CERTIFICATE block in {}", cert_path.display());
    }
    let key_pem =
        fs::read_to_string(key_path).with_context(|| format!("read key {}", key_path.display()))?;
    let key_blocks = pem_blocks(&key_pem)?;
    let mut key: Option<PrivateKeyDer<'static>> = None;
    for (label, der) in key_blocks {
        let parsed = match label.as_str() {
            "PRIVATE KEY" => PrivateKeyDer::Pkcs8(PrivatePkcs8KeyDer::from(der)),
            "RSA PRIVATE KEY" => PrivateKeyDer::Pkcs1(PrivatePkcs1KeyDer::from(der)),
            "EC PRIVATE KEY" => PrivateKeyDer::Sec1(PrivateSec1KeyDer::from(der)),
            other => bail!("unsupported private key PEM block {other} in {}", key_path.display()),
        };
        if key.is_some() {
            bail!("multiple private keys in {}", key_path.display());
        }
        key = Some(parsed);
    }
    let key = key.ok_or_else(|| anyhow!("no private key block in {}", key_path.display()))?;
    let cfg = RustlsServerConfig::builder()
        .with_no_client_auth()
        .with_single_cert(certs, key)
        .context("invalid TLS certificate/key pair")?;
    Ok(Arc::new(cfg))
}

// ---------------------------------------------------------------------------
// HTTP request parsing
// ---------------------------------------------------------------------------

struct Request {
    method: String,
    target: String,
    headers: Vec<(String, String)>,
    body: Vec<u8>,
}

impl Request {
    fn header(&self, name: &str) -> Option<&str> {
        self.headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(name))
            .map(|(_, v)| v.as_str())
    }
}

#[derive(Debug)]
struct ParseErr {
    status: u16,
    code: &'static str,
    method: Option<String>,
    sendable: bool,
}

fn is_timeout(e: &io::Error) -> bool {
    matches!(e.kind(), io::ErrorKind::WouldBlock | io::ErrorKind::TimedOut)
}

fn find_subslice(haystack: &[u8], needle: &[u8]) -> Option<usize> {
    if needle.is_empty() || haystack.len() < needle.len() {
        return None;
    }
    haystack.windows(needle.len()).position(|w| w == needle)
}

fn is_tchar(b: u8) -> bool {
    b.is_ascii_alphanumeric()
        || matches!(
            b,
            b'!' | b'#' | b'$' | b'%' | b'&' | b'\'' | b'*' | b'+' | b'-' | b'.' | b'^' | b'_'
                | b'`' | b'|' | b'~'
        )
}

fn perr(status: u16, code: &'static str, method: Option<&str>, sendable: bool) -> ParseErr {
    ParseErr {
        status,
        code,
        method: method.map(str::to_string),
        sendable,
    }
}

fn is_single_value_header(name: &str) -> bool {
    name.eq_ignore_ascii_case("host")
        || name.eq_ignore_ascii_case("content-length")
        || name.eq_ignore_ascii_case("authorization")
        || name.eq_ignore_ascii_case("transfer-encoding")
        || name.eq_ignore_ascii_case("expect")
}

fn read_request<S: Read + Write>(stream: &mut S) -> std::result::Result<Request, ParseErr> {
    let mut buf: Vec<u8> = Vec::new();
    let mut tmp = [0u8; 4096];
    let header_end;
    let mut search_from = 0usize;
    loop {
        if let Some(rel) = find_subslice(&buf[search_from..], b"\r\n\r\n") {
            let pos = search_from + rel;
            if pos > MAX_HEADER_BYTES {
                return Err(perr(431, "headers_too_large", None, true));
            }
            header_end = pos;
            break;
        }
        if buf.len() > MAX_HEADER_BYTES {
            return Err(perr(431, "headers_too_large", None, true));
        }
        let old_len = buf.len();
        match stream.read(&mut tmp) {
            Ok(0) => {
                if buf.is_empty() {
                    return Err(perr(400, "connection_closed", None, false));
                }
                return Err(perr(400, "incomplete_request", None, true));
            }
            Ok(n) => buf.extend_from_slice(&tmp[..n]),
            Err(e) if is_timeout(&e) => {
                let sendable = !buf.is_empty();
                return Err(perr(408, "request_timeout", None, sendable));
            }
            Err(_) => return Err(perr(400, "read_error", None, false)),
        }
        search_from = old_len.saturating_sub(3);
    }

    let block = match std::str::from_utf8(&buf[..header_end]) {
        Ok(s) => s,
        Err(_) => return Err(perr(400, "bad_request", None, true)),
    };
    let mut lines = block.split("\r\n");
    let req_line = lines.next().unwrap_or("");
    if req_line.len() > MAX_REQUEST_TARGET + 32 {
        return Err(perr(400, "bad_request_line", None, true));
    }
    let mut parts = req_line.split(' ');
    let (method, target, version) = match (parts.next(), parts.next(), parts.next(), parts.next()) {
        (Some(m), Some(t), Some(v), None) => (m, t, v),
        _ => return Err(perr(400, "bad_request_line", None, true)),
    };
    if method.is_empty()
        || method.len() > 16
        || !method.bytes().all(|b| b.is_ascii_uppercase())
    {
        return Err(perr(400, "bad_request_line", None, true));
    }
    if target.len() > MAX_REQUEST_TARGET
        || !target.starts_with('/')
        || !target.bytes().all(|b| (0x21..=0x7e).contains(&b))
        || target.contains('#')
    {
        return Err(perr(400, "bad_request_line", Some(method), true));
    }
    if version != "HTTP/1.1" {
        return Err(perr(400, "unsupported_http_version", Some(method), true));
    }
    if method != "GET" && method != "POST" {
        return Err(perr(405, "method_not_allowed", Some(method), true));
    }

    let mut headers: Vec<(String, String)> = Vec::new();
    for line in lines {
        if line.is_empty() {
            return Err(perr(400, "bad_header", Some(method), true));
        }
        if headers.len() >= MAX_HEADER_COUNT {
            return Err(perr(431, "too_many_headers", Some(method), true));
        }
        let Some((name, value)) = line.split_once(':') else {
            return Err(perr(400, "bad_header", Some(method), true));
        };
        if name.is_empty() || !name.bytes().all(is_tchar) {
            return Err(perr(400, "bad_header", Some(method), true));
        }
        let value = value.trim_matches(|c| c == ' ' || c == '\t');
        if value
            .bytes()
            .any(|b| (b < 0x20 && b != b'\t') || b == 0x7f)
        {
            return Err(perr(400, "bad_header", Some(method), true));
        }
        if is_single_value_header(name)
            && headers.iter().any(|(k, _)| k.eq_ignore_ascii_case(name))
        {
            return Err(perr(400, "duplicate_header", Some(method), true));
        }
        headers.push((name.to_string(), value.to_string()));
    }

    let hget = |n: &str| -> Option<&str> {
        headers
            .iter()
            .find(|(k, _)| k.eq_ignore_ascii_case(n))
            .map(|(_, v)| v.as_str())
    };

    match hget("host") {
        Some(h) if !h.is_empty() && h.len() <= 255 && !h.bytes().any(|b| b <= 0x20) => {}
        _ => return Err(perr(400, "host_required", Some(method), true)),
    }
    if hget("transfer-encoding").is_some() {
        return Err(perr(400, "transfer_encoding_unsupported", Some(method), true));
    }

    let cl: usize = match hget("content-length") {
        Some(v) => {
            if v.is_empty()
                || v.len() > 20
                || !v.bytes().all(|b| b.is_ascii_digit())
            {
                return Err(perr(400, "bad_content_length", Some(method), true));
            }
            let n: u64 = match v.parse() {
                Ok(n) => n,
                Err(_) => return Err(perr(400, "bad_content_length", Some(method), true)),
            };
            if n > MAX_BODY_BYTES as u64 {
                if method == "POST" {
                    // For moderately oversized bodies, drain what the client is
                    // already sending before replying. Closing a socket with
                    // unread request bytes makes Windows send RST, which can
                    // hide the 413 from HTTP clients; huge announcements are
                    // rejected immediately without draining.
                    if n <= (MAX_BODY_BYTES as u64).saturating_mul(2) {
                        let already = buf.len().saturating_sub(header_end + 4);
                        let mut remaining = (n as usize).saturating_sub(already);
                        while remaining > 0 {
                            let want = remaining.min(tmp.len());
                            match stream.read(&mut tmp[..want]) {
                                Ok(0) | Err(_) => break,
                                Ok(k) => remaining -= k,
                            }
                        }
                    }
                    return Err(perr(413, "body_too_large", Some(method), true));
                }
                return Err(perr(400, "body_not_allowed", Some(method), true));
            }
            n as usize
        }
        None => {
            if method == "POST" {
                return Err(perr(411, "length_required", Some(method), true));
            }
            0
        }
    };
    if method == "GET" && cl > 0 {
        return Err(perr(400, "body_not_allowed", Some(method), true));
    }

    let expect_continue = match hget("expect") {
        None => false,
        Some(v) if v.eq_ignore_ascii_case("100-continue") => true,
        Some(_) => return Err(perr(417, "expectation_failed", Some(method), true)),
    };
    if expect_continue && method == "POST" && cl > 0 {
        if stream
            .write_all(b"HTTP/1.1 100 Continue\r\n\r\n")
            .and_then(|_| stream.flush())
            .is_err()
        {
            return Err(perr(400, "write_error", Some(method), false));
        }
    }

    let leftover = buf.len().saturating_sub(header_end + 4);
    let take = leftover.min(cl);
    let mut body = Vec::with_capacity(cl);
    body.extend_from_slice(&buf[header_end + 4..header_end + 4 + take]);
    let mut remaining = cl - take;
    while remaining > 0 {
        let want = remaining.min(tmp.len());
        match stream.read(&mut tmp[..want]) {
            Ok(0) => {
                return Err(perr(400, "incomplete_body", Some(method), true));
            }
            Ok(n) => {
                body.extend_from_slice(&tmp[..n]);
                remaining -= n;
            }
            Err(e) if is_timeout(&e) => {
                return Err(perr(408, "request_timeout", Some(method), true));
            }
            Err(_) => return Err(perr(400, "read_error", Some(method), false)),
        }
    }

    Ok(Request {
        method: method.to_string(),
        target: target.to_string(),
        headers,
        body,
    })
}

// ---------------------------------------------------------------------------
// Responses and routing
// ---------------------------------------------------------------------------

struct Response {
    status: u16,
    headers: Vec<(&'static str, String)>,
    body: Vec<u8>,
}

impl Response {
    fn json<T: Serialize>(status: u16, value: &T) -> Self {
        let body = serde_json::to_vec(value).unwrap_or_else(|_| b"{\"ok\":false,\"error\":\"internal\"}".to_vec());
        Self {
            status,
            headers: vec![("Content-Type", "application/json".to_string())],
            body,
        }
    }

    fn bytes(status: u16, content_type: &'static str, body: Vec<u8>) -> Self {
        Self {
            status,
            headers: vec![("Content-Type", content_type.to_string())],
            body,
        }
    }

    fn error(status: u16, code: &'static str) -> Self {
        // All error codes are static alphanumeric/underscore identifiers; build
        // the small JSON body without allocating a Value map.
        let mut body = Vec::with_capacity(28 + code.len());
        body.extend_from_slice(br#"{"ok":false,"error":""#);
        body.extend_from_slice(code.as_bytes());
        body.extend_from_slice(br#""}"#);
        Self::bytes(status, "application/json", body)
    }

    fn with_header(mut self, name: &'static str, value: &str) -> Self {
        self.headers.push((name, value.to_string()));
        self
    }
}

fn reason_phrase(status: u16) -> &'static str {
    match status {
        200 => "OK",
        400 => "Bad Request",
        401 => "Unauthorized",
        403 => "Forbidden",
        404 => "Not Found",
        405 => "Method Not Allowed",
        408 => "Request Timeout",
        409 => "Conflict",
        411 => "Length Required",
        413 => "Payload Too Large",
        417 => "Expectation Failed",
        429 => "Too Many Requests",
        431 => "Request Header Fields Too Large",
        500 => "Internal Server Error",
        503 => "Service Unavailable",
        _ => "Error",
    }
}

fn write_response<S: Write>(stream: &mut S, resp: &Response) -> io::Result<()> {
    let mut head = String::with_capacity(160);
    {
        use std::fmt::Write as _;
        let _ = write!(
            head,
            "HTTP/1.1 {} {}\r\nConnection: close\r\nCache-Control: no-store\r\n",
            resp.status,
            reason_phrase(resp.status)
        );
    }
    for (k, v) in &resp.headers {
        head.push_str(k);
        head.push_str(": ");
        head.push_str(v);
        head.push_str("\r\n");
    }
    {
        use std::fmt::Write as _;
        let _ = write!(head, "Content-Length: {}\r\n\r\n", resp.body.len());
    }
    // Small responses fit in one write/TLS record; large batches are streamed
    // as head then body to avoid copying the payload.
    if resp.body.len() <= 8192 {
        let mut out = Vec::with_capacity(head.len() + resp.body.len());
        out.extend_from_slice(head.as_bytes());
        out.extend_from_slice(&resp.body);
        stream.write_all(&out)?;
    } else {
        stream.write_all(head.as_bytes())?;
        stream.write_all(&resp.body)?;
    }
    stream.flush()
}

fn api_error_response(e: ApiError) -> Response {
    let mut r = Response::error(e.status(), e.code());
    if e.status() == 401 {
        r = r.with_header("WWW-Authenticate", "Bearer");
    }
    r
}

fn method_not_allowed() -> Response {
    Response::error(405, "method_not_allowed")
}

fn bearer<'a>(req: &'a Request) -> Option<&'a str> {
    req.header("authorization").and_then(parse_bearer)
}

struct ObserveParams {
    after: u64,
    session: Option<String>,
    wait_ms: u64,
}

fn parse_decimal_u64(v: &str) -> Option<u64> {
    if v.is_empty() || v.len() > 20 || !v.bytes().all(|b| b.is_ascii_digit()) {
        return None;
    }
    v.parse::<u64>().ok()
}

fn percent_decode(v: &str) -> Option<String> {
    let bytes = v.as_bytes();
    let mut out = Vec::with_capacity(bytes.len());
    let mut i = 0;
    while i < bytes.len() {
        match bytes[i] {
            b'%' => {
                if i + 2 >= bytes.len() {
                    return None;
                }
                let hi = (bytes[i + 1] as char).to_digit(16)?;
                let lo = (bytes[i + 2] as char).to_digit(16)?;
                out.push(((hi << 4) | lo) as u8);
                i += 3;
            }
            b => {
                out.push(b);
                i += 1;
            }
        }
    }
    String::from_utf8(out).ok()
}

fn parse_observe_query(q: &str) -> std::result::Result<ObserveParams, ApiError> {
    let mut after: Option<u64> = None;
    let mut session: Option<String> = None;
    let mut wait_ms: Option<u64> = None;
    if !q.is_empty() {
        for part in q.split('&') {
            if part.is_empty() {
                return Err(ApiError::BadRequest("bad_query"));
            }
            let Some((k, v)) = part.split_once('=') else {
                return Err(ApiError::BadRequest("bad_query"));
            };
            match k {
                "after" => {
                    if after.is_some() {
                        return Err(ApiError::BadRequest("duplicate_query_param"));
                    }
                    after = Some(parse_decimal_u64(v).ok_or(ApiError::BadRequest("bad_after"))?);
                }
                "wait_ms" => {
                    if wait_ms.is_some() {
                        return Err(ApiError::BadRequest("duplicate_query_param"));
                    }
                    let n = parse_decimal_u64(v).ok_or(ApiError::BadRequest("bad_wait_ms"))?;
                    if n > MAX_WAIT_MS {
                        return Err(ApiError::BadRequest("wait_ms_too_large"));
                    }
                    wait_ms = Some(n);
                }
                "session" => {
                    if session.is_some() {
                        return Err(ApiError::BadRequest("duplicate_query_param"));
                    }
                    let decoded =
                        percent_decode(v).ok_or(ApiError::BadRequest("bad_session"))?;
                    if !valid_session_id(&decoded) {
                        return Err(ApiError::BadRequest("bad_session"));
                    }
                    session = Some(decoded);
                }
                _ => return Err(ApiError::BadRequest("unknown_query_param")),
            }
        }
    }
    Ok(ObserveParams {
        after: after.unwrap_or(0),
        session,
        wait_ms: wait_ms.unwrap_or(DEFAULT_WAIT_MS),
    })
}

fn handle_join(req: &Request, app: &AppState) -> Response {
    let Some(token) = bearer(req) else {
        return api_error_response(ApiError::Unauthorized);
    };
    let jr: JoinRequest = match serde_json::from_slice(&req.body) {
        Ok(j) => j,
        Err(_) => return api_error_response(ApiError::BadRequest("invalid_json")),
    };
    match app.join(token, &jr) {
        Ok(resp) => Response::json(200, &resp),
        Err(e) => api_error_response(e),
    }
}

#[derive(Serialize)]
struct HealthResponse {
    ok: bool,
    v: u32,
    service: &'static str,
    now: u64,
}

fn route(req: &mut Request, app: &AppState) -> (Response, Option<String>) {
    let (path, query) = match req.target.split_once('?') {
        Some((p, q)) => (p, q),
        None => (req.target.as_str(), ""),
    };
    if path == "/v1/health" {
        if req.method != "GET" {
            return (method_not_allowed(), None);
        }
        return (
            Response::json(
                200,
                &HealthResponse {
                    ok: true,
                    v: PROTOCOL_VERSION,
                    service: "ferncove-relay",
                    now: now_unix(),
                },
            ),
            None,
        );
    }
    if path == "/v1/join" {
        if req.method != "POST" {
            return (method_not_allowed(), None);
        }
        return (handle_join(req, app), None);
    }
    if let Some(rest) = path.strip_prefix("/v1/streams/") {
        let (id, endpoint) = match rest.split_once('/') {
            Some((id, ep)) if !ep.contains('/') => (id, ep),
            _ => return (Response::error(404, "not_found"), None),
        };
        if !valid_stream_id(id) {
            return (Response::error(404, "not_found"), None);
        }
        let log_id = Some(id.to_string());
        match endpoint {
            "batch" => {
                if req.method != "POST" {
                    return (method_not_allowed(), log_id);
                }
                let token = match bearer(req) {
                    Some(t) => t.to_string(),
                    None => return (api_error_response(ApiError::Unauthorized), log_id),
                };
                let body = std::mem::take(&mut req.body);
                let resp = match app.accept_batch_owned(id, &token, body) {
                    Ok(ack) => Response::json(200, &ack),
                    Err(e) => api_error_response(e),
                };
                return (resp, log_id);
            }
            "observations" => {
                if req.method != "GET" {
                    return (method_not_allowed(), log_id);
                }
                let Some(token) = bearer(req) else {
                    return (api_error_response(ApiError::Unauthorized), log_id);
                };
                let params = match parse_observe_query(query) {
                    Ok(p) => p,
                    Err(e) => return (api_error_response(e), log_id),
                };
                let resp = match app.observe_wire(
                    id,
                    token,
                    params.after,
                    params.session.as_deref(),
                    params.wait_ms,
                ) {
                    Ok(ObserveWireOutcome::Batch {
                        wire_deflate,
                        gap,
                        session_changed,
                    }) => {
                        let mut r = Response::bytes(
                            200,
                            "application/vnd.ferncove.envelope+json",
                            wire_deflate,
                        )
                        .with_header("X-Ferncove-Encoding", "deflate");
                        if let Some(g) = gap {
                            r = r.with_header("X-Ferncove-Gap", &g.to_string());
                        }
                        if session_changed {
                            r = r.with_header("X-Ferncove-Session-Changed", "1");
                        }
                        r
                    }
                    Ok(ObserveWireOutcome::Heartbeat(hb)) => match serde_json::to_vec(&hb) {
                        Ok(body) => Response::bytes(200, "application/json", body),
                        Err(_) => Response::error(500, "internal"),
                    },
                    Err(e) => api_error_response(e),
                };
                return (resp, log_id);
            }
            _ => return (Response::error(404, "not_found"), log_id),
        }
    }
    (Response::error(404, "not_found"), None)
}

fn log_line(
    log: &LogSink,
    method: &str,
    status: u16,
    stream_id: Option<&str>,
    bytes: usize,
    started: Instant,
) {
    let safe_method = if !method.is_empty()
        && method.len() <= 16
        && method.bytes().all(|b| b.is_ascii_uppercase())
    {
        method
    } else {
        "-"
    };
    let safe_sid = stream_id.filter(|s| valid_stream_id(s)).unwrap_or("-");
    let duration_ms = started.elapsed().as_millis();
    log(&format!(
        "relay method={safe_method} status={status} stream_id={safe_sid} bytes={bytes} duration_ms={duration_ms}"
    ));
}

fn serve_http<S: Read + Write>(stream: &mut S, app: &AppState, log: &LogSink) {
    let started = Instant::now();
    let mut req = match read_request(stream) {
        Ok(r) => r,
        Err(e) => {
            if e.sendable {
                let resp = Response::error(e.status, e.code);
                let _ = write_response(stream, &resp);
                log_line(
                    log,
                    e.method.as_deref().unwrap_or("-"),
                    e.status,
                    None,
                    resp.body.len(),
                    started,
                );
            }
            return;
        }
    };
    let (resp, stream_id) = route(&mut req, app);
    let _ = write_response(stream, &resp);
    log_line(
        log,
        &req.method,
        resp.status,
        stream_id.as_deref(),
        resp.body.len(),
        started,
    );
}

#[cfg(test)]
mod tests {
    use super::*;
    use std::io::Cursor;

    #[test]
    fn tls_policy_requires_cert_on_non_loopback_without_explicit_flag() {
        let lo: SocketAddr = "127.0.0.1:8787".parse().unwrap();
        let lo6: SocketAddr = "[::1]:8787".parse().unwrap();
        let any: SocketAddr = "0.0.0.0:8787".parse().unwrap();
        assert_eq!(decide_tls(lo, false, false, false), Ok(false));
        assert_eq!(decide_tls(lo6, false, false, false), Ok(false));
        assert!(decide_tls(any, false, false, false).is_err());
        assert_eq!(decide_tls(any, false, false, true), Ok(false));
        assert_eq!(decide_tls(any, true, true, false), Ok(true));
        assert_eq!(decide_tls(lo, true, true, false), Ok(true));
        assert!(decide_tls(lo, true, false, false).is_err());
        assert!(decide_tls(lo, false, true, false).is_err());
        assert!(decide_tls(lo, true, true, true).is_err());
    }

    #[test]
    fn pem_parser_handles_multiple_blocks_and_rejects_garbage() {
        let pem = "comment\n-----BEGIN CERTIFICATE-----\nAQID\n-----END CERTIFICATE-----\n-----BEGIN PRIVATE KEY-----\nBAUG\n-----END PRIVATE KEY-----\n";
        let blocks = pem_blocks(pem).unwrap();
        assert_eq!(blocks.len(), 2);
        assert_eq!(blocks[0], ("CERTIFICATE".to_string(), vec![1, 2, 3]));
        assert_eq!(blocks[1], ("PRIVATE KEY".to_string(), vec![4, 5, 6]));
        assert!(pem_blocks("-----BEGIN CERTIFICATE-----\nAQID\n").is_err());
        assert!(pem_blocks("-----BEGIN CERTIFICATE-----\n!!!!\n-----END CERTIFICATE-----\n").is_err());
        assert!(pem_blocks("-----BEGIN CERTIFICATE-----\n-----END PRIVATE KEY-----\n").is_err());
    }

    #[test]
    fn read_request_enforces_header_and_body_limits() {
        let body = br#"{"v":1}"#;
        let req = format!(
            "POST /v1/join HTTP/1.1\r\nHost: x\r\nContent-Length: {}\r\n\r\n{}",
            body.len(),
            std::str::from_utf8(body).unwrap()
        );
        let mut cur = Cursor::new(req.into_bytes());
        let parsed = read_request(&mut cur).unwrap();
        assert_eq!(parsed.method, "POST");
        assert_eq!(parsed.target, "/v1/join");
        assert_eq!(parsed.body, body);

        let chunked = "POST /v1/join HTTP/1.1\r\nHost: x\r\nTransfer-Encoding: chunked\r\nContent-Length: 2\r\n\r\n{}";
        let mut cur = Cursor::new(chunked.as_bytes().to_vec());
        assert_eq!(read_request(&mut cur).err().unwrap().code, "transfer_encoding_unsupported");

        let dup = "POST /v1/join HTTP/1.1\r\nHost: x\r\nContent-Length: 2\r\nContent-Length: 2\r\n\r\n{}";
        let mut cur = Cursor::new(dup.as_bytes().to_vec());
        assert_eq!(read_request(&mut cur).err().unwrap().code, "duplicate_header");

        let huge = format!(
            "POST /v1/streams/st_a/batch HTTP/1.1\r\nHost: x\r\nContent-Length: {}\r\n\r\n",
            MAX_BODY_BYTES + 1
        );
        let mut cur = Cursor::new(huge.into_bytes());
        let err = read_request(&mut cur).err().unwrap();
        assert_eq!((err.status, err.code), (413, "body_too_large"));

        let mut headers = String::from("GET /v1/health HTTP/1.1\r\nHost: x\r\n");
        for i in 0..MAX_HEADER_COUNT + 1 {
            headers.push_str(&format!("X-Pad-{i}: y\r\n"));
        }
        headers.push_str("\r\n");
        let mut cur = Cursor::new(headers.into_bytes());
        assert_eq!(read_request(&mut cur).err().unwrap().code, "too_many_headers");

        let big_header = format!(
            "GET /v1/health HTTP/1.1\r\nHost: x\r\nX-Big: {}\r\n\r\n",
            "a".repeat(MAX_HEADER_BYTES + 10)
        );
        let mut cur = Cursor::new(big_header.into_bytes());
        let err = read_request(&mut cur).err().unwrap();
        assert_eq!((err.status, err.code), (431, "headers_too_large"));

        let bad_cl = "POST /v1/join HTTP/1.1\r\nHost: x\r\nContent-Length: 2x\r\n\r\n";
        let mut cur = Cursor::new(bad_cl.as_bytes().to_vec());
        assert_eq!(read_request(&mut cur).err().unwrap().code, "bad_content_length");

        let no_host = "GET /v1/health HTTP/1.1\r\n\r\n";
        let mut cur = Cursor::new(no_host.as_bytes().to_vec());
        assert_eq!(read_request(&mut cur).err().unwrap().code, "host_required");

        let put = "PUT /v1/health HTTP/1.1\r\nHost: x\r\n\r\n";
        let mut cur = Cursor::new(put.as_bytes().to_vec());
        let err = read_request(&mut cur).err().unwrap();
        assert_eq!((err.status, err.code), (405, "method_not_allowed"));
    }

    #[test]
    fn observe_query_parser_rejects_bad_input() {
        let p = parse_observe_query("after=12&session=s-1&wait_ms=0").ok().unwrap();
        assert_eq!(p.after, 12);
        assert_eq!(p.session.as_deref(), Some("s-1"));
        assert_eq!(p.wait_ms, 0);
        let p = parse_observe_query("").ok().unwrap();
        assert_eq!(p.after, 0);
        assert!(p.session.is_none());
        assert_eq!(p.wait_ms, DEFAULT_WAIT_MS);
        assert_eq!(
            parse_observe_query("wait_ms=20001").err().unwrap(),
            ApiError::BadRequest("wait_ms_too_large")
        );
        assert_eq!(
            parse_observe_query("after=-1").err().unwrap(),
            ApiError::BadRequest("bad_after")
        );
        assert_eq!(
            parse_observe_query("token=x").err().unwrap(),
            ApiError::BadRequest("unknown_query_param")
        );
        assert_eq!(
            parse_observe_query("after=1&after=2").err().unwrap(),
            ApiError::BadRequest("duplicate_query_param")
        );
        assert_eq!(
            parse_observe_query("session=bad%2Fid").err().unwrap(),
            ApiError::BadRequest("bad_session")
        );
    }
}
