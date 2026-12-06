pub mod crypto;
pub mod redact;
pub mod validate;

use std::fmt;
#[cfg(not(target_arch = "wasm32"))]
use std::path::Path;

use serde::{Deserialize, Serialize};
use thiserror::Error;

pub use crypto::{
    Base64DecodeError, ChallengeError, HexDecodeError, Sha256, base64_decode,
    base64_decode_bounded, base64_encode, compute_signature, ct_eq, has_leading_zero_bits,
    hex_decode, hex_encode, hmac_sha256, sha256, sha256_hex, sha256_prefix, sign_challenge,
    solve_pow, verify_challenge_mac, verify_challenge_payload, verify_pow_solution,
};
pub use redact::{
    RedactionContext, redact, redact_cli_args, redact_config_toml, redact_submission, redact_text,
};
pub use validate::{
    ValidationError, sanitize_log_field, validate_film_bytes, validate_screenshot_magic,
    validate_submission,
};

pub const SCHEMA_VERSION: u32 = 1;
pub const DEFAULT_REPORT_ENDPOINT: &str = "https://myth.beaz.dev/api/v1/reports";
pub const REPORT_ENDPOINT_ENV: &str = "MANDRAKE_REPORT_URL";

pub const MAX_BODY_BYTES: usize = 4 * 1024 * 1024;
pub const MAX_UNCOMPRESSED_BYTES: usize = 8 * 1024 * 1024;
pub const MAX_DESCRIPTION_BYTES: usize = 4000;
pub const MAX_CONTACT_BYTES: usize = 128;
pub const MAX_FAILURE_MESSAGE_BYTES: usize = 4096;
pub const MAX_BACKTRACE_BYTES: usize = 64 * 1024;
pub const MAX_LOG_TAIL_BYTES: usize = 128 * 1024;
pub const MAX_CONFIG_TOML_BYTES: usize = 32 * 1024;
pub const MAX_LIST_ENTRIES: usize = 64;
pub const MAX_ARCHIVE_NAME_BYTES: usize = 128;
pub const MAX_HASH_PREFIX_LEN: usize = 16;
pub const MAX_FILM_BYTES: usize = 1536 * 1024;
pub const MAX_SCREENSHOT_BYTES: usize = 1536 * 1024;
pub const CHALLENGE_TTL_SECS: u64 = 120;
pub const DEFAULT_POW_DIFFICULTY: u8 = 16;

pub const MAX_SHORT_FIELD_BYTES: usize = 256;
pub const MAX_LOCATION_BYTES: usize = 512;
pub const MAX_CLI_ARG_BYTES: usize = 512;
pub const MAX_SIGNATURE_BYTES: usize = 64;
pub const MAX_NONCE_HEX_BYTES: usize = 64;
pub const MAX_MAC_HEX_BYTES: usize = 64;

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReportKind {
    Panic,
    FatalError,
    AbnormalExit,
    Hang,
    SimStop,
    Manual,
}

impl ReportKind {
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::Panic => "panic",
            Self::FatalError => "fatal_error",
            Self::AbnormalExit => "abnormal_exit",
            Self::Hang => "hang",
            Self::SimStop => "sim_stop",
            Self::Manual => "manual",
        }
    }
}

impl fmt::Display for ReportKind {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, Copy, PartialEq, Eq, Hash, Serialize, Deserialize)]
#[serde(rename_all = "snake_case")]
pub enum ReportSurface {
    DesktopLauncher,
    DesktopStandalone,
    Web,
}

impl ReportSurface {
    pub const fn as_str(&self) -> &'static str {
        match self {
            Self::DesktopLauncher => "desktop_launcher",
            Self::DesktopStandalone => "desktop_standalone",
            Self::Web => "web",
        }
    }
}

impl fmt::Display for ReportSurface {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(self.as_str())
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PowChallenge {
    pub nonce: String,
    pub issued_at: u64,
    pub difficulty: u8,
    pub mac: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ChallengePayload {
    pub nonce: String,
    pub issued_at: u64,
    pub difficulty: u8,
    pub mac: String,
    pub solution: u64,
}

pub type PowSolution = ChallengePayload;

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct BuildInfo {
    pub version: String,
    pub commit: String,
    pub profile: String,
    pub os: String,
    pub arch: String,
    pub surface: ReportSurface,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct EnvironmentInfo {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub os_version: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gpu_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gpu_backend: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub gpu_driver: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub window_size: Option<[u32; 2]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub scale_factor: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audio_backend: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub audio_sample_rate: Option<u32>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct RenderFlags {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub water: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fire: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub fog: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub resolution_scale: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub hdr: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub vsync: Option<bool>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ArchiveDigest {
    pub name: String,
    pub size_bytes: u64,
    pub sha256_prefix: String,
}

#[derive(Debug, Clone, Default, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct SessionTelemetry {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub game: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mode: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub map_name: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub mesh_tag: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub difficulty: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub tick: Option<u32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub is_paused: Option<bool>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub game_speed: Option<f32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub camera: Option<[f32; 6]>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub graphics_preset: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub render_flags: Option<RenderFlags>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub tag_archives: Vec<ArchiveDigest>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub active_plugins: Vec<ArchiveDigest>,
    #[serde(skip_serializing_if = "Vec::is_empty")]
    pub cli_args: Vec<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct FailureInfo {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub message: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub location: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub exit_code: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub signal: Option<i32>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub backtrace: Option<String>,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct UserNote {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub description: Option<String>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub contact: Option<String>,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct FilmAttachment {
    pub game: String,
    pub encoding: String,
    pub data: String,
}

#[derive(Debug, Clone, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ScreenshotAttachment {
    pub format: String,
    pub width: u32,
    pub height: u32,
    pub encoding: String,
    pub data: String,
}

#[derive(Debug, Clone, Default, PartialEq, Eq, Serialize, Deserialize)]
#[serde(deny_unknown_fields, default)]
pub struct ReportAttachments {
    #[serde(skip_serializing_if = "Option::is_none")]
    pub film: Option<FilmAttachment>,
    #[serde(skip_serializing_if = "Option::is_none")]
    pub screenshot: Option<ScreenshotAttachment>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct ReportSubmission {
    pub schema_version: u32,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub challenge: Option<ChallengePayload>,
    pub kind: ReportKind,
    pub signature: String,
    pub build: BuildInfo,
    #[serde(default)]
    pub environment: EnvironmentInfo,
    #[serde(default)]
    pub session: SessionTelemetry,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<FailureInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub user: Option<UserNote>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log_tail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_toml: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub attachments: Option<ReportAttachments>,
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct PendingCrashReport {
    pub schema_version: u32,
    pub created_at: u64,
    pub kind: ReportKind,
    pub build: BuildInfo,
    #[serde(default)]
    pub environment: EnvironmentInfo,
    #[serde(default)]
    pub session: SessionTelemetry,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub failure: Option<FailureInfo>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub log_tail: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub config_toml: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub film_path: Option<String>,
    #[serde(default, skip_serializing_if = "Option::is_none")]
    pub screenshot_path: Option<String>,
}

impl PendingCrashReport {
    pub fn into_submission(
        self,
        user: Option<UserNote>,
        attachments: Option<ReportAttachments>,
        challenge: Option<ChallengePayload>,
    ) -> ReportSubmission {
        let signature = compute_signature(
            self.kind,
            self.session.game.as_deref(),
            self.failure.as_ref().and_then(|f| f.location.as_deref()),
            self.failure.as_ref().and_then(|f| f.message.as_deref()),
        );
        ReportSubmission {
            schema_version: SCHEMA_VERSION,
            challenge,
            kind: self.kind,
            signature,
            build: self.build,
            environment: self.environment,
            session: self.session,
            failure: self.failure,
            user,
            log_tail: self.log_tail,
            config_toml: self.config_toml,
            attachments,
        }
    }
}

#[derive(Debug, Clone, PartialEq, Serialize, Deserialize)]
#[serde(deny_unknown_fields)]
pub struct LocalReportBundle {
    pub created_at: u64,
    pub report: ReportSubmission,
}

impl LocalReportBundle {
    pub fn to_json_pretty(&self) -> Result<String, serde_json::Error> {
        serde_json::to_string_pretty(self)
    }

    pub fn from_json_str(s: &str) -> Result<Self, serde_json::Error> {
        serde_json::from_str(s)
    }
}

#[derive(Debug, Error)]
pub enum ReportIoError {
    #[error("I/O error: {0}")]
    Io(#[from] std::io::Error),
    #[error("JSON error: {0}")]
    Json(#[from] serde_json::Error),
}

pub fn resolve_report_endpoint(
    env_override: Option<&str>,
    config_override: Option<&str>,
    is_release: bool,
) -> Option<String> {
    if let Some(raw) = env_override {
        return parse_endpoint_override(raw);
    }
    if let Some(raw) = config_override {
        return parse_endpoint_override(raw);
    }
    if is_release {
        Some(DEFAULT_REPORT_ENDPOINT.to_owned())
    } else {
        None
    }
}

pub fn default_report_endpoint() -> Option<String> {
    resolve_report_endpoint_with_config(None)
}

pub fn resolve_report_endpoint_with_config(config_override: Option<&str>) -> Option<String> {
    let env_override = if cfg!(target_arch = "wasm32") {
        None
    } else {
        std::env::var(REPORT_ENDPOINT_ENV).ok()
    };
    resolve_report_endpoint(
        env_override.as_deref(),
        config_override,
        cfg!(not(debug_assertions)),
    )
}

fn parse_endpoint_override(raw: &str) -> Option<String> {
    let trimmed = raw.trim();
    if trimmed.is_empty()
        || trimmed.eq_ignore_ascii_case("off")
        || trimmed.eq_ignore_ascii_case("disabled")
        || trimmed.eq_ignore_ascii_case("none")
        || trimmed.eq_ignore_ascii_case("false")
        || trimmed == "0"
    {
        None
    } else {
        Some(trimmed.to_owned())
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub fn write_bundle(path: &Path, bundle: &LocalReportBundle) -> Result<(), ReportIoError> {
    let bytes = serde_json::to_vec_pretty(bundle)?;
    crate::desktop::write_replacing(path, bytes)?;
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
pub fn read_bundle(path: &Path) -> Result<LocalReportBundle, ReportIoError> {
    let bytes = std::fs::read(path)?;
    Ok(serde_json::from_slice(&bytes)?)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn write_pending_report(path: &Path, report: &PendingCrashReport) -> Result<(), ReportIoError> {
    let bytes = serde_json::to_vec_pretty(report)?;
    crate::desktop::write_replacing(path, bytes)?;
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
pub fn read_pending_report(path: &Path) -> Result<PendingCrashReport, ReportIoError> {
    let bytes = std::fs::read(path)?;
    Ok(serde_json::from_slice(&bytes)?)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn write_session_telemetry(
    path: &Path,
    telemetry: &SessionTelemetry,
) -> Result<(), ReportIoError> {
    let bytes = serde_json::to_vec_pretty(telemetry)?;
    crate::desktop::write_replacing(path, bytes)?;
    Ok(())
}

#[cfg(not(target_arch = "wasm32"))]
pub fn read_session_telemetry(path: &Path) -> Result<SessionTelemetry, ReportIoError> {
    let bytes = std::fs::read(path)?;
    Ok(serde_json::from_slice(&bytes)?)
}

#[cfg(test)]
mod tests {
    use super::*;

    fn sample_build() -> BuildInfo {
        BuildInfo {
            version: "0.1.0".to_owned(),
            commit: "69eb6e095".to_owned(),
            profile: "release".to_owned(),
            os: "linux".to_owned(),
            arch: "x86_64".to_owned(),
            surface: ReportSurface::DesktopLauncher,
        }
    }

    fn sample_submission() -> ReportSubmission {
        ReportSubmission {
            schema_version: SCHEMA_VERSION,
            challenge: None,
            kind: ReportKind::Panic,
            signature: compute_signature(
                ReportKind::Panic,
                Some("myth2"),
                Some("crates/mandrake-sim/src/combat.rs:412:19"),
                Some("index out of bounds: the len is 64 but the index is 64"),
            ),
            build: sample_build(),
            environment: EnvironmentInfo {
                os_version: Some("Linux 6.12".to_owned()),
                gpu_name: Some("AMD Radeon RX 7900 XTX".to_owned()),
                gpu_backend: Some("Vulkan".to_owned()),
                gpu_driver: Some("24.10.1".to_owned()),
                window_size: Some([2560, 1440]),
                scale_factor: Some(1.0),
                audio_backend: Some("alsa".to_owned()),
                audio_sample_rate: Some(48_000),
            },
            session: SessionTelemetry {
                game: Some("myth2".to_owned()),
                mode: Some("solo".to_owned()),
                map_name: Some("Willow Creek".to_owned()),
                mesh_tag: Some("02wi".to_owned()),
                difficulty: Some("normal".to_owned()),
                tick: Some(12_450),
                is_paused: Some(false),
                game_speed: Some(1.0),
                camera: Some([128.5, 94.2, 4.0, 22.0, 0.78, 0.52]),
                graphics_preset: Some("enhanced".to_owned()),
                render_flags: Some(RenderFlags {
                    water: Some("enhanced".to_owned()),
                    fire: Some("enhanced".to_owned()),
                    fog: Some("height".to_owned()),
                    resolution_scale: Some(100),
                    hdr: Some("off".to_owned()),
                    vsync: Some(true),
                }),
                tag_archives: vec![ArchiveDigest {
                    name: "small install".to_owned(),
                    size_bytes: 16_214_016,
                    sha256_prefix: "a1b2c3d4e5f6".to_owned(),
                }],
                active_plugins: vec![],
                cli_args: vec!["--game".to_owned(), "myth2".to_owned()],
            },
            failure: Some(FailureInfo {
                message: Some("index out of bounds: the len is 64 but the index is 64".to_owned()),
                location: Some("crates/mandrake-sim/src/combat.rs:412:19".to_owned()),
                exit_code: Some(101),
                signal: None,
                backtrace: Some("0: mandrake_sim::combat::step".to_owned()),
            }),
            user: Some(UserNote {
                description: Some("Crashed when throwing a bottle".to_owned()),
                contact: Some("@player_handle".to_owned()),
            }),
            log_tail: Some("INFO started".to_owned()),
            config_toml: Some("[graphics]\nwater = \"enhanced\"\n".to_owned()),
            attachments: None,
        }
    }

    fn synthetic_myth2_film() -> Vec<u8> {
        let mut bytes = vec![0u8; 64 + 2600 + 32];
        bytes[36..40].copy_from_slice(b"reco");
        bytes[44..48].copy_from_slice(&64u32.to_be_bytes());
        bytes[64..66].copy_from_slice(&3u16.to_be_bytes());
        bytes[68..72].copy_from_slice(&2600u32.to_be_bytes());
        bytes
    }

    fn synthetic_tfl_film() -> Vec<u8> {
        let mut bytes = vec![0u8; 64 + 0x724 + 16];
        bytes[0x20..0x24].copy_from_slice(b"reco");
        bytes[0x30..0x34].copy_from_slice(&64u32.to_be_bytes());
        bytes[0x3c..0x40].copy_from_slice(b"myth");
        bytes[64..66].copy_from_slice(&3u16.to_be_bytes());
        bytes[68..72].copy_from_slice(&(0x724u32).to_be_bytes());
        bytes
    }

    fn synthetic_m3_film() -> Vec<u8> {
        let mut bytes = vec![0u8; 64 + 0x13a8 + 16];
        bytes[36..40].copy_from_slice(b"reco");
        bytes[44..48].copy_from_slice(&64u32.to_be_bytes());
        bytes[60..64].copy_from_slice(b"mth2");
        bytes[64..66].copy_from_slice(&3u16.to_be_bytes());
        bytes[68..72].copy_from_slice(&(0x13a8u32).to_be_bytes());
        bytes
    }

    #[test]
    fn sha256_nist_vectors() {
        assert_eq!(
            sha256_hex(b""),
            "e3b0c44298fc1c149afbf4c8996fb92427ae41e4649b934ca495991b7852b855"
        );
        assert_eq!(
            sha256_hex(b"abc"),
            "ba7816bf8f01cfea414140de5dae2223b00361a396177a9cb410ff61f20015ad"
        );
        assert_eq!(
            sha256_hex(b"abcdbcdecdefdefgefghfghighijhijkijkljklmklmnlmnomnopnopq"),
            "248d6a61d20638b8e5c026930c3e6039a33ce45964ff2167f6ecedd419db06c1"
        );
        assert_eq!(sha256_prefix(b"abc"), "ba7816bf8f01cfea");

        let mut streaming = Sha256::new();
        for _ in 0..1000 {
            streaming.update(&[b'a'; 1000]);
        }
        assert_eq!(
            hex_encode(&streaming.finalize()),
            "cdc76e5c9914fb9281a1c7e284d73e67f1809a48a497200e046d39ccc7112cd0"
        );
    }

    #[test]
    fn hmac_sha256_rfc4231_vectors() {
        let key1 = [0x0bu8; 20];
        assert_eq!(
            hex_encode(&hmac_sha256(&key1, b"Hi There")),
            "b0344c61d8db38535ca8afceaf0bf12b881dc200c9833da726e9376c2e32cff7"
        );
        assert_eq!(
            hex_encode(&hmac_sha256(b"Jefe", b"what do ya want for nothing?")),
            "5bdcc146bf60754e6a042426089575c75a003f089d2739839dec58b964ec3843"
        );
        let key6 = [0xaau8; 131];
        assert_eq!(
            hex_encode(&hmac_sha256(
                &key6,
                b"Test Using Larger Than Block-Size Key - Hash Key First"
            )),
            "60e431591ee0b67f0d8a26aacbf5b77f8e0bc6213728c5140546040f0ee37f54"
        );
    }

    #[test]
    fn hex_and_base64_round_trip() {
        for sample in [
            &b""[..],
            &b"f"[..],
            &b"fo"[..],
            &b"foo"[..],
            &b"foob"[..],
            &b"fooba"[..],
            &b"foobar"[..],
            &[0x00, 0xff, 0x89, 0x50, 0x4e, 0x47, 0x0d, 0x0a, 0x1a, 0x0a],
        ] {
            let h = hex_encode(sample);
            assert_eq!(hex_decode(&h).unwrap(), sample);
            let b = base64_encode(sample);
            assert_eq!(base64_decode(&b).unwrap(), sample);
        }
        assert_eq!(base64_encode(b"foobar"), "Zm9vYmFy");
        assert_eq!(base64_encode(b"fooba"), "Zm9vYmE=");
        assert_eq!(base64_encode(b"foob"), "Zm9vYg==");
        assert!(base64_decode("abc").is_err());
        assert!(base64_decode("Zm9vYmE!").is_err());
        assert!(base64_decode_bounded("Zm9vYmFy", 5).is_err());
        assert!(hex_decode("abc").is_err());
        assert!(hex_decode("zz").is_err());
    }

    #[test]
    fn pow_round_trip_and_rejections() {
        let secret = b"ephemeral-server-secret-32-bytes";
        let nonce = "0123456789abcdef0123456789abcdef";
        let issued_at = 1_764_935_885;
        let difficulty = 12;
        let mac = sign_challenge(secret, nonce, issued_at, difficulty);
        assert!(verify_challenge_mac(
            secret, nonce, issued_at, difficulty, &mac
        ));
        assert!(!verify_challenge_mac(
            b"wrong-secret",
            nonce,
            issued_at,
            difficulty,
            &mac
        ));
        assert!(!verify_challenge_mac(
            secret,
            nonce,
            issued_at + 1,
            difficulty,
            &mac
        ));

        let challenge = PowChallenge {
            nonce: nonce.to_owned(),
            issued_at,
            difficulty,
            mac,
        };
        let payload = challenge.solve();
        assert!(verify_pow_solution(nonce, payload.solution, difficulty));
        assert!(
            verify_challenge_payload(secret, &payload, issued_at + 30, CHALLENGE_TTL_SECS, 12)
                .is_ok()
        );

        assert_eq!(
            verify_challenge_payload(secret, &payload, issued_at + 121, CHALLENGE_TTL_SECS, 12),
            Err(ChallengeError::Expired)
        );
        assert_eq!(
            verify_challenge_payload(secret, &payload, issued_at - 1, CHALLENGE_TTL_SECS, 12),
            Err(ChallengeError::Expired)
        );
        assert_eq!(
            verify_challenge_payload(secret, &payload, issued_at + 10, CHALLENGE_TTL_SECS, 16),
            Err(ChallengeError::DifficultyTooLow {
                actual: 12,
                required: 16
            })
        );

        let mut bad_sol = payload.clone();
        bad_sol.solution = payload.solution.wrapping_add(1);
        while verify_pow_solution(nonce, bad_sol.solution, difficulty) {
            bad_sol.solution = bad_sol.solution.wrapping_add(1);
        }
        assert_eq!(
            verify_challenge_payload(secret, &bad_sol, issued_at + 10, CHALLENGE_TTL_SECS, 12),
            Err(ChallengeError::InvalidSolution)
        );

        let mut bad_mac = payload;
        bad_mac.mac = "00".repeat(32);
        assert_eq!(
            verify_challenge_payload(secret, &bad_mac, issued_at + 10, CHALLENGE_TTL_SECS, 12),
            Err(ChallengeError::InvalidMac)
        );
    }

    #[test]
    fn schema_example_deserializes_and_rejects_unknown_fields() {
        let mut sub = sample_submission();
        let film_b64 = base64_encode(&synthetic_myth2_film());
        let png_b64 = base64_encode(b"\x89PNG\r\n\x1a\nfake-png-body");
        sub.attachments = Some(ReportAttachments {
            film: Some(FilmAttachment {
                game: "myth2".to_owned(),
                encoding: "base64".to_owned(),
                data: film_b64,
            }),
            screenshot: Some(ScreenshotAttachment {
                format: "png".to_owned(),
                width: 1920,
                height: 1080,
                encoding: "base64".to_owned(),
                data: png_b64,
            }),
        });
        assert!(validate_submission(&sub).is_ok());

        let json = serde_json::to_string(&sub).unwrap();
        let roundtrip: ReportSubmission = serde_json::from_str(&json).unwrap();
        assert_eq!(roundtrip, sub);

        let with_unknown = json.replacen('{', r#"{"sneaky_field":1,"#, 1);
        assert!(serde_json::from_str::<ReportSubmission>(&with_unknown).is_err());
    }

    #[test]
    fn validation_rejects_bad_magic_oversize_and_multiline_contact() {
        let mut sub = sample_submission();
        sub.schema_version = 2;
        assert!(matches!(
            validate_submission(&sub),
            Err(ValidationError::UnsupportedSchemaVersion(2))
        ));

        let mut sub = sample_submission();
        sub.user.as_mut().unwrap().contact = Some("alice\nbob".to_owned());
        assert!(matches!(
            validate_submission(&sub),
            Err(ValidationError::InvalidField {
                field: "user.contact",
                ..
            })
        ));

        let mut sub = sample_submission();
        sub.log_tail = Some("a".repeat(MAX_LOG_TAIL_BYTES + 1));
        assert!(matches!(
            validate_submission(&sub),
            Err(ValidationError::FieldTooLong {
                field: "log_tail",
                ..
            })
        ));

        let mut sub = sample_submission();
        sub.session.tag_archives = (0..=MAX_LIST_ENTRIES)
            .map(|i| ArchiveDigest {
                name: format!("tag-{i}"),
                size_bytes: 1,
                sha256_prefix: "abcdef01".to_owned(),
            })
            .collect();
        assert!(matches!(
            validate_submission(&sub),
            Err(ValidationError::ListTooLong {
                field: "session.tag_archives",
                ..
            })
        ));

        assert!(validate_screenshot_magic("png", b"\x89PNG\r\n\x1a\nrest").is_ok());
        assert!(validate_screenshot_magic("jpeg", b"\xff\xd8\xff\xe0rest").is_ok());
        assert!(validate_screenshot_magic("png", b"\xff\xd8\xff\xe0not-png").is_err());
        assert!(validate_screenshot_magic("gif", b"GIF89a").is_err());
        assert!(validate_screenshot_magic("png", &vec![0u8; MAX_SCREENSHOT_BYTES + 1]).is_err());

        assert!(validate_film_bytes("myth2", &synthetic_myth2_film()).is_ok());
        assert!(validate_film_bytes("tfl", &synthetic_tfl_film()).is_ok());
        assert!(validate_film_bytes("myth3", &synthetic_m3_film()).is_ok());
        assert!(validate_film_bytes("myth2", b"not a film at all").is_err());
        assert!(validate_film_bytes("tfl", &synthetic_myth2_film()).is_err());
        assert!(validate_film_bytes("myth3", &synthetic_tfl_film()).is_err());
        assert!(validate_film_bytes("myth2", &vec![0u8; MAX_FILM_BYTES + 1]).is_err());
    }

    #[test]
    fn sanitize_log_field_strips_controls_ansi_and_truncates_utf8() {
        let raw = "\x1b[31mERR\x1b[0m\r\nhello\x07\u{0085}world — café";
        assert_eq!(sanitize_log_field(raw, 160), "ERRhelloworld — café");
        assert_eq!(sanitize_log_field("café_world", 4), "café");
        assert_eq!(sanitize_log_field("\x1b]0;window title\x07ok", 20), "ok");
    }

    #[test]
    fn endpoint_resolution_matches_release_and_debug_policy() {
        assert_eq!(
            resolve_report_endpoint(None, None, true).as_deref(),
            Some(DEFAULT_REPORT_ENDPOINT)
        );
        assert_eq!(resolve_report_endpoint(None, None, false), None);
        assert_eq!(
            resolve_report_endpoint(Some("http://127.0.0.1:8082/api/v1/reports"), None, false)
                .as_deref(),
            Some("http://127.0.0.1:8082/api/v1/reports")
        );
        assert_eq!(resolve_report_endpoint(Some(""), None, true), None);
        assert_eq!(resolve_report_endpoint(Some("off"), None, true), None);
        assert_eq!(resolve_report_endpoint(Some("DISABLED"), None, true), None);
        assert_eq!(
            resolve_report_endpoint(None, Some("https://custom.example/reports"), false).as_deref(),
            Some("https://custom.example/reports")
        );
        assert_eq!(
            resolve_report_endpoint(Some("off"), Some("https://custom.example/reports"), true),
            None
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn atomic_bundle_pending_and_telemetry_round_trip() {
        let dir = std::env::temp_dir().join(format!(
            "mandrake-report-test-{}-{}",
            std::process::id(),
            1764935885u64
        ));
        let _ = std::fs::remove_dir_all(&dir);

        let bundle_path = dir.join("bundle.json");
        let bundle = LocalReportBundle {
            created_at: 1_764_935_885,
            report: sample_submission(),
        };
        write_bundle(&bundle_path, &bundle).unwrap();
        assert_eq!(read_bundle(&bundle_path).unwrap(), bundle);

        let pending_path = dir.join("pending-1764935885.json");
        let pending = PendingCrashReport {
            schema_version: SCHEMA_VERSION,
            created_at: 1_764_935_885,
            kind: ReportKind::Panic,
            build: sample_build(),
            environment: EnvironmentInfo::default(),
            session: sample_submission().session,
            failure: sample_submission().failure,
            log_tail: Some("log".to_owned()),
            config_toml: None,
            film_path: Some("recordings/LAST RECORDING".to_owned()),
            screenshot_path: None,
        };
        write_pending_report(&pending_path, &pending).unwrap();
        let read_back = read_pending_report(&pending_path).unwrap();
        assert_eq!(read_back, pending);
        let built = read_back.into_submission(None, None, None);
        assert!(validate_submission(&built).is_ok());

        let tel_path = dir.join("last-session.json");
        let tel = sample_submission().session;
        write_session_telemetry(&tel_path, &tel).unwrap();
        assert_eq!(read_session_telemetry(&tel_path).unwrap(), tel);

        let _ = std::fs::remove_dir_all(&dir);
    }

    #[test]
    fn spec_wire_json_example_deserializes() {
        let gzip_sample = base64_encode(&[
            0x1f, 0x8b, 0x08, 0x00, 0x00, 0x00, 0x00, 0x00, 0x00, 0x03, 0x03, 0x00, 0x00, 0x00,
            0x00, 0x00, 0x00, 0x00, 0x00, 0x00,
        ]);
        let png_sample = base64_encode(b"\x89PNG\r\n\x1a\n\x00\x00\x00\rIHDR");
        let raw = format!(
            r#"{{
              "schema_version": 1,
              "challenge": {{
                "nonce": "0123456789abcdef0123456789abcdef",
                "issued_at": 1764935885,
                "difficulty": 16,
                "mac": "0123456789abcdef0123456789abcdef0123456789abcdef0123456789abcdef",
                "solution": 48291
              }},
              "kind": "panic",
              "signature": "a1b2c3d4e5f60718",
              "build": {{
                "version": "0.1.0",
                "commit": "69eb6e095",
                "profile": "release",
                "os": "windows",
                "arch": "x86_64",
                "surface": "desktop_launcher"
              }},
              "environment": {{
                "os_version": "Windows 11 (26100)",
                "gpu_name": "AMD Radeon RX 7900 XTX",
                "gpu_backend": "Vulkan",
                "gpu_driver": "24.10.1",
                "window_size": [2560, 1440],
                "scale_factor": 1.0,
                "audio_backend": "wasapi",
                "audio_sample_rate": 48000
              }},
              "session": {{
                "game": "myth2",
                "mode": "solo",
                "map_name": "Willow Creek",
                "mesh_tag": "02wi",
                "difficulty": "normal",
                "tick": 12450,
                "is_paused": false,
                "game_speed": 1.0,
                "camera": [128.5, 94.2, 4.0, 22.0, 0.78, 0.52],
                "graphics_preset": "enhanced",
                "render_flags": {{
                  "water": "enhanced",
                  "fire": "enhanced",
                  "fog": "height",
                  "resolution_scale": 100,
                  "hdr": "off",
                  "vsync": true
                }},
                "tag_archives": [
                  {{ "name": "small install", "size_bytes": 16214016, "sha256_prefix": "a1b2c3d4e5f6" }}
                ],
                "active_plugins": [
                  {{ "name": "SomePlugin", "size_bytes": 4194304, "sha256_prefix": "0123456789ab" }}
                ],
                "cli_args": ["--game", "myth2", "--conf", "<CONFIG>/mandrake.toml"]
              }},
              "failure": {{
                "message": "index out of bounds: the len is 64 but the index is 64",
                "location": "crates/mandrake-sim/src/combat.rs:412:19",
                "exit_code": 101,
                "signal": null,
                "backtrace": "0: mandrake_sim::combat::..."
              }},
              "user": {{
                "description": "Game crashed right when the dwarf threw a bottle into the river.",
                "contact": "@player_handle"
              }},
              "log_tail": "2026-12-05T11:55:01Z INFO ...",
              "config_toml": "[graphics]\nwater = \"enhanced\"\n",
              "attachments": {{
                "film": {{
                  "game": "myth2",
                  "encoding": "gzip+base64",
                  "data": "{gzip_sample}"
                }},
                "screenshot": {{
                  "format": "png",
                  "width": 1920,
                  "height": 1080,
                  "encoding": "base64",
                  "data": "{png_sample}"
                }}
              }}
            }}"#
        );
        let parsed: ReportSubmission = serde_json::from_str(&raw).unwrap();
        assert_eq!(parsed.kind, ReportKind::Panic);
        assert_eq!(parsed.build.surface, ReportSurface::DesktopLauncher);
        assert!(validate_submission(&parsed).is_ok());
    }

    #[test]
    fn pow_default_16bit_and_ct_eq_and_leading_bits() {
        assert!(ct_eq(b"hello", b"hello"));
        assert!(!ct_eq(b"hello", b"hellx"));
        assert!(!ct_eq(b"hello", b"hell"));

        let mut d = [0xffu8; 32];
        assert!(has_leading_zero_bits(&d, 0));
        assert!(!has_leading_zero_bits(&d, 1));
        d[0] = 0x00;
        d[1] = 0x07;
        assert!(has_leading_zero_bits(&d, 13));
        assert!(!has_leading_zero_bits(&d, 14));

        let nonce = "feedfacecafebeef0011223344556677";
        let sol = solve_pow(nonce, DEFAULT_POW_DIFFICULTY);
        assert!(verify_pow_solution(nonce, sol, DEFAULT_POW_DIFFICULTY));
    }

    #[test]
    fn validation_edge_cases_floats_films_and_attachments() {
        let mut sub = sample_submission();
        sub.environment.scale_factor = Some(f32::NAN);
        assert!(validate_submission(&sub).is_err());

        let mut sub = sample_submission();
        sub.session.camera = Some([0.0, f32::INFINITY, 0.0, 0.0, 0.0, 0.0]);
        assert!(validate_submission(&sub).is_err());

        let mut sub = sample_submission();
        sub.session.tag_archives[0].sha256_prefix = "not-hex!".to_owned();
        assert!(validate_submission(&sub).is_err());

        let mut sub = sample_submission();
        sub.attachments = Some(ReportAttachments {
            film: Some(FilmAttachment {
                game: "myth2".to_owned(),
                encoding: "gzip+base64".to_owned(),
                data: base64_encode(b"not-a-gzip-stream-at-all"),
            }),
            screenshot: None,
        });
        assert!(validate_submission(&sub).is_err());

        let mut bare_m2 = vec![0u8; 4 + 2600];
        bare_m2[0..4].copy_from_slice(b"reco");
        bare_m2[4..6].copy_from_slice(&3u16.to_be_bytes());
        bare_m2[8..12].copy_from_slice(&2600u32.to_be_bytes());
        assert!(validate_film_bytes("myth2", &bare_m2).is_ok());

        let mut raw_m2 = vec![0u8; 2600];
        raw_m2[0..2].copy_from_slice(&2u16.to_be_bytes());
        raw_m2[4..8].copy_from_slice(&2600u32.to_be_bytes());
        assert!(validate_film_bytes("myth2", &raw_m2).is_ok());
    }
}
