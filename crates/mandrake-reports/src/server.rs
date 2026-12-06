use std::io;
use std::net::{IpAddr, SocketAddr, TcpListener, TcpStream};
use std::sync::atomic::{AtomicBool, Ordering};
use std::sync::{Arc, Mutex};
use std::thread::{self, JoinHandle};
use std::time::Duration;

use mandrake_common::report::{
    CHALLENGE_TTL_SECS, MAX_FILM_BYTES, MAX_SCREENSHOT_BYTES, PowChallenge, ReportSubmission,
    base64_decode_bounded, hex_encode, sign_challenge, validate_film_bytes, validate_submission,
    verify_challenge_payload,
};
use serde::Serialize;

use crate::config::ReportsConfig;
use crate::decompress::{DecompressError, MAX_GZIP_RATIO, decompress_gzip_bounded};
use crate::http::{
    ContentLengthError, HttpRequest, HttpResponse, ReadBodyError, ReadHeadError, parse_request,
    read_body_within, read_head_within, write_response,
};
use crate::limits::{ConnectionSemaphore, RateLimiter, SpentNonces, extract_client_ip};
use crate::storage::{
    DecodedAttachments, DecodedFilm, DecodedScreenshot, StorageError, StorageManager, StoreOutcome,
};
use crate::sys::{
    Clock, DiskSpaceProbe, LogSink, OsDiskSpaceProbe, StdoutLogSink, SystemClock, fill_random,
};

const PATH_HEALTHZ: &str = "/api/v1/reports/healthz";
const PATH_CHALLENGE: &str = "/api/v1/reports/challenge";
const PATH_REPORTS: &str = "/api/v1/reports";
const BUSY_WRITE_TIMEOUT: Duration = Duration::from_millis(200);

pub struct ServerHooks {
    pub disk_probe: Arc<dyn DiskSpaceProbe>,
    pub clock: Arc<dyn Clock>,
    pub log_sink: Arc<dyn LogSink>,
}

impl Default for ServerHooks {
    fn default() -> Self {
        Self {
            disk_probe: Arc::new(OsDiskSpaceProbe),
            clock: Arc::new(SystemClock),
            log_sink: Arc::new(StdoutLogSink),
        }
    }
}

struct ServerState {
    config: ReportsConfig,
    ephemeral_secret: [u8; 32],
    semaphore: Arc<ConnectionSemaphore>,
    rate_limiter: Mutex<RateLimiter>,
    spent_nonces: Mutex<SpentNonces>,
    storage: Mutex<StorageManager>,
    clock: Arc<dyn Clock>,
    log_sink: Arc<dyn LogSink>,
    shutdown: AtomicBool,
}

impl ServerState {
    fn new(config: ReportsConfig, hooks: ServerHooks) -> io::Result<Arc<Self>> {
        config
            .validate()
            .map_err(|e| io::Error::new(io::ErrorKind::InvalidInput, e.to_string()))?;

        let mut ephemeral_secret = [0u8; 32];
        fill_random(&mut ephemeral_secret)?;
        let mut ip_salt = [0u8; 32];
        fill_random(&mut ip_salt)?;

        let now_unix = hooks.clock.now_unix();
        let storage = StorageManager::open(
            &config,
            Arc::clone(&hooks.disk_probe),
            Arc::clone(&hooks.log_sink),
            now_unix,
        )?;

        let rate_limiter = RateLimiter::new(
            ip_salt,
            config.ip_limit_10m,
            config.ip_limit_24h,
            config.global_limit_1h,
            config.global_limit_24h,
        );

        let semaphore = ConnectionSemaphore::new(config.max_connections);

        Ok(Arc::new(Self {
            config,
            ephemeral_secret,
            semaphore,
            rate_limiter: Mutex::new(rate_limiter),
            spent_nonces: Mutex::new(SpentNonces::new()),
            storage: Mutex::new(storage),
            clock: hooks.clock,
            log_sink: hooks.log_sink,
            shutdown: AtomicBool::new(false),
        }))
    }
}

pub struct ReportsServer {
    local_addr: SocketAddr,
    state: Arc<ServerState>,
    accept_thread: Option<JoinHandle<()>>,
}

impl ReportsServer {
    pub fn spawn(config: ReportsConfig) -> io::Result<Self> {
        Self::spawn_with_hooks(config, ServerHooks::default())
    }

    pub fn spawn_with_hooks(config: ReportsConfig, hooks: ServerHooks) -> io::Result<Self> {
        let listen = if config.listen.is_empty() {
            "127.0.0.1:0".to_owned()
        } else {
            config.listen.clone()
        };
        let state = ServerState::new(config, hooks)?;
        let listener = TcpListener::bind(&listen)?;
        let local_addr = listener.local_addr()?;

        let accept_state = Arc::clone(&state);
        let accept_thread = thread::Builder::new()
            .name("mandrake-reports-accept".to_owned())
            .spawn(move || accept_loop(listener, accept_state))?;

        Ok(Self {
            local_addr,
            state,
            accept_thread: Some(accept_thread),
        })
    }

    pub fn local_addr(&self) -> SocketAddr {
        self.local_addr
    }

    pub fn shutdown(mut self) {
        self.stop_inner();
    }

    fn stop_inner(&mut self) {
        if self.state.shutdown.swap(true, Ordering::AcqRel) {
            return;
        }
        let wake_addr = match self.local_addr.ip() {
            IpAddr::V4(v4) if v4.is_unspecified() => {
                SocketAddr::from(([127, 0, 0, 1], self.local_addr.port()))
            }
            IpAddr::V6(v6) if v6.is_unspecified() => {
                SocketAddr::from(([0, 0, 0, 0, 0, 0, 0, 1], self.local_addr.port()))
            }
            _ => self.local_addr,
        };
        let _ = TcpStream::connect_timeout(&wake_addr, Duration::from_millis(200));
        if let Some(handle) = self.accept_thread.take() {
            let _ = handle.join();
        }
    }
}

impl Drop for ReportsServer {
    fn drop(&mut self) {
        self.stop_inner();
    }
}

pub fn spawn_server(config: ReportsConfig) -> io::Result<ReportsServer> {
    ReportsServer::spawn(config)
}

pub fn run_blocking(config: ReportsConfig) -> io::Result<()> {
    let hooks = ServerHooks::default();
    let listen = config.listen.clone();
    let state = ServerState::new(config, hooks)?;
    let listener = TcpListener::bind(&listen)?;
    let bound = listener.local_addr()?;
    state.log_sink.log_line(&format!(
        "mandrake_reports: listening on {bound} data_dir={}",
        state.config.data_dir.display()
    ));
    accept_loop(listener, state);
    Ok(())
}

fn accept_loop(listener: TcpListener, state: Arc<ServerState>) {
    let mut workers: Vec<JoinHandle<()>> = Vec::new();
    for incoming in listener.incoming() {
        if state.shutdown.load(Ordering::Acquire) {
            break;
        }
        let mut stream = match incoming {
            Ok(s) => s,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(_) => {
                if state.shutdown.load(Ordering::Acquire) {
                    break;
                }
                thread::sleep(Duration::from_millis(10));
                continue;
            }
        };
        if state.shutdown.load(Ordering::Acquire) {
            break;
        }
        workers.retain(|h| !h.is_finished());

        let Some(guard) = state.semaphore.try_acquire() else {
            let resp =
                HttpResponse::json(503, "Service Unavailable", br#"{"error":"server busy"}"#)
                    .with_header("Retry-After", "5");
            write_response(&mut stream, &resp, BUSY_WRITE_TIMEOUT);
            continue;
        };

        let peer = stream
            .peer_addr()
            .unwrap_or_else(|_| SocketAddr::from(([0, 0, 0, 0], 0)));
        let worker_state = Arc::clone(&state);

        let spawned = thread::Builder::new()
            .name("mandrake-reports-conn".to_owned())
            .spawn(move || {
                let _guard = guard;
                handle_connection(stream, peer, &worker_state);
            });
        if let Ok(handle) = spawned {
            workers.push(handle);
        }
    }

    for handle in workers {
        let _ = handle.join();
    }
}

fn handle_connection(mut stream: TcpStream, peer: SocketAddr, state: &ServerState) {
    let (head, early) = match read_head_within(
        &mut stream,
        state.config.max_header_bytes,
        state.config.header_timeout,
    ) {
        Ok(pair) => pair,
        Err(ReadHeadError::HeaderTooLarge) => {
            let resp = HttpResponse::json(
                431,
                "Request Header Fields Too Large",
                br#"{"error":"headers too large"}"#,
            );
            write_response(&mut stream, &resp, state.config.write_timeout);
            return;
        }
        Err(ReadHeadError::TimedOut) => {
            let resp = HttpResponse::json(408, "Request Timeout", br#"{"error":"header timeout"}"#);
            write_response(&mut stream, &resp, state.config.write_timeout);
            return;
        }
        Err(ReadHeadError::Closed | ReadHeadError::Io(_)) => return,
    };

    let req = match parse_request(&head) {
        Ok(r) => r,
        Err(_) => {
            let resp = HttpResponse::json(400, "Bad Request", br#"{"error":"malformed request"}"#);
            write_response(&mut stream, &resp, state.config.write_timeout);
            return;
        }
    };

    let resp = dispatch(&mut stream, peer, &req, early, state);
    write_response(&mut stream, &resp, state.config.write_timeout);
}

fn dispatch(
    stream: &mut TcpStream,
    peer: SocketAddr,
    req: &HttpRequest,
    early: Vec<u8>,
    state: &ServerState,
) -> HttpResponse {
    match req.path.as_str() {
        PATH_HEALTHZ => {
            if req.method != "GET" {
                return method_not_allowed("GET");
            }
            HttpResponse::json(200, "OK", br#"{"status":"ok"}"#)
        }
        PATH_CHALLENGE => {
            if req.method != "GET" {
                return method_not_allowed("GET");
            }
            handle_challenge(req, state)
        }
        PATH_REPORTS => {
            if req.method != "POST" {
                return method_not_allowed("POST");
            }
            handle_post_report(stream, peer, req, early, state)
        }
        _ => HttpResponse::json(404, "Not Found", br#"{"error":"not found"}"#),
    }
}

fn method_not_allowed(allow: &str) -> HttpResponse {
    HttpResponse::json(
        405,
        "Method Not Allowed",
        br#"{"error":"method not allowed"}"#,
    )
    .with_header("Allow", allow)
}

fn attach_allowed_origin(resp: HttpResponse, matched_origin: Option<&str>) -> HttpResponse {
    if let Some(origin) = matched_origin {
        resp.with_header("Access-Control-Allow-Origin", origin)
            .with_header("Vary", "Origin")
    } else {
        resp
    }
}

fn handle_challenge(req: &HttpRequest, state: &ServerState) -> HttpResponse {
    let matched_origin = req
        .header("origin")
        .filter(|o| state.config.is_origin_allowed(o));
    let mut nonce_bytes = [0u8; 16];
    if fill_random(&mut nonce_bytes).is_err() {
        return HttpResponse::json(
            500,
            "Internal Server Error",
            br#"{"error":"entropy unavailable"}"#,
        );
    }
    let nonce = hex_encode(&nonce_bytes);
    let issued_at = state.clock.now_unix();
    let difficulty = state.config.pow_difficulty;
    let mac = sign_challenge(&state.ephemeral_secret, &nonce, issued_at, difficulty);
    let challenge = PowChallenge {
        nonce,
        issued_at,
        difficulty,
        mac,
    };
    let body = serde_json::to_vec(&challenge).unwrap_or_else(|_| b"{}".to_vec());
    attach_allowed_origin(HttpResponse::json(200, "OK", body), matched_origin)
}

#[derive(Serialize)]
struct AcceptedBody<'a> {
    report_id: &'a str,
    deduplicated: bool,
}

fn handle_post_report(
    stream: &mut TcpStream,
    peer: SocketAddr,
    req: &HttpRequest,
    early: Vec<u8>,
    state: &ServerState,
) -> HttpResponse {
    let matched_origin = if let Some(origin) = req.header("origin") {
        if !state.config.is_origin_allowed(origin) {
            return HttpResponse::json(403, "Forbidden", br#"{"error":"origin not allowed"}"#);
        }
        Some(origin)
    } else {
        None
    };

    let finish = |resp: HttpResponse| attach_allowed_origin(resp, matched_origin);

    if !req.is_json_content_type() {
        return finish(HttpResponse::json(
            415,
            "Unsupported Media Type",
            br#"{"error":"content-type must be application/json"}"#,
        ));
    }

    if req.has_header("transfer-encoding") {
        return finish(HttpResponse::json(
            411,
            "Length Required",
            br#"{"error":"transfer-encoding not supported"}"#,
        ));
    }

    let content_length = match req.content_length() {
        Ok(Some(len)) => len,
        Ok(None) => {
            return finish(HttpResponse::json(
                411,
                "Length Required",
                br#"{"error":"content-length required"}"#,
            ));
        }
        Err(ContentLengthError::Invalid) => {
            return finish(HttpResponse::json(
                400,
                "Bad Request",
                br#"{"error":"invalid content-length"}"#,
            ));
        }
    };

    if content_length == 0 {
        return finish(HttpResponse::json(
            400,
            "Bad Request",
            br#"{"error":"empty body"}"#,
        ));
    }

    if content_length > state.config.max_body_bytes {
        return finish(HttpResponse::json(
            413,
            "Payload Too Large",
            br#"{"error":"payload too large"}"#,
        ));
    }

    let is_gzip = match req.header("content-encoding") {
        None => false,
        Some(enc) if enc.eq_ignore_ascii_case("identity") => false,
        Some(enc) if enc.eq_ignore_ascii_case("gzip") => true,
        Some(_) => {
            return finish(HttpResponse::json(
                415,
                "Unsupported Media Type",
                br#"{"error":"unsupported content-encoding"}"#,
            ));
        }
    };

    let now_unix = state.clock.now_unix();
    let client_ip = extract_client_ip(
        peer.ip(),
        req.header("cf-connecting-ip"),
        state.config.trust_cf_header,
    );
    {
        let mut rl = state.rate_limiter.lock().unwrap();
        if let Err(retry_after) = rl.check_and_record(client_ip, now_unix) {
            return finish(
                HttpResponse::json(
                    429,
                    "Too Many Requests",
                    br#"{"error":"rate limit exceeded"}"#,
                )
                .with_header("Retry-After", retry_after.to_string()),
            );
        }
    }

    let raw_body = match read_body_within(stream, early, content_length, state.config.body_timeout)
    {
        Ok(b) => b,
        Err(ReadBodyError::TimedOut) => {
            return finish(HttpResponse::json(
                408,
                "Request Timeout",
                br#"{"error":"body timeout"}"#,
            ));
        }
        Err(ReadBodyError::Incomplete | ReadBodyError::Io(_)) => {
            return finish(HttpResponse::json(
                400,
                "Bad Request",
                br#"{"error":"incomplete body"}"#,
            ));
        }
    };

    let json_bytes = if is_gzip {
        match decompress_gzip_bounded(
            &raw_body,
            state.config.max_uncompressed_bytes,
            MAX_GZIP_RATIO,
        ) {
            Ok(bytes) => bytes,
            Err(DecompressError::TooLarge | DecompressError::RatioExceeded) => {
                return finish(HttpResponse::json(
                    413,
                    "Payload Too Large",
                    br#"{"error":"decompressed payload too large"}"#,
                ));
            }
            Err(DecompressError::InvalidGzip) => {
                return finish(HttpResponse::json(
                    400,
                    "Bad Request",
                    br#"{"error":"invalid gzip payload"}"#,
                ));
            }
        }
    } else {
        if raw_body.len() > state.config.max_uncompressed_bytes {
            return finish(HttpResponse::json(
                413,
                "Payload Too Large",
                br#"{"error":"payload too large"}"#,
            ));
        }
        raw_body
    };

    let submission: ReportSubmission = match serde_json::from_slice(&json_bytes) {
        Ok(s) => s,
        Err(_) => {
            return finish(HttpResponse::json(
                400,
                "Bad Request",
                br#"{"error":"invalid report json"}"#,
            ));
        }
    };

    if validate_submission(&submission).is_err() {
        return finish(HttpResponse::json(
            422,
            "Unprocessable Entity",
            br#"{"error":"report validation failed"}"#,
        ));
    }

    let attachments = match decode_attachments(&submission) {
        Ok(a) => a,
        Err(AttachmentError::TooLarge) => {
            return finish(HttpResponse::json(
                413,
                "Payload Too Large",
                br#"{"error":"attachment too large"}"#,
            ));
        }
        Err(AttachmentError::Invalid) => {
            return finish(HttpResponse::json(
                422,
                "Unprocessable Entity",
                br#"{"error":"invalid attachment"}"#,
            ));
        }
    };

    if state.config.pow_difficulty > 0 {
        let Some(challenge) = &submission.challenge else {
            return finish(HttpResponse::json(
                403,
                "Forbidden",
                br#"{"error":"challenge required"}"#,
            ));
        };
        if verify_challenge_payload(
            &state.ephemeral_secret,
            challenge,
            now_unix,
            CHALLENGE_TTL_SECS,
            state.config.pow_difficulty,
        )
        .is_err()
        {
            return finish(HttpResponse::json(
                403,
                "Forbidden",
                br#"{"error":"invalid challenge"}"#,
            ));
        }
        let expires_at = challenge.issued_at.saturating_add(CHALLENGE_TTL_SECS);
        let fresh = state.spent_nonces.lock().unwrap().check_and_mark(
            &challenge.nonce,
            now_unix,
            expires_at,
        );
        if !fresh {
            return finish(HttpResponse::json(
                403,
                "Forbidden",
                br#"{"error":"challenge already used"}"#,
            ));
        }
    }

    let outcome = {
        let mut storage = state.storage.lock().unwrap();
        storage.persist(&submission, &attachments, now_unix)
    };

    match outcome {
        Ok(StoreOutcome::Stored {
            report_id,
            log_line,
        }) => {
            state.log_sink.log_line(&log_line);
            let body = serde_json::to_vec(&AcceptedBody {
                report_id: &report_id,
                deduplicated: false,
            })
            .unwrap_or_else(|_| b"{}".to_vec());
            finish(HttpResponse::json(201, "Created", body))
        }
        Ok(StoreOutcome::Deduplicated {
            report_id,
            log_line,
        }) => {
            state.log_sink.log_line(&log_line);
            let body = serde_json::to_vec(&AcceptedBody {
                report_id: &report_id,
                deduplicated: true,
            })
            .unwrap_or_else(|_| b"{}".to_vec());
            finish(HttpResponse::json(202, "Accepted", body))
        }
        Err(StorageError::QuotaExceeded(_)) => finish(HttpResponse::json(
            507,
            "Insufficient Storage",
            br#"{"error":"storage full"}"#,
        )),
        Err(StorageError::Io(_)) => finish(HttpResponse::json(
            500,
            "Internal Server Error",
            br#"{"error":"storage write failed"}"#,
        )),
    }
}

enum AttachmentError {
    TooLarge,
    Invalid,
}

fn decode_attachments(sub: &ReportSubmission) -> Result<DecodedAttachments, AttachmentError> {
    let Some(att) = &sub.attachments else {
        return Ok(DecodedAttachments {
            film: None,
            screenshot: None,
        });
    };

    let film = if let Some(f) = &att.film {
        let raw = match f.encoding.as_str() {
            "base64" => base64_decode_bounded(&f.data, MAX_FILM_BYTES)
                .map_err(|_| AttachmentError::Invalid)?,
            "gzip+base64" => {
                let gz = base64_decode_bounded(&f.data, MAX_FILM_BYTES)
                    .map_err(|_| AttachmentError::Invalid)?;
                let inflated = decompress_gzip_bounded(&gz, MAX_FILM_BYTES, MAX_GZIP_RATIO)
                    .map_err(|e| match e {
                        DecompressError::TooLarge | DecompressError::RatioExceeded => {
                            AttachmentError::TooLarge
                        }
                        DecompressError::InvalidGzip => AttachmentError::Invalid,
                    })?;
                validate_film_bytes(&f.game, &inflated).map_err(|_| AttachmentError::Invalid)?;
                inflated
            }
            _ => return Err(AttachmentError::Invalid),
        };
        Some(DecodedFilm {
            game: f.game.clone(),
            bytes: raw,
        })
    } else {
        None
    };

    let screenshot = if let Some(s) = &att.screenshot {
        let bytes = base64_decode_bounded(&s.data, MAX_SCREENSHOT_BYTES)
            .map_err(|_| AttachmentError::Invalid)?;
        Some(DecodedScreenshot {
            format: s.format.clone(),
            width: s.width,
            height: s.height,
            bytes,
        })
    } else {
        None
    };

    Ok(DecodedAttachments { film, screenshot })
}
