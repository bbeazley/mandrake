use std::fmt::Write as _;

use thiserror::Error;

use super::{ChallengePayload, PowChallenge, ReportKind};
pub use crate::sha256::{Sha256, hex_encode, sha256, sha256_hex, sha256_prefix};

pub fn hmac_sha256(key: &[u8], msg: &[u8]) -> [u8; 32] {
    let mut key_block = [0u8; 64];
    if key.len() > 64 {
        let digest = sha256(key);
        key_block[..32].copy_from_slice(&digest);
    } else {
        key_block[..key.len()].copy_from_slice(key);
    }

    let mut ipad = [0x36u8; 64];
    let mut opad = [0x5cu8; 64];
    for i in 0..64 {
        ipad[i] ^= key_block[i];
        opad[i] ^= key_block[i];
    }

    let mut inner = Sha256::new();
    inner.update(&ipad);
    inner.update(msg);
    let inner_digest = inner.finalize();

    let mut outer = Sha256::new();
    outer.update(&opad);
    outer.update(&inner_digest);
    outer.finalize()
}

pub fn ct_eq(a: &[u8], b: &[u8]) -> bool {
    if a.len() != b.len() {
        return false;
    }
    let mut diff = 0u8;
    for (&x, &y) in a.iter().zip(b.iter()) {
        diff |= x ^ y;
    }
    diff == 0
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum HexDecodeError {
    #[error("hex string has odd length ({0})")]
    OddLength(usize),
    #[error("invalid hex byte 0x{0:02x}")]
    InvalidByte(u8),
}

pub fn hex_decode(input: &str) -> Result<Vec<u8>, HexDecodeError> {
    let bytes = input.as_bytes();
    if !bytes.len().is_multiple_of(2) {
        return Err(HexDecodeError::OddLength(bytes.len()));
    }
    let mut out = Vec::with_capacity(bytes.len() / 2);
    for pair in bytes.as_chunks::<2>().0 {
        let hi = hex_nibble(pair[0])?;
        let lo = hex_nibble(pair[1])?;
        out.push((hi << 4) | lo);
    }
    Ok(out)
}

fn hex_nibble(b: u8) -> Result<u8, HexDecodeError> {
    match b {
        b'0'..=b'9' => Ok(b - b'0'),
        b'a'..=b'f' => Ok(b - b'a' + 10),
        b'A'..=b'F' => Ok(b - b'A' + 10),
        _ => Err(HexDecodeError::InvalidByte(b)),
    }
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum Base64DecodeError {
    #[error("base64 length {0} is not a multiple of 4")]
    InvalidLength(usize),
    #[error("invalid base64 byte 0x{0:02x}")]
    InvalidByte(u8),
    #[error("invalid base64 padding")]
    InvalidPadding,
    #[error("decoded size {decoded} exceeds limit {limit}")]
    ExceedsLimit { decoded: usize, limit: usize },
}

const B64_ENCODE: &[u8; 64] = b"ABCDEFGHIJKLMNOPQRSTUVWXYZabcdefghijklmnopqrstuvwxyz0123456789+/";

pub fn base64_encode(input: &[u8]) -> String {
    let mut out = String::with_capacity(input.len().div_ceil(3) * 4);
    let (chunks, remainder) = input.as_chunks::<3>();
    for chunk in chunks {
        let n = ((chunk[0] as u32) << 16) | ((chunk[1] as u32) << 8) | (chunk[2] as u32);
        out.push(B64_ENCODE[((n >> 18) & 0x3f) as usize] as char);
        out.push(B64_ENCODE[((n >> 12) & 0x3f) as usize] as char);
        out.push(B64_ENCODE[((n >> 6) & 0x3f) as usize] as char);
        out.push(B64_ENCODE[(n & 0x3f) as usize] as char);
    }
    match remainder {
        [a] => {
            let n = (*a as u32) << 16;
            out.push(B64_ENCODE[((n >> 18) & 0x3f) as usize] as char);
            out.push(B64_ENCODE[((n >> 12) & 0x3f) as usize] as char);
            out.push('=');
            out.push('=');
        }
        [a, b] => {
            let n = ((*a as u32) << 16) | ((*b as u32) << 8);
            out.push(B64_ENCODE[((n >> 18) & 0x3f) as usize] as char);
            out.push(B64_ENCODE[((n >> 12) & 0x3f) as usize] as char);
            out.push(B64_ENCODE[((n >> 6) & 0x3f) as usize] as char);
            out.push('=');
        }
        _ => {}
    }
    out
}

pub fn base64_decode(input: &str) -> Result<Vec<u8>, Base64DecodeError> {
    base64_decode_bounded(input, usize::MAX)
}

pub fn base64_decode_bounded(
    input: &str,
    max_decoded: usize,
) -> Result<Vec<u8>, Base64DecodeError> {
    let bytes = input.as_bytes();
    if bytes.is_empty() {
        return Ok(Vec::new());
    }
    if !bytes.len().is_multiple_of(4) {
        return Err(Base64DecodeError::InvalidLength(bytes.len()));
    }
    let pad = if bytes.ends_with(b"==") {
        2
    } else if bytes.ends_with(b"=") {
        1
    } else {
        0
    };
    let decoded_len = (bytes.len() / 4) * 3 - pad;
    if decoded_len > max_decoded {
        return Err(Base64DecodeError::ExceedsLimit {
            decoded: decoded_len,
            limit: max_decoded,
        });
    }

    let mut out = Vec::with_capacity(decoded_len);
    let last_idx = bytes.len() / 4 - 1;
    for (idx, quad) in bytes.as_chunks::<4>().0.iter().enumerate() {
        let is_last = idx == last_idx;
        if is_last && pad == 2 {
            if quad[2] != b'=' || quad[3] != b'=' {
                return Err(Base64DecodeError::InvalidPadding);
            }
            let a = b64_val(quad[0])?;
            let b = b64_val(quad[1])?;
            if (b & 0x0f) != 0 {
                return Err(Base64DecodeError::InvalidPadding);
            }
            out.push((a << 2) | (b >> 4));
        } else if is_last && pad == 1 {
            if quad[3] != b'=' {
                return Err(Base64DecodeError::InvalidPadding);
            }
            let a = b64_val(quad[0])?;
            let b = b64_val(quad[1])?;
            let c = b64_val(quad[2])?;
            if (c & 0x03) != 0 {
                return Err(Base64DecodeError::InvalidPadding);
            }
            out.push((a << 2) | (b >> 4));
            out.push((b << 4) | (c >> 2));
        } else {
            let a = b64_val(quad[0])?;
            let b = b64_val(quad[1])?;
            let c = b64_val(quad[2])?;
            let d = b64_val(quad[3])?;
            out.push((a << 2) | (b >> 4));
            out.push((b << 4) | (c >> 2));
            out.push((c << 6) | d);
        }
    }
    Ok(out)
}

fn b64_val(b: u8) -> Result<u8, Base64DecodeError> {
    match b {
        b'A'..=b'Z' => Ok(b - b'A'),
        b'a'..=b'z' => Ok(b - b'a' + 26),
        b'0'..=b'9' => Ok(b - b'0' + 52),
        b'+' => Ok(62),
        b'/' => Ok(63),
        b'=' => Err(Base64DecodeError::InvalidPadding),
        _ => Err(Base64DecodeError::InvalidByte(b)),
    }
}

pub fn sign_challenge(secret: &[u8], nonce: &str, issued_at: u64, difficulty: u8) -> String {
    let msg = format!("{nonce}:{issued_at}:{difficulty}");
    hex_encode(&hmac_sha256(secret, msg.as_bytes()))
}

pub fn verify_challenge_mac(
    secret: &[u8],
    nonce: &str,
    issued_at: u64,
    difficulty: u8,
    mac_hex: &str,
) -> bool {
    let Ok(provided) = hex_decode(mac_hex) else {
        return false;
    };
    if provided.len() != 32 {
        return false;
    }
    let msg = format!("{nonce}:{issued_at}:{difficulty}");
    let expected = hmac_sha256(secret, msg.as_bytes());
    ct_eq(&expected, &provided)
}

pub fn has_leading_zero_bits(digest: &[u8; 32], bits: u8) -> bool {
    let full_bytes = (bits / 8) as usize;
    let rem_bits = bits % 8;
    if !digest[..full_bytes].iter().all(|&b| b == 0) {
        return false;
    }
    if rem_bits == 0 {
        return true;
    }
    (digest[full_bytes] >> (8 - rem_bits)) == 0
}

fn format_u64_stack(mut n: u64, buf: &mut [u8; 20]) -> &[u8] {
    if n == 0 {
        buf[19] = b'0';
        return &buf[19..];
    }
    let mut pos = 20;
    while n > 0 {
        pos -= 1;
        buf[pos] = b'0' + (n % 10) as u8;
        n /= 10;
    }
    &buf[pos..]
}

pub fn verify_pow_solution(nonce: &str, solution: u64, difficulty: u8) -> bool {
    let mut hasher = Sha256::new();
    hasher.update(nonce.as_bytes());
    hasher.update(b":");
    let mut num = [0u8; 20];
    hasher.update(format_u64_stack(solution, &mut num));
    has_leading_zero_bits(&hasher.finalize(), difficulty)
}

pub const MAX_CLIENT_POW_DIFFICULTY: u8 = 24;

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum PowSolveError {
    #[error("proof-of-work difficulty {difficulty} exceeds client limit {max}")]
    DifficultyTooHigh { difficulty: u8, max: u8 },
    #[error("proof-of-work search exceeded {max_iterations} iterations")]
    IterationLimitExceeded { max_iterations: u64 },
    #[error("proof-of-work search was cancelled")]
    Cancelled,
}

pub const fn default_pow_max_iterations(difficulty: u8) -> u64 {
    if difficulty == 0 {
        1
    } else if difficulty >= 60 {
        u64::MAX
    } else {
        let base = (1u64 << difficulty).saturating_mul(16);
        if base < 65_536 { 65_536 } else { base }
    }
}

pub fn solve_pow_bounded<F>(
    nonce: &str,
    difficulty: u8,
    max_difficulty: u8,
    max_iterations: u64,
    mut is_cancelled: F,
) -> Result<u64, PowSolveError>
where
    F: FnMut() -> bool,
{
    if difficulty > max_difficulty {
        return Err(PowSolveError::DifficultyTooHigh {
            difficulty,
            max: max_difficulty,
        });
    }
    if difficulty == 0 {
        return Ok(0);
    }
    let mut base = Sha256::new();
    base.update(nonce.as_bytes());
    base.update(b":");
    let mut num = [0u8; 20];
    for solution in 0..max_iterations {
        if solution & 0x3ff == 0 && is_cancelled() {
            return Err(PowSolveError::Cancelled);
        }
        let mut hasher = base.clone();
        hasher.update(format_u64_stack(solution, &mut num));
        if has_leading_zero_bits(&hasher.finalize(), difficulty) {
            return Ok(solution);
        }
    }
    Err(PowSolveError::IterationLimitExceeded { max_iterations })
}

pub fn solve_pow_checked(nonce: &str, difficulty: u8) -> Result<u64, PowSolveError> {
    solve_pow_bounded(
        nonce,
        difficulty,
        MAX_CLIENT_POW_DIFFICULTY,
        default_pow_max_iterations(difficulty.min(MAX_CLIENT_POW_DIFFICULTY)),
        || false,
    )
}

pub fn solve_pow(nonce: &str, difficulty: u8) -> u64 {
    solve_pow_checked(nonce, difficulty).expect("pow challenge difficulty within client bounds")
}

#[derive(Debug, Clone, PartialEq, Eq, Error)]
pub enum ChallengeError {
    #[error("challenge difficulty {actual} below required {required}")]
    DifficultyTooLow { actual: u8, required: u8 },
    #[error("challenge MAC verification failed")]
    InvalidMac,
    #[error("challenge expired or not yet valid")]
    Expired,
    #[error("invalid proof-of-work solution")]
    InvalidSolution,
}

pub fn verify_challenge_payload(
    secret: &[u8],
    payload: &ChallengePayload,
    now_unix: u64,
    ttl_secs: u64,
    required_difficulty: u8,
) -> Result<(), ChallengeError> {
    if payload.difficulty < required_difficulty {
        return Err(ChallengeError::DifficultyTooLow {
            actual: payload.difficulty,
            required: required_difficulty,
        });
    }
    if !verify_challenge_mac(
        secret,
        &payload.nonce,
        payload.issued_at,
        payload.difficulty,
        &payload.mac,
    ) {
        return Err(ChallengeError::InvalidMac);
    }
    if now_unix < payload.issued_at || now_unix - payload.issued_at > ttl_secs {
        return Err(ChallengeError::Expired);
    }
    if !verify_pow_solution(&payload.nonce, payload.solution, payload.difficulty) {
        return Err(ChallengeError::InvalidSolution);
    }
    Ok(())
}

impl PowChallenge {
    pub fn solve(&self) -> ChallengePayload {
        self.solve_checked()
            .expect("pow challenge difficulty within client bounds")
    }

    pub fn solve_checked(&self) -> Result<ChallengePayload, PowSolveError> {
        self.solve_bounded(
            MAX_CLIENT_POW_DIFFICULTY,
            default_pow_max_iterations(self.difficulty.min(MAX_CLIENT_POW_DIFFICULTY)),
            || false,
        )
    }

    pub fn solve_bounded<F>(
        &self,
        max_difficulty: u8,
        max_iterations: u64,
        is_cancelled: F,
    ) -> Result<ChallengePayload, PowSolveError>
    where
        F: FnMut() -> bool,
    {
        let solution = solve_pow_bounded(
            &self.nonce,
            self.difficulty,
            max_difficulty,
            max_iterations,
            is_cancelled,
        )?;
        Ok(ChallengePayload {
            nonce: self.nonce.clone(),
            issued_at: self.issued_at,
            difficulty: self.difficulty,
            mac: self.mac.clone(),
            solution,
        })
    }
}

impl ChallengePayload {
    pub fn challenge(&self) -> PowChallenge {
        PowChallenge {
            nonce: self.nonce.clone(),
            issued_at: self.issued_at,
            difficulty: self.difficulty,
            mac: self.mac.clone(),
        }
    }
}

pub fn compute_signature(
    kind: ReportKind,
    game: Option<&str>,
    location: Option<&str>,
    message: Option<&str>,
) -> String {
    let norm_game = game
        .map(str::trim)
        .filter(|s| !s.is_empty())
        .unwrap_or("unknown")
        .to_ascii_lowercase();
    let norm_loc = location.map(normalize_location).unwrap_or_default();
    let norm_msg = message.map(normalize_message).unwrap_or_default();

    let mut input = String::with_capacity(
        kind.as_str().len() + norm_game.len() + norm_loc.len() + norm_msg.len() + 3,
    );
    let _ = write!(
        input,
        "{}|{}|{}|{}",
        kind.as_str(),
        norm_game,
        norm_loc,
        norm_msg
    );
    sha256_prefix(input.as_bytes())
}

fn normalize_location(loc: &str) -> String {
    let slashed = loc.trim().replace('\\', "/");
    for marker in ["crates/", "src/", "tools/"] {
        if let Some(idx) = slashed.find(marker) {
            return slashed[idx..].to_owned();
        }
    }
    slashed
}

fn normalize_message(msg: &str) -> String {
    let mut out = String::with_capacity(msg.len());
    let bytes = msg.as_bytes();
    let mut i = 0;
    let mut prev_space = true;

    while i < bytes.len() {
        let b = bytes[i];
        if b.is_ascii_whitespace() {
            if !prev_space {
                out.push(' ');
                prev_space = true;
            }
            i += 1;
            continue;
        }
        prev_space = false;

        if b == b'0' && i + 2 < bytes.len() && (bytes[i + 1] == b'x' || bytes[i + 1] == b'X') {
            let start = i + 2;
            let mut end = start;
            while end < bytes.len() && bytes[end].is_ascii_hexdigit() {
                end += 1;
            }
            if end > start {
                out.push_str("<HEX>");
                i = end;
                continue;
            }
        }

        if b.is_ascii_digit() {
            let prev_ident = i > 0 && (bytes[i - 1].is_ascii_alphabetic() || bytes[i - 1] == b'_');
            let mut end = i;
            while end < bytes.len() && bytes[end].is_ascii_digit() {
                end += 1;
            }
            let next_ident =
                end < bytes.len() && (bytes[end].is_ascii_alphabetic() || bytes[end] == b'_');
            if !prev_ident && !next_ident {
                out.push_str("<N>");
                i = end;
                continue;
            }
            out.push_str(&msg[i..end]);
            i = end;
            continue;
        }

        let ch = msg[i..].chars().next().expect("char");
        out.push(ch);
        i += ch.len_utf8();
    }

    if out.ends_with(' ') {
        out.pop();
    }
    out
}
