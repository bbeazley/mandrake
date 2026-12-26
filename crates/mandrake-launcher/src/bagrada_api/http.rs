use std::fmt;
use std::net::IpAddr;
use std::time::Duration;

use mandrake_common::plugin_registry::{
    is_disallowed_ssrf_ip, is_loopback_host, normalize_host, parse_http_url,
};
use serde_json::{Value, json};

use crate::bagrada_api::key_store::{DeviceKey, normalize_title_slug};
use crate::bagrada_api::types::{
    ApiSession, ApprovedTitle, DEFAULT_BAGRADA_RANK_SERVER_BASE, LinkPollOutcome, LinkStart,
    MAX_INBOUND_CHAT_CHARS, MAX_INBOUND_NAME_CHARS, StatusInstance, sanitize_inbound_str,
};
use crate::net_http::{build_ssrf_safe_agent, read_bounded_response};
use crate::updater::CURRENT_VERSION;

pub const MAX_ACCOUNT_API_BYTES: u64 = 512 * 1024;
pub const DEFAULT_VERIFY_FALLBACK_URL: &str = "https://bagrada.net/link";
const DEFAULT_BAGRADA_HOST: &str = "bagrada.net";
const CONNECT_TIMEOUT: Duration = Duration::from_secs(10);
const RECV_RESPONSE_TIMEOUT: Duration = Duration::from_secs(15);
const RECV_BODY_TIMEOUT: Duration = Duration::from_secs(15);

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum AccountApiError {
    Unauthorized(String),
    Forbidden(String),
    NotFound(String),
    RateLimited(String),
    HttpStatus { status: u16, message: String },
    InvalidUrl(String),
    Transport(String),
    Decode(String),
}

impl AccountApiError {
    pub fn is_unauthorized(&self) -> bool {
        matches!(self, Self::Unauthorized(_))
    }

    fn from_status(status: u16, body: &[u8]) -> Self {
        let extracted = extract_api_error_message(body);
        match status {
            401 => Self::Unauthorized(
                extracted.unwrap_or_else(|| "Device key was rejected or revoked.".to_owned()),
            ),
            403 => Self::Forbidden(
                extracted.unwrap_or_else(|| "Access refused by Bagrada server.".to_owned()),
            ),
            404 => Self::NotFound(
                extracted
                    .unwrap_or_else(|| "Requested Bagrada API resource was not found.".to_owned()),
            ),
            429 => Self::RateLimited(extracted.unwrap_or_else(|| {
                "Too many requests; please wait a moment and try again.".to_owned()
            })),
            _ => Self::HttpStatus {
                status,
                message: extracted
                    .unwrap_or_else(|| format!("Bagrada server returned HTTP {status}.")),
            },
        }
    }
}

impl fmt::Display for AccountApiError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Unauthorized(msg)
            | Self::Forbidden(msg)
            | Self::NotFound(msg)
            | Self::RateLimited(msg)
            | Self::InvalidUrl(msg)
            | Self::Transport(msg)
            | Self::Decode(msg) => f.write_str(msg),
            Self::HttpStatus { status, message } => {
                write!(f, "Bagrada API error (HTTP {status}): {message}")
            }
        }
    }
}

impl std::error::Error for AccountApiError {}

pub fn extract_api_error_message(body: &[u8]) -> Option<String> {
    let val: Value = serde_json::from_slice(body).ok()?;
    let obj = val.as_object()?;
    for key in ["message", "error"] {
        if let Some(s) = obj.get(key).and_then(Value::as_str) {
            let clean = sanitize_inbound_str(s, MAX_INBOUND_CHAT_CHARS);
            let trimmed = clean.trim();
            if !trimmed.is_empty() {
                return Some(trimmed.to_owned());
            }
        }
    }
    None
}

pub fn normalize_rank_server_base_url(raw: &str) -> Result<(String, bool), AccountApiError> {
    let candidate = {
        let trimmed = raw.trim();
        if trimmed.is_empty() {
            DEFAULT_BAGRADA_RANK_SERVER_BASE
        } else {
            trimmed
        }
    };
    if candidate.contains('?') || candidate.contains('#') {
        return Err(AccountApiError::InvalidUrl(
            "Bagrada rank-server base URL must not include a query string or fragment.".to_owned(),
        ));
    }
    let parsed = parse_http_url(candidate).map_err(|e| {
        AccountApiError::InvalidUrl(format!("Invalid Bagrada rank-server URL: {e}"))
    })?;
    let loopback = is_loopback_host(&parsed.host);
    match parsed.scheme.as_str() {
        "https" => {
            if !loopback
                && let Ok(ip) = parsed.host.parse::<IpAddr>()
                && is_disallowed_ssrf_ip(ip)
            {
                return Err(AccountApiError::InvalidUrl(format!(
                    "Refused Bagrada rank-server URL pointing to private or reserved IP `{ip}`."
                )));
            }
        }
        "http" if loopback => {}
        _ => {
            return Err(AccountApiError::InvalidUrl(
                "Bagrada rank-server URL must use https:// (http:// is only permitted for loopback testing)."
                    .to_owned(),
            ));
        }
    }

    let mut clean = candidate.trim_end_matches('/').to_owned();
    if let Some(stripped) = clean.strip_suffix("/api/public") {
        clean = stripped.trim_end_matches('/').to_owned();
    }
    Ok((clean, loopback))
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ValidatedVerifyUrl {
    pub url: String,
    pub host: String,
    pub display_authority: String,
    pub is_default_host: bool,
}

impl ValidatedVerifyUrl {
    pub fn button_label(&self) -> String {
        if self.is_default_host {
            "Open bagrada.net/link".to_owned()
        } else {
            format!("Open Link ({})", self.display_authority)
        }
    }

    pub fn hover_tooltip(&self) -> String {
        if self.is_default_host {
            format!("Open {} in your browser", self.url)
        } else {
            format!(
                "Open verification link on {}: {}",
                self.display_authority, self.url
            )
        }
    }
}

pub fn verify_host_matches_rank_server(verify_host: &str, rank_host: &str) -> bool {
    let vh = normalize_host(verify_host);
    let rh = normalize_host(rank_host);
    if vh.is_empty() || rh.is_empty() {
        return false;
    }
    if vh == rh {
        return true;
    }
    if rh.parse::<IpAddr>().is_ok() || rh == "localhost" {
        return false;
    }
    vh.strip_suffix(&rh)
        .is_some_and(|prefix| prefix.ends_with('.') && prefix.len() > 1)
}

pub fn validate_link_verify_url(
    raw_verify_url: &str,
    configured_base_url: &str,
) -> Result<ValidatedVerifyUrl, String> {
    let (clean_base, base_is_loopback) =
        normalize_rank_server_base_url(configured_base_url).map_err(|e| e.to_string())?;
    let base_parsed =
        parse_http_url(&clean_base).map_err(|e| format!("Invalid Bagrada rank-server URL: {e}"))?;

    let candidate = {
        let trimmed = raw_verify_url.trim();
        if trimmed.is_empty() {
            if base_parsed.host == DEFAULT_BAGRADA_HOST {
                DEFAULT_VERIFY_FALLBACK_URL
            } else {
                return Err(format!(
                    "Rank server `{}` did not return a device verification URL.",
                    base_parsed.host
                ));
            }
        } else {
            trimmed
        }
    };

    let parsed_verify =
        parse_http_url(candidate).map_err(|e| format!("Refused invalid verification URL: {e}"))?;

    match parsed_verify.scheme.as_str() {
        "https" => {}
        "http" if base_is_loopback && is_loopback_host(&parsed_verify.host) => {}
        _ => {
            return Err(
                "Refused insecure http:// verification URL (https:// is required).".to_owned(),
            );
        }
    }

    if !base_is_loopback
        && let Ok(ip) = parsed_verify.host.parse::<IpAddr>()
        && is_disallowed_ssrf_ip(ip)
    {
        return Err(format!(
            "Refused verification URL pointing to private or reserved IP `{ip}`."
        ));
    }

    if !verify_host_matches_rank_server(&parsed_verify.host, &base_parsed.host) {
        return Err(format!(
            "Refused verification URL host `{}` (must match or be a subdomain of configured rank server `{}`).",
            parsed_verify.host, base_parsed.host
        ));
    }

    let default_port = if parsed_verify.scheme == "https" {
        443
    } else {
        80
    };
    let host_part = if parsed_verify.host.contains(':') {
        format!("[{}]", parsed_verify.host)
    } else {
        parsed_verify.host.clone()
    };
    let display_authority = if parsed_verify.port == default_port {
        host_part
    } else {
        format!("{host_part}:{}", parsed_verify.port)
    };
    let is_default_host = parsed_verify.scheme == "https"
        && parsed_verify.host == DEFAULT_BAGRADA_HOST
        && parsed_verify.port == 443;

    Ok(ValidatedVerifyUrl {
        url: candidate.to_owned(),
        host: parsed_verify.host,
        display_authority,
        is_default_host,
    })
}

fn build_account_agent(allow_loopback_http: bool) -> ureq::Agent {
    let ua = format!("mandrake-launcher/{CURRENT_VERSION}");
    build_ssrf_safe_agent(
        allow_loopback_http,
        CONNECT_TIMEOUT,
        RECV_RESPONSE_TIMEOUT,
        RECV_BODY_TIMEOUT,
        &ua,
    )
}

pub struct AccountClient {
    base_url: String,
    allow_loopback: bool,
    agent: ureq::Agent,
}

impl AccountClient {
    pub fn new(raw_base_url: &str) -> Result<Self, AccountApiError> {
        let (base_url, allow_loopback) = normalize_rank_server_base_url(raw_base_url)?;
        let agent = build_account_agent(allow_loopback);
        Ok(Self {
            base_url,
            allow_loopback,
            agent,
        })
    }

    pub fn base_url(&self) -> &str {
        &self.base_url
    }

    pub fn allows_loopback(&self) -> bool {
        self.allow_loopback
    }

    fn endpoint(&self, suffix: &str) -> String {
        format!("{}{suffix}", self.base_url)
    }

    pub fn list_titles(&self) -> Result<Vec<ApprovedTitle>, AccountApiError> {
        let url = self.endpoint("/api/public/api/v1/titles");
        let mut resp = self.agent.get(&url).call().map_err(|e| {
            AccountApiError::Transport(format!("Failed to fetch Bagrada titles: {e}"))
        })?;
        let status = resp.status().as_u16();
        let body = read_bounded_response(&mut resp, MAX_ACCOUNT_API_BYTES)
            .map_err(AccountApiError::Transport)?;
        if status != 200 {
            return Err(AccountApiError::from_status(status, &body));
        }
        ApprovedTitle::parse_list_json(&body).map_err(AccountApiError::Decode)
    }

    pub fn instances(&self) -> Result<Vec<StatusInstance>, AccountApiError> {
        let url = self.endpoint("/api/public/metaserver-status/v2");
        let mut resp = self.agent.get(&url).call().map_err(|e| {
            AccountApiError::Transport(format!("Failed to fetch Bagrada room status: {e}"))
        })?;
        let status = resp.status().as_u16();
        let body = read_bounded_response(&mut resp, MAX_ACCOUNT_API_BYTES)
            .map_err(AccountApiError::Transport)?;
        if status != 200 {
            return Err(AccountApiError::from_status(status, &body));
        }
        StatusInstance::parse_list_json(&body).map_err(AccountApiError::Decode)
    }

    pub fn start_link(
        &self,
        raw_title: &str,
        device_name: &str,
    ) -> Result<LinkStart, AccountApiError> {
        let title = normalize_title_slug(raw_title).map_err(AccountApiError::InvalidUrl)?;
        let clean_name = sanitize_inbound_str(device_name, 64);
        let effective_name = if clean_name.trim().is_empty() {
            "Mandrake Launcher"
        } else {
            clean_name.trim()
        };
        let payload = serde_json::to_vec(&json!({
            "title": title,
            "name": effective_name,
        }))
        .map_err(|e| AccountApiError::Decode(e.to_string()))?;

        let url = self.endpoint("/api/public/api/v1/link/start");
        let mut resp = self
            .agent
            .post(&url)
            .header("Content-Type", "application/json")
            .send(payload.as_slice())
            .map_err(|e| {
                AccountApiError::Transport(format!("Failed to start Bagrada account link: {e}"))
            })?;
        let status = resp.status().as_u16();
        let body = read_bounded_response(&mut resp, MAX_ACCOUNT_API_BYTES)
            .map_err(AccountApiError::Transport)?;
        if status != 200 {
            return Err(AccountApiError::from_status(status, &body));
        }
        let mut parsed = LinkStart::parse_json(&body).map_err(AccountApiError::Decode)?;
        if parsed.device_code.trim().is_empty() || parsed.user_code.trim().is_empty() {
            return Err(AccountApiError::Decode(
                "Bagrada link/start response was missing device_code or user_code.".to_owned(),
            ));
        }
        let validated = validate_link_verify_url(&parsed.verify_url, &self.base_url)
            .map_err(AccountApiError::InvalidUrl)?;
        parsed.verify_url = validated.url;
        Ok(parsed)
    }

    pub fn poll_link(&self, device_code: &str) -> Result<LinkPollOutcome, AccountApiError> {
        let code = device_code.trim();
        if code.is_empty() {
            return Err(AccountApiError::InvalidUrl(
                "Device code cannot be empty.".to_owned(),
            ));
        }
        let payload = serde_json::to_vec(&json!({ "device_code": code }))
            .map_err(|e| AccountApiError::Decode(e.to_string()))?;
        let url = self.endpoint("/api/public/api/v1/link/poll");
        let mut resp = self
            .agent
            .post(&url)
            .header("Content-Type", "application/json")
            .send(payload.as_slice())
            .map_err(|e| {
                AccountApiError::Transport(format!("Failed to poll Bagrada link status: {e}"))
            })?;
        let status = resp.status().as_u16();
        let body = read_bounded_response(&mut resp, MAX_ACCOUNT_API_BYTES)
            .map_err(AccountApiError::Transport)?;

        match status {
            200 => {
                let val: Value = serde_json::from_slice(&body)
                    .map_err(|e| AccountApiError::Decode(format!("Invalid link/poll JSON: {e}")))?;
                let obj = val.as_object().ok_or_else(|| {
                    AccountApiError::Decode("Invalid link/poll JSON: expected object.".to_owned())
                })?;
                let status_str = obj
                    .get("status")
                    .and_then(Value::as_str)
                    .unwrap_or("")
                    .trim();
                match status_str {
                    "pending" => Ok(LinkPollOutcome::Pending),
                    "linked" => {
                        let key = obj
                            .get("device_key")
                            .and_then(Value::as_str)
                            .unwrap_or("")
                            .trim()
                            .to_owned();
                        if key.is_empty() {
                            return Err(AccountApiError::Decode(
                                "Bagrada link/poll returned linked status without a device_key."
                                    .to_owned(),
                            ));
                        }
                        let user_id = obj.get("user_id").and_then(Value::as_u64).unwrap_or(0);
                        let device_id = obj.get("device_id").and_then(Value::as_u64).unwrap_or(0);
                        let title = obj
                            .get("title")
                            .and_then(Value::as_str)
                            .map(|s| sanitize_inbound_str(s, MAX_INBOUND_NAME_CHARS))
                            .unwrap_or_default();
                        Ok(LinkPollOutcome::Linked {
                            device_key: key,
                            user_id,
                            device_id,
                            title,
                        })
                    }
                    "expired" => Ok(LinkPollOutcome::Expired),
                    "refused" => {
                        let msg = extract_api_error_message(&body)
                            .unwrap_or_else(|| "Account link was refused.".to_owned());
                        Ok(LinkPollOutcome::Refused(msg))
                    }
                    other => Err(AccountApiError::Decode(format!(
                        "Unexpected link/poll status `{}`.",
                        sanitize_inbound_str(other, MAX_INBOUND_NAME_CHARS)
                    ))),
                }
            }
            410 => Ok(LinkPollOutcome::Expired),
            403 => Ok(LinkPollOutcome::Refused(
                extract_api_error_message(&body)
                    .unwrap_or_else(|| "Account link was refused.".to_owned()),
            )),
            _ => Err(AccountApiError::from_status(status, &body)),
        }
    }

    pub fn new_session(&self, device_key: &DeviceKey) -> Result<ApiSession, AccountApiError> {
        let url = self.endpoint("/api/public/api/v1/session");
        let auth = format!("Bearer {}", device_key.as_str());
        let mut resp = self
            .agent
            .post(&url)
            .header("Authorization", &auth)
            .send(&[] as &[u8])
            .map_err(|e| {
                AccountApiError::Transport(format!("Failed to request Bagrada session token: {e}"))
            })?;
        let status = resp.status().as_u16();
        let body = read_bounded_response(&mut resp, MAX_ACCOUNT_API_BYTES)
            .map_err(AccountApiError::Transport)?;
        if status != 200 {
            return Err(AccountApiError::from_status(status, &body));
        }
        let session = ApiSession::parse_json(&body).map_err(AccountApiError::Decode)?;
        if session.token.trim().is_empty() {
            return Err(AccountApiError::Decode(
                "Bagrada session response was missing token.".to_owned(),
            ));
        }
        Ok(session)
    }
}

pub fn default_device_install_name() -> String {
    for var in ["HOSTNAME", "COMPUTERNAME"] {
        if let Ok(val) = std::env::var(var) {
            let clean = sanitize_inbound_str(&val, 40);
            let trimmed = clean.trim();
            if !trimmed.is_empty() {
                return format!("Mandrake ({trimmed})");
            }
        }
    }
    "Mandrake Launcher".to_owned()
}
