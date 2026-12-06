use thiserror::Error;

use super::crypto::base64_decode_bounded;
use super::{
    FilmAttachment, MAX_ARCHIVE_NAME_BYTES, MAX_BACKTRACE_BYTES, MAX_CLI_ARG_BYTES,
    MAX_CONFIG_TOML_BYTES, MAX_CONTACT_BYTES, MAX_DESCRIPTION_BYTES, MAX_FAILURE_MESSAGE_BYTES,
    MAX_FILM_BYTES, MAX_HASH_PREFIX_LEN, MAX_LIST_ENTRIES, MAX_LOCATION_BYTES, MAX_LOG_TAIL_BYTES,
    MAX_MAC_HEX_BYTES, MAX_NONCE_HEX_BYTES, MAX_SCREENSHOT_BYTES, MAX_SHORT_FIELD_BYTES,
    MAX_SIGNATURE_BYTES, ReportSubmission, SCHEMA_VERSION, ScreenshotAttachment,
};

const PNG_MAGIC: &[u8; 8] = b"\x89PNG\r\n\x1a\n";
const JPEG_MAGIC: &[u8; 3] = b"\xff\xd8\xff";
const GZIP_MAGIC: &[u8; 2] = b"\x1f\x8b";

const M2_TAG_HEADER_SIZE: usize = 64;
const M2_REC_HEADER_SIZE: usize = 2600;
const TFL_TAG_HEADER_SIZE: usize = 64;
const TFL_REC_HEADER_SIZE: usize = 0x724;
const M3_TAG_HEADER_SIZE: usize = 64;
const M3_REC_HEADER_SIZE: usize = 0x13a8;
const MAX_SCREENSHOT_DIM: u32 = 16_384;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ValidationError {
    #[error("unsupported schema_version {0}, expected {SCHEMA_VERSION}")]
    UnsupportedSchemaVersion(u32),
    #[error("field `{field}` exceeds max length ({actual} > {max} bytes)")]
    FieldTooLong {
        field: &'static str,
        actual: usize,
        max: usize,
    },
    #[error("list `{field}` exceeds max entries ({actual} > {max})")]
    ListTooLong {
        field: &'static str,
        actual: usize,
        max: usize,
    },
    #[error("field `{field}` is invalid: {reason}")]
    InvalidField {
        field: &'static str,
        reason: &'static str,
    },
    #[error("invalid attachment `{field}`: {reason}")]
    InvalidAttachment { field: &'static str, reason: String },
}

pub fn validate_submission(sub: &ReportSubmission) -> Result<(), ValidationError> {
    if sub.schema_version != SCHEMA_VERSION {
        return Err(ValidationError::UnsupportedSchemaVersion(
            sub.schema_version,
        ));
    }

    check_non_empty_len("signature", &sub.signature, MAX_SIGNATURE_BYTES)?;
    if !sub
        .signature
        .bytes()
        .all(|b| b.is_ascii_alphanumeric() || b == b'-' || b == b'_')
    {
        return Err(ValidationError::InvalidField {
            field: "signature",
            reason: "must contain only ASCII alphanumeric, '-', or '_' characters",
        });
    }

    if let Some(ch) = &sub.challenge {
        check_hex_field("challenge.nonce", &ch.nonce, MAX_NONCE_HEX_BYTES)?;
        check_hex_field("challenge.mac", &ch.mac, MAX_MAC_HEX_BYTES)?;
    }

    check_non_empty_len("build.version", &sub.build.version, MAX_SHORT_FIELD_BYTES)?;
    check_len("build.commit", &sub.build.commit, MAX_SHORT_FIELD_BYTES)?;
    check_len("build.profile", &sub.build.profile, MAX_SHORT_FIELD_BYTES)?;
    check_len("build.os", &sub.build.os, MAX_SHORT_FIELD_BYTES)?;
    check_len("build.arch", &sub.build.arch, MAX_SHORT_FIELD_BYTES)?;

    check_opt_len(
        "environment.os_version",
        sub.environment.os_version.as_deref(),
        MAX_SHORT_FIELD_BYTES,
    )?;
    check_opt_len(
        "environment.gpu_name",
        sub.environment.gpu_name.as_deref(),
        MAX_SHORT_FIELD_BYTES,
    )?;
    check_opt_len(
        "environment.gpu_backend",
        sub.environment.gpu_backend.as_deref(),
        MAX_SHORT_FIELD_BYTES,
    )?;
    check_opt_len(
        "environment.gpu_driver",
        sub.environment.gpu_driver.as_deref(),
        MAX_SHORT_FIELD_BYTES,
    )?;
    check_opt_len(
        "environment.audio_backend",
        sub.environment.audio_backend.as_deref(),
        MAX_SHORT_FIELD_BYTES,
    )?;
    if let Some(sf) = sub.environment.scale_factor
        && (!sf.is_finite() || sf <= 0.0)
    {
        return Err(ValidationError::InvalidField {
            field: "environment.scale_factor",
            reason: "must be finite and positive",
        });
    }

    check_opt_len(
        "session.game",
        sub.session.game.as_deref(),
        MAX_SHORT_FIELD_BYTES,
    )?;
    check_opt_len(
        "session.mode",
        sub.session.mode.as_deref(),
        MAX_SHORT_FIELD_BYTES,
    )?;
    check_opt_len(
        "session.map_name",
        sub.session.map_name.as_deref(),
        MAX_SHORT_FIELD_BYTES,
    )?;
    check_opt_len(
        "session.mesh_tag",
        sub.session.mesh_tag.as_deref(),
        MAX_SHORT_FIELD_BYTES,
    )?;
    check_opt_len(
        "session.difficulty",
        sub.session.difficulty.as_deref(),
        MAX_SHORT_FIELD_BYTES,
    )?;
    check_opt_len(
        "session.graphics_preset",
        sub.session.graphics_preset.as_deref(),
        MAX_SHORT_FIELD_BYTES,
    )?;
    if let Some(speed) = sub.session.game_speed
        && !speed.is_finite()
    {
        return Err(ValidationError::InvalidField {
            field: "session.game_speed",
            reason: "must be finite",
        });
    }
    if let Some(cam) = sub.session.camera
        && !cam.iter().all(|v| v.is_finite())
    {
        return Err(ValidationError::InvalidField {
            field: "session.camera",
            reason: "all coordinates must be finite",
        });
    }
    if let Some(rf) = &sub.session.render_flags {
        check_opt_len(
            "session.render_flags.water",
            rf.water.as_deref(),
            MAX_SHORT_FIELD_BYTES,
        )?;
        check_opt_len(
            "session.render_flags.fire",
            rf.fire.as_deref(),
            MAX_SHORT_FIELD_BYTES,
        )?;
        check_opt_len(
            "session.render_flags.fog",
            rf.fog.as_deref(),
            MAX_SHORT_FIELD_BYTES,
        )?;
        check_opt_len(
            "session.render_flags.hdr",
            rf.hdr.as_deref(),
            MAX_SHORT_FIELD_BYTES,
        )?;
    }

    validate_archive_list("session.tag_archives", &sub.session.tag_archives)?;
    validate_archive_list("session.active_plugins", &sub.session.active_plugins)?;

    if sub.session.cli_args.len() > MAX_LIST_ENTRIES {
        return Err(ValidationError::ListTooLong {
            field: "session.cli_args",
            actual: sub.session.cli_args.len(),
            max: MAX_LIST_ENTRIES,
        });
    }
    for arg in &sub.session.cli_args {
        check_len("session.cli_args[]", arg, MAX_CLI_ARG_BYTES)?;
    }

    if let Some(failure) = &sub.failure {
        check_opt_len(
            "failure.message",
            failure.message.as_deref(),
            MAX_FAILURE_MESSAGE_BYTES,
        )?;
        check_opt_len(
            "failure.location",
            failure.location.as_deref(),
            MAX_LOCATION_BYTES,
        )?;
        check_opt_len(
            "failure.backtrace",
            failure.backtrace.as_deref(),
            MAX_BACKTRACE_BYTES,
        )?;
    }

    if let Some(user) = &sub.user {
        check_opt_len(
            "user.description",
            user.description.as_deref(),
            MAX_DESCRIPTION_BYTES,
        )?;
        if let Some(contact) = user.contact.as_deref() {
            check_len("user.contact", contact, MAX_CONTACT_BYTES)?;
            if contact
                .chars()
                .any(|c| matches!(c, '\r' | '\n' | '\u{0085}' | '\u{2028}' | '\u{2029}'))
            {
                return Err(ValidationError::InvalidField {
                    field: "user.contact",
                    reason: "must be a single line",
                });
            }
        }
    }

    check_opt_len("log_tail", sub.log_tail.as_deref(), MAX_LOG_TAIL_BYTES)?;
    check_opt_len(
        "config_toml",
        sub.config_toml.as_deref(),
        MAX_CONFIG_TOML_BYTES,
    )?;

    if let Some(att) = &sub.attachments {
        if let Some(film) = &att.film {
            validate_film_attachment(film)?;
        }
        if let Some(shot) = &att.screenshot {
            validate_screenshot_attachment(shot)?;
        }
    }

    Ok(())
}

fn validate_archive_list(
    field: &'static str,
    list: &[super::ArchiveDigest],
) -> Result<(), ValidationError> {
    if list.len() > MAX_LIST_ENTRIES {
        return Err(ValidationError::ListTooLong {
            field,
            actual: list.len(),
            max: MAX_LIST_ENTRIES,
        });
    }
    for entry in list {
        check_len(field, &entry.name, MAX_ARCHIVE_NAME_BYTES)?;
        if entry.sha256_prefix.len() > MAX_HASH_PREFIX_LEN {
            return Err(ValidationError::FieldTooLong {
                field,
                actual: entry.sha256_prefix.len(),
                max: MAX_HASH_PREFIX_LEN,
            });
        }
        if !entry.sha256_prefix.bytes().all(|b| b.is_ascii_hexdigit()) {
            return Err(ValidationError::InvalidField {
                field,
                reason: "sha256_prefix must be ASCII hex",
            });
        }
    }
    Ok(())
}

fn validate_screenshot_attachment(shot: &ScreenshotAttachment) -> Result<(), ValidationError> {
    if shot.encoding != "base64" {
        return Err(ValidationError::InvalidAttachment {
            field: "attachments.screenshot",
            reason: format!("unsupported encoding `{}`", shot.encoding),
        });
    }
    if shot.width == 0
        || shot.height == 0
        || shot.width > MAX_SCREENSHOT_DIM
        || shot.height > MAX_SCREENSHOT_DIM
    {
        return Err(ValidationError::InvalidAttachment {
            field: "attachments.screenshot",
            reason: format!("invalid dimensions {}x{}", shot.width, shot.height),
        });
    }
    let decoded = base64_decode_bounded(&shot.data, MAX_SCREENSHOT_BYTES).map_err(|e| {
        ValidationError::InvalidAttachment {
            field: "attachments.screenshot",
            reason: e.to_string(),
        }
    })?;
    validate_screenshot_magic(&shot.format, &decoded)
}

fn validate_film_attachment(film: &FilmAttachment) -> Result<(), ValidationError> {
    if !matches!(film.game.as_str(), "myth2" | "tfl" | "myth3") {
        return Err(ValidationError::InvalidAttachment {
            field: "attachments.film",
            reason: format!("unsupported game `{}`", film.game),
        });
    }
    match film.encoding.as_str() {
        "base64" => {
            let decoded = base64_decode_bounded(&film.data, MAX_FILM_BYTES).map_err(|e| {
                ValidationError::InvalidAttachment {
                    field: "attachments.film",
                    reason: e.to_string(),
                }
            })?;
            validate_film_bytes(&film.game, &decoded)
        }
        "gzip+base64" => {
            let decoded = base64_decode_bounded(&film.data, MAX_FILM_BYTES).map_err(|e| {
                ValidationError::InvalidAttachment {
                    field: "attachments.film",
                    reason: e.to_string(),
                }
            })?;
            if decoded.len() < 18 || !decoded.starts_with(GZIP_MAGIC) {
                return Err(ValidationError::InvalidAttachment {
                    field: "attachments.film",
                    reason: "invalid gzip header".to_owned(),
                });
            }
            Ok(())
        }
        other => Err(ValidationError::InvalidAttachment {
            field: "attachments.film",
            reason: format!("unsupported encoding `{other}`"),
        }),
    }
}

pub fn validate_screenshot_magic(format: &str, decoded: &[u8]) -> Result<(), ValidationError> {
    if decoded.is_empty() {
        return Err(ValidationError::InvalidAttachment {
            field: "attachments.screenshot",
            reason: "empty payload".to_owned(),
        });
    }
    if decoded.len() > MAX_SCREENSHOT_BYTES {
        return Err(ValidationError::InvalidAttachment {
            field: "attachments.screenshot",
            reason: format!(
                "size {} exceeds limit {MAX_SCREENSHOT_BYTES}",
                decoded.len()
            ),
        });
    }
    match format {
        "png" => {
            if !decoded.starts_with(PNG_MAGIC) {
                return Err(ValidationError::InvalidAttachment {
                    field: "attachments.screenshot",
                    reason: "missing PNG magic header".to_owned(),
                });
            }
            Ok(())
        }
        "jpeg" => {
            if !decoded.starts_with(JPEG_MAGIC) {
                return Err(ValidationError::InvalidAttachment {
                    field: "attachments.screenshot",
                    reason: "missing JPEG magic header".to_owned(),
                });
            }
            Ok(())
        }
        other => Err(ValidationError::InvalidAttachment {
            field: "attachments.screenshot",
            reason: format!("unsupported format `{other}`"),
        }),
    }
}

pub fn validate_film_bytes(game: &str, decoded: &[u8]) -> Result<(), ValidationError> {
    if decoded.is_empty() {
        return Err(ValidationError::InvalidAttachment {
            field: "attachments.film",
            reason: "empty film payload".to_owned(),
        });
    }
    if decoded.len() > MAX_FILM_BYTES {
        return Err(ValidationError::InvalidAttachment {
            field: "attachments.film",
            reason: format!("film size {} exceeds limit {MAX_FILM_BYTES}", decoded.len()),
        });
    }
    match game {
        "myth2" => validate_myth2_film(decoded),
        "tfl" => validate_tfl_film(decoded),
        "myth3" => validate_m3_film(decoded),
        other => Err(ValidationError::InvalidAttachment {
            field: "attachments.film",
            reason: format!("unsupported film game `{other}`"),
        }),
    }
}

fn be_u16(buf: &[u8], off: usize) -> u16 {
    u16::from_be_bytes([buf[off], buf[off + 1]])
}

fn be_u32(buf: &[u8], off: usize) -> u32 {
    u32::from_be_bytes([buf[off], buf[off + 1], buf[off + 2], buf[off + 3]])
}

fn validate_myth2_film(bytes: &[u8]) -> Result<(), ValidationError> {
    if bytes.len() < M2_TAG_HEADER_SIZE {
        return Err(ValidationError::InvalidAttachment {
            field: "attachments.film",
            reason: "Myth II film shorter than tag header".to_owned(),
        });
    }
    let data_offset = match bytes.get(36..40) {
        Some(b"reco" | b"save") => (be_u32(bytes, 44) as usize).max(M2_TAG_HEADER_SIZE),
        _ if bytes.starts_with(b"reco") => 4,
        _ => {
            let ver = be_u16(bytes, 0);
            if !(1..=3).contains(&ver) {
                return Err(ValidationError::InvalidAttachment {
                    field: "attachments.film",
                    reason: "missing Myth II recording header".to_owned(),
                });
            }
            0
        }
    };
    let Some(hdr) = bytes
        .get(data_offset..)
        .filter(|s| s.len() >= M2_REC_HEADER_SIZE)
    else {
        return Err(ValidationError::InvalidAttachment {
            field: "attachments.film",
            reason: "Myth II film truncated inside recording header".to_owned(),
        });
    };
    let version = be_u16(hdr, 0);
    if version > 3 {
        return Err(ValidationError::InvalidAttachment {
            field: "attachments.film",
            reason: format!("unsupported Myth II film version {version}"),
        });
    }
    let commands_offset = be_u32(hdr, 4) as usize;
    if commands_offset < M2_REC_HEADER_SIZE
        || data_offset
            .checked_add(commands_offset)
            .is_none_or(|end| end > bytes.len())
    {
        return Err(ValidationError::InvalidAttachment {
            field: "attachments.film",
            reason: "Myth II film commands_offset out of bounds".to_owned(),
        });
    }
    Ok(())
}

fn validate_tfl_film(bytes: &[u8]) -> Result<(), ValidationError> {
    if bytes.len() < TFL_TAG_HEADER_SIZE
        || &bytes[0x20..0x24] != b"reco"
        || &bytes[0x3c..0x40] != b"myth"
    {
        return Err(ValidationError::InvalidAttachment {
            field: "attachments.film",
            reason: "missing TFL reco/myth tag header".to_owned(),
        });
    }
    let data_offset = be_u32(bytes, 0x30) as usize;
    let Some(hdr) = bytes
        .get(data_offset..)
        .filter(|s| s.len() >= TFL_REC_HEADER_SIZE)
    else {
        return Err(ValidationError::InvalidAttachment {
            field: "attachments.film",
            reason: "TFL film truncated inside recording header".to_owned(),
        });
    };
    let version = be_u16(hdr, 0);
    if version != 3 {
        return Err(ValidationError::InvalidAttachment {
            field: "attachments.film",
            reason: format!("unsupported TFL film version {version}"),
        });
    }
    let commands_offset = be_u32(hdr, 4) as usize;
    if commands_offset < TFL_REC_HEADER_SIZE
        || data_offset
            .checked_add(commands_offset)
            .is_none_or(|end| end > bytes.len())
    {
        return Err(ValidationError::InvalidAttachment {
            field: "attachments.film",
            reason: "TFL film commands_offset out of bounds".to_owned(),
        });
    }
    Ok(())
}

fn validate_m3_film(bytes: &[u8]) -> Result<(), ValidationError> {
    if bytes.len() < M3_TAG_HEADER_SIZE
        || (&bytes[36..40] != b"reco" && &bytes[36..40] != b"save")
        || &bytes[60..64] != b"mth2"
    {
        return Err(ValidationError::InvalidAttachment {
            field: "attachments.film",
            reason: "missing Myth III reco/mth2 tag header".to_owned(),
        });
    }
    let data_offset = (be_u32(bytes, 44) as usize).max(M3_TAG_HEADER_SIZE);
    let Some(hdr) = bytes
        .get(data_offset..)
        .filter(|s| s.len() >= M3_REC_HEADER_SIZE)
    else {
        return Err(ValidationError::InvalidAttachment {
            field: "attachments.film",
            reason: "Myth III film truncated inside recording header".to_owned(),
        });
    };
    let version = be_u16(hdr, 0);
    if version != 3 {
        return Err(ValidationError::InvalidAttachment {
            field: "attachments.film",
            reason: format!("unsupported Myth III film version {version}"),
        });
    }
    let commands_offset = be_u32(hdr, 4) as usize;
    if commands_offset < M3_REC_HEADER_SIZE
        || data_offset
            .checked_add(commands_offset)
            .is_none_or(|end| end > bytes.len())
    {
        return Err(ValidationError::InvalidAttachment {
            field: "attachments.film",
            reason: "Myth III film commands_offset out of bounds".to_owned(),
        });
    }
    Ok(())
}

pub fn sanitize_log_field(input: &str, max_chars: usize) -> String {
    let mut out = String::with_capacity(input.len().min(max_chars.saturating_mul(4)));
    let bytes = input.as_bytes();
    let mut i = 0;
    let mut count = 0;

    while i < bytes.len() && count < max_chars {
        if bytes[i] == 0x1b {
            i = skip_ansi_escape(bytes, i);
            continue;
        }
        let ch = input[i..].chars().next().expect("char");
        i += ch.len_utf8();
        if is_disallowed_control(ch) {
            continue;
        }
        out.push(ch);
        count += 1;
    }

    out
}

fn skip_ansi_escape(bytes: &[u8], start: usize) -> usize {
    let next = start + 1;
    if next >= bytes.len() {
        return bytes.len();
    }
    match bytes[next] {
        b'[' => {
            let mut i = next + 1;
            while i < bytes.len() {
                let b = bytes[i];
                i += 1;
                if (0x40..=0x7e).contains(&b) {
                    break;
                }
            }
            i
        }
        b']' => {
            let mut i = next + 1;
            while i < bytes.len() {
                if bytes[i] == 0x07 {
                    return i + 1;
                }
                if bytes[i] == 0x1b && i + 1 < bytes.len() && bytes[i + 1] == b'\\' {
                    return i + 2;
                }
                i += 1;
            }
            i
        }
        0x40..=0x7e => next + 1,
        _ => next,
    }
}

fn is_disallowed_control(ch: char) -> bool {
    let cp = ch as u32;
    cp <= 0x1f || cp == 0x7f || (0x80..=0x9f).contains(&cp)
}

fn check_len(field: &'static str, value: &str, max: usize) -> Result<(), ValidationError> {
    if value.len() > max {
        return Err(ValidationError::FieldTooLong {
            field,
            actual: value.len(),
            max,
        });
    }
    Ok(())
}

fn check_non_empty_len(
    field: &'static str,
    value: &str,
    max: usize,
) -> Result<(), ValidationError> {
    if value.is_empty() {
        return Err(ValidationError::InvalidField {
            field,
            reason: "must not be empty",
        });
    }
    check_len(field, value, max)
}

fn check_opt_len(
    field: &'static str,
    value: Option<&str>,
    max: usize,
) -> Result<(), ValidationError> {
    if let Some(v) = value {
        check_len(field, v, max)?;
    }
    Ok(())
}

fn check_hex_field(field: &'static str, value: &str, max: usize) -> Result<(), ValidationError> {
    check_non_empty_len(field, value, max)?;
    if !value.len().is_multiple_of(2) || !value.bytes().all(|b| b.is_ascii_hexdigit()) {
        return Err(ValidationError::InvalidField {
            field,
            reason: "must be even-length ASCII hex",
        });
    }
    Ok(())
}
