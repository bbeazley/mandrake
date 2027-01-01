use std::io::{self, Read};
use std::net::SocketAddr;
use std::time::Duration;

use mandrake_common::plugin_registry::{ParsedUrl, resolve_redirect_url, validate_resolved_addrs};

#[derive(Debug)]
pub struct SsrfSafeResolver {
    inner: ureq::unversioned::resolver::DefaultResolver,
    allow_loopback: bool,
}

impl SsrfSafeResolver {
    pub fn new(allow_loopback: bool) -> Self {
        Self {
            inner: ureq::unversioned::resolver::DefaultResolver::default(),
            allow_loopback,
        }
    }

    pub const fn allows_loopback(&self) -> bool {
        self.allow_loopback
    }
}

impl ureq::unversioned::resolver::Resolver for SsrfSafeResolver {
    fn resolve(
        &self,
        uri: &ureq::http::Uri,
        config: &ureq::config::Config,
        timeout: ureq::unversioned::transport::NextTimeout,
    ) -> Result<ureq::unversioned::resolver::ResolvedSocketAddrs, ureq::Error> {
        let addrs = self.inner.resolve(uri, config, timeout)?;
        let slice: Vec<SocketAddr> = addrs.iter().copied().collect();
        if let Err(reason) = validate_resolved_addrs(&slice, self.allow_loopback) {
            return Err(ureq::Error::Io(io::Error::new(
                io::ErrorKind::PermissionDenied,
                reason,
            )));
        }
        Ok(addrs)
    }
}

pub fn build_ssrf_safe_agent(
    allow_loopback_http: bool,
    connect_timeout: Duration,
    recv_response_timeout: Duration,
    recv_body_timeout: Duration,
    user_agent: &str,
) -> ureq::Agent {
    build_ssrf_safe_agent_with_send_timeout(
        allow_loopback_http,
        connect_timeout,
        None,
        recv_response_timeout,
        recv_body_timeout,
        user_agent,
    )
}

pub fn build_ssrf_safe_agent_with_send_timeout(
    allow_loopback_http: bool,
    connect_timeout: Duration,
    send_body_timeout: Option<Duration>,
    recv_response_timeout: Duration,
    recv_body_timeout: Duration,
    user_agent: &str,
) -> ureq::Agent {
    let config = ureq::Agent::config_builder()
        .https_only(!allow_loopback_http)
        .http_status_as_error(false)
        .max_redirects(0)
        .timeout_connect(Some(connect_timeout))
        .timeout_send_body(send_body_timeout)
        .timeout_recv_response(Some(recv_response_timeout))
        .timeout_recv_body(Some(recv_body_timeout))
        .user_agent(user_agent)
        .build();
    ureq::Agent::with_parts(
        config,
        ureq::unversioned::transport::DefaultConnector::default(),
        SsrfSafeResolver::new(allow_loopback_http),
    )
}

pub fn call_get_with_validated_redirects(
    agent: &ureq::Agent,
    initial_url: &str,
    max_redirects: usize,
    headers: &[(&str, &str)],
    mut validate_url: impl FnMut(&str) -> Result<ParsedUrl, String>,
) -> Result<ureq::http::Response<ureq::Body>, String> {
    let mut current_url = initial_url.trim().to_owned();
    for hop in 0..=max_redirects {
        let parsed = validate_url(&current_url)?;
        let mut req = agent.get(&current_url);
        if hop == 0 {
            for &(k, v) in headers {
                req = req.header(k, v);
            }
        }
        let resp = req.call().map_err(|e| e.to_string())?;
        let status = resp.status().as_u16();
        if matches!(status, 301 | 302 | 303 | 307 | 308) {
            if hop == max_redirects {
                return Err(format!(
                    "Too many HTTP redirects (exceeded limit of {max_redirects})."
                ));
            }
            let location = resp
                .headers()
                .get("location")
                .and_then(|v| v.to_str().ok())
                .ok_or_else(|| format!("Redirect HTTP {status} missing Location header."))?;
            let next_url = resolve_redirect_url(&parsed, location).map_err(|e| e.to_string())?;
            validate_url(&next_url)?;
            drop(resp);
            current_url = next_url;
            continue;
        }
        return Ok(resp);
    }
    Err(format!(
        "Too many HTTP redirects (exceeded limit of {max_redirects})."
    ))
}

pub fn read_bounded_response(
    resp: &mut ureq::http::Response<ureq::Body>,
    max_bytes: u64,
) -> Result<Vec<u8>, String> {
    let mut out = Vec::new();
    resp.body_mut()
        .as_reader()
        .take(max_bytes + 1)
        .read_to_end(&mut out)
        .map_err(|e| format!("Failed to read HTTP response: {e}"))?;
    if out.len() as u64 > max_bytes {
        return Err(format!(
            "Server response exceeded safety limit of {max_bytes} bytes."
        ));
    }
    Ok(out)
}
