use std::fmt;
use std::io::Read as _;

use flate2::read::GzDecoder;

pub const MAX_GZIP_RATIO: usize = 64;
const RATIO_FLOOR_BYTES: usize = 64 * 1024;
const READ_CHUNK_BYTES: usize = 16 * 1024;
const GZIP_MAGIC: &[u8; 2] = b"\x1f\x8b";
const MIN_GZIP_LEN: usize = 18;

#[derive(Debug, Clone, PartialEq, Eq)]
pub enum DecompressError {
    InvalidGzip,
    TooLarge,
    RatioExceeded,
}

impl fmt::Display for DecompressError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::InvalidGzip => f.write_str("invalid gzip stream"),
            Self::TooLarge => f.write_str("decompressed payload exceeds size limit"),
            Self::RatioExceeded => f.write_str("decompressed payload exceeds compression ratio"),
        }
    }
}

impl std::error::Error for DecompressError {}

pub fn decompress_gzip_bounded(
    compressed: &[u8],
    max_uncompressed: usize,
    max_ratio: usize,
) -> Result<Vec<u8>, DecompressError> {
    if compressed.len() < MIN_GZIP_LEN || !compressed.starts_with(GZIP_MAGIC) {
        return Err(DecompressError::InvalidGzip);
    }

    let ratio_cap = compressed
        .len()
        .saturating_mul(max_ratio)
        .max(RATIO_FLOOR_BYTES);
    let mut decoder = GzDecoder::new(compressed);
    let mut out = Vec::with_capacity(compressed.len().saturating_mul(2).min(max_uncompressed));
    let mut chunk = [0u8; READ_CHUNK_BYTES];

    loop {
        let n = decoder
            .read(&mut chunk)
            .map_err(|_| DecompressError::InvalidGzip)?;
        if n == 0 {
            break;
        }
        let next_len = out.len().saturating_add(n);
        if next_len > max_uncompressed {
            return Err(DecompressError::TooLarge);
        }
        if next_len > ratio_cap {
            return Err(DecompressError::RatioExceeded);
        }
        out.extend_from_slice(&chunk[..n]);
    }

    Ok(out)
}

#[cfg(test)]
mod tests {
    use std::io::Write as _;

    use flate2::Compression;
    use flate2::write::GzEncoder;

    use super::*;

    fn gzip_bytes(data: &[u8]) -> Vec<u8> {
        let mut enc = GzEncoder::new(Vec::new(), Compression::best());
        enc.write_all(data).unwrap();
        enc.finish().unwrap()
    }

    #[test]
    fn round_trips_normal_payload() {
        let src = br#"{"hello":"world","repeated":"abcdefghijklmnopqrstuvwxyz"}"#;
        let gz = gzip_bytes(src);
        let decoded = decompress_gzip_bounded(&gz, 8 * 1024 * 1024, MAX_GZIP_RATIO).unwrap();
        assert_eq!(decoded, src);
    }

    #[test]
    fn rejects_gzip_bomb_by_ratio() {
        let zeros = vec![0u8; 2 * 1024 * 1024];
        let gz = gzip_bytes(&zeros);
        assert!(gz.len() < 8 * 1024);
        assert_eq!(
            decompress_gzip_bounded(&gz, 8 * 1024 * 1024, MAX_GZIP_RATIO),
            Err(DecompressError::RatioExceeded)
        );
    }

    #[test]
    fn rejects_payload_over_max_uncompressed() {
        let mut data = Vec::with_capacity(128 * 1024);
        let mut state: u32 = 0x1234_5678;
        for _ in 0..128 * 1024 {
            state = state.wrapping_mul(1_664_525).wrapping_add(1_013_904_223);
            data.push((state >> 24) as u8);
        }
        let gz = gzip_bytes(&data);
        assert_eq!(
            decompress_gzip_bounded(&gz, 64 * 1024, MAX_GZIP_RATIO),
            Err(DecompressError::TooLarge)
        );
    }

    #[test]
    fn rejects_corrupt_or_non_gzip_bytes() {
        assert_eq!(
            decompress_gzip_bounded(b"not gzip at all", 1024, MAX_GZIP_RATIO),
            Err(DecompressError::InvalidGzip)
        );
    }
}
