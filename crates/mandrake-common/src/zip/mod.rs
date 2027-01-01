mod deflate;
#[cfg(test)]
mod tests;

use std::fmt;
#[cfg(not(target_arch = "wasm32"))]
use std::fs::File;
use std::io::{self, Read, Seek, SeekFrom, Write};
#[cfg(not(target_arch = "wasm32"))]
use std::path::Path;

pub use deflate::crc32;
use deflate::{Crc32, inflate_deflate};

const EOCD_SIGNATURE: u32 = 0x0605_4b50;
const CD_HEADER_SIGNATURE: u32 = 0x0201_4b50;
const LOCAL_HEADER_SIGNATURE: u32 = 0x0403_4b50;
const ZIP64_EOCD_LOCATOR_SIGNATURE: u32 = 0x0706_4b50;

const EOCD_MIN_SIZE: usize = 22;
const EOCD_MAX_COMMENT: usize = 65_535;
const ZIP64_LOCATOR_SIZE: u64 = 20;
const CD_HEADER_MIN_SIZE: usize = 46;
const LOCAL_HEADER_MIN_SIZE: usize = 30;

const FLAG_ENCRYPTED: u16 = 0x0001;
const UNIX_FILE_TYPE_MASK: u32 = 0o170000;
const UNIX_SYMLINK_TYPE: u32 = 0o120000;

pub const METHOD_STORED: u16 = 0;
pub const METHOD_DEFLATE: u16 = 8;
pub const METHOD_DEFLATE64: u16 = 9;

pub const DEFAULT_MAX_ENTRIES: usize = 256;
pub const DEFAULT_MAX_CENTRAL_DIR_BYTES: u64 = 16 * 1024 * 1024;
pub const DEFAULT_MAX_ENTRY_BYTES: u64 = 512 * 1024 * 1024;
pub const DEFAULT_MAX_TOTAL_BYTES: u64 = 1024 * 1024 * 1024;
pub const DEFAULT_RATIO_GUARD_THRESHOLD_BYTES: u64 = 16 * 1024 * 1024;
pub const DEFAULT_MAX_EXPANSION_RATIO: u64 = 100;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ZipLimits {
    pub max_entries: usize,
    pub max_central_dir_bytes: u64,
    pub max_entry_bytes: u64,
    pub max_total_bytes: u64,
    pub ratio_threshold_bytes: u64,
    pub max_expansion_ratio: u64,
}

impl Default for ZipLimits {
    fn default() -> Self {
        Self {
            max_entries: DEFAULT_MAX_ENTRIES,
            max_central_dir_bytes: DEFAULT_MAX_CENTRAL_DIR_BYTES,
            max_entry_bytes: DEFAULT_MAX_ENTRY_BYTES,
            max_total_bytes: DEFAULT_MAX_TOTAL_BYTES,
            ratio_threshold_bytes: DEFAULT_RATIO_GUARD_THRESHOLD_BYTES,
            max_expansion_ratio: DEFAULT_MAX_EXPANSION_RATIO,
        }
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub enum ZipError {
    Io(String),
    InvalidArchive(String),
    Zip64Unsupported,
    EncryptedEntry(String),
    SymlinkEntry(String),
    UnsupportedCompression {
        name: String,
        method: u16,
    },
    UnsafePath(String),
    TooManyEntries {
        count: usize,
        max: usize,
    },
    EntryTooLarge {
        name: String,
        size: u64,
        max: u64,
    },
    TotalTooLarge {
        total: u64,
        max: u64,
    },
    SuspiciousRatio {
        name: String,
        compressed: u64,
        uncompressed: u64,
    },
    CrcMismatch {
        name: String,
        expected: u32,
        actual: u32,
    },
    SizeMismatch {
        name: String,
        expected: u64,
        actual: u64,
    },
}

impl fmt::Display for ZipError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        match self {
            Self::Io(msg) => write!(f, "I/O error reading ZIP archive: {msg}"),
            Self::InvalidArchive(msg) => write!(f, "Invalid ZIP archive: {msg}"),
            Self::Zip64Unsupported => write!(
                f,
                "ZIP64 archives are not supported. Re-pack as a standard ZIP or extract manually."
            ),
            Self::EncryptedEntry(name) => write!(
                f,
                "Encrypted ZIP entry `{name}` is not supported. Extract the archive manually first."
            ),
            Self::SymlinkEntry(name) => {
                write!(f, "Symbolic link ZIP entry `{name}` is not allowed.")
            }
            Self::UnsupportedCompression { name, method } => {
                if *method == METHOD_DEFLATE64 {
                    write!(
                        f,
                        "ZIP entry `{name}` uses Deflate64 compression, which is not supported. Re-pack with standard Deflate or Store."
                    )
                } else {
                    write!(
                        f,
                        "ZIP entry `{name}` uses unsupported compression method {method} (only Store and Deflate are supported)."
                    )
                }
            }
            Self::UnsafePath(path) => write!(f, "Refused unsafe archive entry path `{path}`"),
            Self::TooManyEntries { count, max } => write!(
                f,
                "ZIP archive contains too many entries ({count}; maximum is {max})"
            ),
            Self::EntryTooLarge { name, size, max } => write!(
                f,
                "ZIP entry `{name}` exceeds maximum allowed size ({size} bytes > {max} bytes)"
            ),
            Self::TotalTooLarge { total, max } => write!(
                f,
                "ZIP archive uncompressed total exceeds limit ({total} bytes > {max} bytes)"
            ),
            Self::SuspiciousRatio {
                name,
                compressed,
                uncompressed,
            } => write!(
                f,
                "ZIP entry `{name}` rejected due to excessive compression ratio ({uncompressed} bytes from {compressed} compressed bytes)"
            ),
            Self::CrcMismatch {
                name,
                expected,
                actual,
            } => write!(
                f,
                "CRC-32 mismatch for ZIP entry `{name}` (expected 0x{expected:08x}, got 0x{actual:08x})"
            ),
            Self::SizeMismatch {
                name,
                expected,
                actual,
            } => write!(
                f,
                "Uncompressed size mismatch for ZIP entry `{name}` (expected {expected} bytes, got {actual} bytes)"
            ),
        }
    }
}

impl std::error::Error for ZipError {}

impl From<io::Error> for ZipError {
    fn from(err: io::Error) -> Self {
        Self::Io(err.to_string())
    }
}

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct ZipEntryInfo {
    pub normalized_path: String,
    pub file_name: String,
    pub compression_method: u16,
    pub crc32: u32,
    pub compressed_size: u64,
    pub uncompressed_size: u64,
    pub local_header_offset: u64,
    pub flags: u16,
}

pub struct ZipArchiveReader<R: Read + Seek> {
    reader: R,
    file_len: u64,
    limits: ZipLimits,
    entries: Vec<ZipEntryInfo>,
}

#[cfg(not(target_arch = "wasm32"))]
impl ZipArchiveReader<File> {
    pub fn open(path: &Path) -> Result<Self, ZipError> {
        Self::open_with_limits(path, ZipLimits::default())
    }

    pub fn open_with_limits(path: &Path, limits: ZipLimits) -> Result<Self, ZipError> {
        let file = File::open(path)?;
        Self::from_reader_with_limits(file, limits)
    }
}

impl<R: Read + Seek> ZipArchiveReader<R> {
    pub fn from_reader(reader: R) -> Result<Self, ZipError> {
        Self::from_reader_with_limits(reader, ZipLimits::default())
    }

    pub fn from_reader_with_limits(mut reader: R, limits: ZipLimits) -> Result<Self, ZipError> {
        let file_len = reader.seek(SeekFrom::End(0))?;
        if file_len < EOCD_MIN_SIZE as u64 {
            return Err(ZipError::InvalidArchive(
                "file is shorter than a ZIP end-of-central-directory record".to_owned(),
            ));
        }

        let eocd = locate_eocd(&mut reader, file_len)?;
        if eocd.disk_num == u16::MAX
            || eocd.cd_disk == u16::MAX
            || eocd.disk_entries == u16::MAX
            || eocd.total_entries == u16::MAX
            || eocd.cd_size == u32::MAX
            || eocd.cd_offset == u32::MAX
        {
            return Err(ZipError::Zip64Unsupported);
        }

        if has_zip64_locator(&mut reader, eocd.offset)? {
            return Err(ZipError::Zip64Unsupported);
        }

        if eocd.disk_num != 0 || eocd.cd_disk != 0 || eocd.disk_entries != eocd.total_entries {
            return Err(ZipError::InvalidArchive(
                "multi-disk ZIP archives are not supported".to_owned(),
            ));
        }

        let cd_offset = u64::from(eocd.cd_offset);
        let cd_size = u64::from(eocd.cd_size);
        if cd_offset
            .checked_add(cd_size)
            .is_none_or(|end| end > eocd.offset)
        {
            return Err(ZipError::InvalidArchive(
                "central directory extends beyond end-of-central-directory record".to_owned(),
            ));
        }

        let raw_cap = limits.max_entries.saturating_mul(4).max(1024);
        if usize::from(eocd.total_entries) > raw_cap {
            return Err(ZipError::TooManyEntries {
                count: usize::from(eocd.total_entries),
                max: limits.max_entries,
            });
        }

        if cd_size > limits.max_central_dir_bytes {
            return Err(ZipError::InvalidArchive(format!(
                "central directory size ({cd_size} bytes) exceeds limit ({} bytes)",
                limits.max_central_dir_bytes
            )));
        }

        reader.seek(SeekFrom::Start(cd_offset))?;
        let mut cd_buf = vec![0u8; cd_size as usize];
        reader.read_exact(&mut cd_buf)?;

        let mut cursor = 0usize;
        let mut entries = Vec::new();
        let mut total_uncompressed: u64 = 0;

        for _ in 0..eocd.total_entries {
            if cursor + CD_HEADER_MIN_SIZE > cd_buf.len() {
                return Err(ZipError::InvalidArchive(
                    "truncated central directory entry".to_owned(),
                ));
            }
            let sig = read_u32_le(&cd_buf, cursor);
            if sig != CD_HEADER_SIGNATURE {
                return Err(ZipError::InvalidArchive(
                    "invalid central directory header signature".to_owned(),
                ));
            }

            let version_made_by_os = cd_buf[cursor + 5];
            let flags = read_u16_le(&cd_buf, cursor + 8);
            let compression_method = read_u16_le(&cd_buf, cursor + 10);
            let crc32 = read_u32_le(&cd_buf, cursor + 16);
            let comp_size_u32 = read_u32_le(&cd_buf, cursor + 20);
            let uncomp_size_u32 = read_u32_le(&cd_buf, cursor + 24);
            let name_len = usize::from(read_u16_le(&cd_buf, cursor + 28));
            let extra_len = usize::from(read_u16_le(&cd_buf, cursor + 30));
            let comment_len = usize::from(read_u16_le(&cd_buf, cursor + 32));
            let external_attrs = read_u32_le(&cd_buf, cursor + 38);
            let local_header_offset_u32 = read_u32_le(&cd_buf, cursor + 42);

            let var_end = cursor + CD_HEADER_MIN_SIZE + name_len + extra_len + comment_len;
            if var_end > cd_buf.len() {
                return Err(ZipError::InvalidArchive(
                    "central directory entry variable fields exceed directory bounds".to_owned(),
                ));
            }

            let name_bytes =
                &cd_buf[cursor + CD_HEADER_MIN_SIZE..cursor + CD_HEADER_MIN_SIZE + name_len];
            cursor = var_end;

            if comp_size_u32 == u32::MAX
                || uncomp_size_u32 == u32::MAX
                || local_header_offset_u32 == u32::MAX
            {
                return Err(ZipError::Zip64Unsupported);
            }

            let is_unix_made = matches!(version_made_by_os, 3 | 19);
            if is_unix_made && ((external_attrs >> 16) & UNIX_FILE_TYPE_MASK) == UNIX_SYMLINK_TYPE {
                return Err(ZipError::SymlinkEntry(
                    String::from_utf8_lossy(name_bytes).into_owned(),
                ));
            }

            let Some((normalized_path, file_name)) = sanitize_zip_entry_path(name_bytes)? else {
                continue;
            };

            if entries.len() >= limits.max_entries {
                return Err(ZipError::TooManyEntries {
                    count: entries.len() + 1,
                    max: limits.max_entries,
                });
            }

            if (flags & FLAG_ENCRYPTED) != 0 {
                return Err(ZipError::EncryptedEntry(normalized_path));
            }

            if compression_method != METHOD_STORED && compression_method != METHOD_DEFLATE {
                return Err(ZipError::UnsupportedCompression {
                    name: normalized_path,
                    method: compression_method,
                });
            }

            let compressed_size = u64::from(comp_size_u32);
            let uncompressed_size = u64::from(uncomp_size_u32);
            let local_header_offset = u64::from(local_header_offset_u32);

            if compression_method == METHOD_STORED && compressed_size != uncompressed_size {
                return Err(ZipError::InvalidArchive(format!(
                    "stored entry `{normalized_path}` has mismatched compressed/uncompressed sizes"
                )));
            }

            if uncompressed_size > limits.max_entry_bytes {
                return Err(ZipError::EntryTooLarge {
                    name: normalized_path,
                    size: uncompressed_size,
                    max: limits.max_entry_bytes,
                });
            }

            total_uncompressed = total_uncompressed.checked_add(uncompressed_size).ok_or(
                ZipError::TotalTooLarge {
                    total: u64::MAX,
                    max: limits.max_total_bytes,
                },
            )?;
            if total_uncompressed > limits.max_total_bytes {
                return Err(ZipError::TotalTooLarge {
                    total: total_uncompressed,
                    max: limits.max_total_bytes,
                });
            }

            if local_header_offset >= cd_offset {
                return Err(ZipError::InvalidArchive(format!(
                    "local file header offset for `{normalized_path}` is out of bounds"
                )));
            }

            entries.push(ZipEntryInfo {
                normalized_path,
                file_name,
                compression_method,
                crc32,
                compressed_size,
                uncompressed_size,
                local_header_offset,
                flags,
            });
        }

        Ok(Self {
            reader,
            file_len,
            limits,
            entries,
        })
    }

    pub fn entries(&self) -> &[ZipEntryInfo] {
        &self.entries
    }

    pub fn extract_to_vec(&mut self, index: usize) -> Result<Vec<u8>, ZipError> {
        let entry = self
            .entries
            .get(index)
            .ok_or_else(|| ZipError::InvalidArchive(format!("entry index {index} out of range")))?
            .clone();
        let cap = usize::try_from(entry.uncompressed_size).unwrap_or(0);
        let mut out = Vec::with_capacity(cap.min(16 * 1024 * 1024));
        self.extract_entry_to_writer(&entry, &mut out)?;
        Ok(out)
    }

    pub fn extract_to_writer<W: Write>(
        &mut self,
        index: usize,
        writer: &mut W,
    ) -> Result<u64, ZipError> {
        let entry = self
            .entries
            .get(index)
            .ok_or_else(|| ZipError::InvalidArchive(format!("entry index {index} out of range")))?
            .clone();
        self.extract_entry_to_writer(&entry, writer)
    }

    fn extract_entry_to_writer<W: Write>(
        &mut self,
        entry: &ZipEntryInfo,
        writer: &mut W,
    ) -> Result<u64, ZipError> {
        check_expansion_ratio(
            &entry.normalized_path,
            entry.compressed_size,
            entry.uncompressed_size,
            self.limits,
        )?;
        self.reader
            .seek(SeekFrom::Start(entry.local_header_offset))?;
        let mut lh = [0u8; LOCAL_HEADER_MIN_SIZE];
        self.reader.read_exact(&mut lh)?;
        if read_u32_le(&lh, 0) != LOCAL_HEADER_SIGNATURE {
            return Err(ZipError::InvalidArchive(format!(
                "invalid local file header signature for `{}`",
                entry.normalized_path
            )));
        }

        let lh_flags = read_u16_le(&lh, 6);
        let lh_method = read_u16_le(&lh, 8);
        let lh_name_len = u64::from(read_u16_le(&lh, 26));
        let lh_extra_len = u64::from(read_u16_le(&lh, 28));

        if (lh_flags & FLAG_ENCRYPTED) != 0 {
            return Err(ZipError::EncryptedEntry(entry.normalized_path.clone()));
        }
        if lh_method != entry.compression_method {
            return Err(ZipError::InvalidArchive(format!(
                "local header compression method mismatch for `{}`",
                entry.normalized_path
            )));
        }

        let data_start = entry
            .local_header_offset
            .checked_add(LOCAL_HEADER_MIN_SIZE as u64)
            .and_then(|v| v.checked_add(lh_name_len))
            .and_then(|v| v.checked_add(lh_extra_len))
            .ok_or_else(|| ZipError::InvalidArchive("local header offset overflow".to_owned()))?;
        let data_end = data_start
            .checked_add(entry.compressed_size)
            .ok_or_else(|| ZipError::InvalidArchive("entry data offset overflow".to_owned()))?;
        if data_end > self.file_len {
            return Err(ZipError::InvalidArchive(format!(
                "compressed payload for `{}` extends beyond archive end",
                entry.normalized_path
            )));
        }

        self.reader.seek(SeekFrom::Start(data_start))?;
        let limits = self.limits;
        let limited = self.reader.by_ref().take(entry.compressed_size);

        match entry.compression_method {
            METHOD_STORED => stream_stored(limits, entry, limited, writer),
            METHOD_DEFLATE => stream_deflate(limits, entry, limited, writer),
            method => Err(ZipError::UnsupportedCompression {
                name: entry.normalized_path.clone(),
                method,
            }),
        }
    }
}

pub(super) struct VerifiedSink<'a, W: Write> {
    limits: ZipLimits,
    entry: &'a ZipEntryInfo,
    writer: &'a mut W,
    crc: Crc32,
    actual_size: u64,
}

impl<'a, W: Write> VerifiedSink<'a, W> {
    fn new(limits: ZipLimits, entry: &'a ZipEntryInfo, writer: &'a mut W) -> Self {
        Self {
            limits,
            entry,
            writer,
            crc: Crc32::new(),
            actual_size: 0,
        }
    }

    pub(super) fn write_chunk(&mut self, bytes: &[u8]) -> Result<(), ZipError> {
        if bytes.is_empty() {
            return Ok(());
        }
        self.actual_size = self
            .actual_size
            .checked_add(bytes.len() as u64)
            .ok_or_else(|| ZipError::EntryTooLarge {
                name: self.entry.normalized_path.clone(),
                size: u64::MAX,
                max: self.limits.max_entry_bytes,
            })?;

        if self.actual_size > self.limits.max_entry_bytes {
            return Err(ZipError::EntryTooLarge {
                name: self.entry.normalized_path.clone(),
                size: self.actual_size,
                max: self.limits.max_entry_bytes,
            });
        }
        check_expansion_ratio(
            &self.entry.normalized_path,
            self.entry.compressed_size,
            self.actual_size,
            self.limits,
        )?;
        if self.actual_size > self.entry.uncompressed_size {
            return Err(ZipError::SizeMismatch {
                name: self.entry.normalized_path.clone(),
                expected: self.entry.uncompressed_size,
                actual: self.actual_size,
            });
        }
        self.crc.update(bytes);
        self.writer.write_all(bytes)?;
        Ok(())
    }

    fn finish(self) -> Result<u64, ZipError> {
        if self.actual_size != self.entry.uncompressed_size {
            return Err(ZipError::SizeMismatch {
                name: self.entry.normalized_path.clone(),
                expected: self.entry.uncompressed_size,
                actual: self.actual_size,
            });
        }
        let actual_crc = self.crc.finalize();
        if actual_crc != self.entry.crc32 {
            return Err(ZipError::CrcMismatch {
                name: self.entry.normalized_path.clone(),
                expected: self.entry.crc32,
                actual: actual_crc,
            });
        }
        Ok(self.actual_size)
    }
}

fn stream_stored<S: Read, W: Write>(
    limits: ZipLimits,
    entry: &ZipEntryInfo,
    mut source: S,
    writer: &mut W,
) -> Result<u64, ZipError> {
    let mut sink = VerifiedSink::new(limits, entry, writer);
    let mut buf = [0u8; 32 * 1024];
    loop {
        let n = source.read(&mut buf)?;
        if n == 0 {
            break;
        }
        sink.write_chunk(&buf[..n])?;
    }
    sink.finish()
}

fn stream_deflate<S: Read, W: Write>(
    limits: ZipLimits,
    entry: &ZipEntryInfo,
    source: S,
    writer: &mut W,
) -> Result<u64, ZipError> {
    let mut sink = VerifiedSink::new(limits, entry, writer);
    inflate_deflate(source, &mut sink)?;
    sink.finish()
}

struct EocdRecord {
    offset: u64,
    disk_num: u16,
    cd_disk: u16,
    disk_entries: u16,
    total_entries: u16,
    cd_size: u32,
    cd_offset: u32,
}

fn locate_eocd<R: Read + Seek>(reader: &mut R, file_len: u64) -> Result<EocdRecord, ZipError> {
    let tail_len = file_len.min((EOCD_MIN_SIZE + EOCD_MAX_COMMENT) as u64) as usize;
    let tail_start = file_len - tail_len as u64;
    reader.seek(SeekFrom::Start(tail_start))?;
    let mut tail = vec![0u8; tail_len];
    reader.read_exact(&mut tail)?;

    let mut pos = tail_len - EOCD_MIN_SIZE;
    loop {
        if read_u32_le(&tail, pos) == EOCD_SIGNATURE {
            let comment_len = usize::from(read_u16_le(&tail, pos + 20));
            if pos + EOCD_MIN_SIZE + comment_len == tail_len {
                return Ok(EocdRecord {
                    offset: tail_start + pos as u64,
                    disk_num: read_u16_le(&tail, pos + 4),
                    cd_disk: read_u16_le(&tail, pos + 6),
                    disk_entries: read_u16_le(&tail, pos + 8),
                    total_entries: read_u16_le(&tail, pos + 10),
                    cd_size: read_u32_le(&tail, pos + 12),
                    cd_offset: read_u32_le(&tail, pos + 16),
                });
            }
        }
        if pos == 0 {
            break;
        }
        pos -= 1;
    }

    Err(ZipError::InvalidArchive(
        "could not locate ZIP end-of-central-directory record".to_owned(),
    ))
}

fn has_zip64_locator<R: Read + Seek>(reader: &mut R, eocd_offset: u64) -> Result<bool, ZipError> {
    if eocd_offset < ZIP64_LOCATOR_SIZE {
        return Ok(false);
    }
    reader.seek(SeekFrom::Start(eocd_offset - ZIP64_LOCATOR_SIZE))?;
    let mut sig = [0u8; 4];
    reader.read_exact(&mut sig)?;
    Ok(u32::from_le_bytes(sig) == ZIP64_EOCD_LOCATOR_SIGNATURE)
}

fn check_expansion_ratio(
    name: &str,
    compressed_size: u64,
    uncompressed_size: u64,
    limits: ZipLimits,
) -> Result<(), ZipError> {
    if uncompressed_size > limits.ratio_threshold_bytes {
        let max_for_compressed = compressed_size.saturating_mul(limits.max_expansion_ratio);
        if compressed_size == 0 || uncompressed_size > max_for_compressed {
            return Err(ZipError::SuspiciousRatio {
                name: name.to_owned(),
                compressed: compressed_size,
                uncompressed: uncompressed_size,
            });
        }
    }
    Ok(())
}

pub fn normalize_windows_name(name: &str) -> &str {
    name.trim_end_matches(['.', ' '])
}

pub fn is_windows_reserved_name(name: &str) -> bool {
    let trimmed = normalize_windows_name(name);
    if trimmed.is_empty() {
        return true;
    }
    let stem = trimmed
        .split('.')
        .next()
        .unwrap_or(trimmed)
        .trim_end_matches(' ');
    matches!(
        stem.to_ascii_uppercase().as_str(),
        "CON"
            | "PRN"
            | "AUX"
            | "NUL"
            | "COM1"
            | "COM2"
            | "COM3"
            | "COM4"
            | "COM5"
            | "COM6"
            | "COM7"
            | "COM8"
            | "COM9"
            | "LPT1"
            | "LPT2"
            | "LPT3"
            | "LPT4"
            | "LPT5"
            | "LPT6"
            | "LPT7"
            | "LPT8"
            | "LPT9"
    )
}

pub fn sanitize_zip_entry_path(raw: &[u8]) -> Result<Option<(String, String)>, ZipError> {
    if raw.iter().any(|&b| b < 0x20 || b == 0x7f) {
        return Err(ZipError::UnsafePath(
            String::from_utf8_lossy(raw).into_owned(),
        ));
    }

    let decoded = String::from_utf8_lossy(raw);
    let normalized = decoded.replace('\\', "/");
    if normalized.is_empty() {
        return Err(ZipError::UnsafePath(String::new()));
    }
    if normalized.starts_with('/') {
        return Err(ZipError::UnsafePath(normalized));
    }
    let bytes = normalized.as_bytes();
    if bytes.len() >= 2 && bytes[0].is_ascii_alphabetic() && bytes[1] == b':' {
        return Err(ZipError::UnsafePath(normalized));
    }

    let is_dir = normalized.ends_with('/');
    let mut parts: Vec<&str> = Vec::new();
    for segment in normalized.split('/') {
        if segment.is_empty() || segment == "." {
            continue;
        }
        let win_norm = normalize_windows_name(segment);
        if segment == ".."
            || segment.contains(':')
            || win_norm.is_empty()
            || win_norm == "."
            || win_norm == ".."
            || is_windows_reserved_name(segment)
        {
            return Err(ZipError::UnsafePath(normalized));
        }
        parts.push(segment);
    }

    if is_dir || parts.is_empty() {
        return Ok(None);
    }

    if parts.contains(&"__MACOSX") {
        return Ok(None);
    }
    let file_name = *parts.last().expect("non-empty parts");
    if file_name == ".DS_Store" || file_name.starts_with("._") {
        return Ok(None);
    }

    Ok(Some((parts.join("/"), file_name.to_owned())))
}

pub fn is_zip_magic(header: &[u8]) -> bool {
    header.len() >= 4 && matches!(&header[..4], b"PK\x03\x04" | b"PK\x05\x06" | b"PK\x07\x08")
}

fn read_u16_le(buf: &[u8], offset: usize) -> u16 {
    u16::from_le_bytes([buf[offset], buf[offset + 1]])
}

fn read_u32_le(buf: &[u8], offset: usize) -> u32 {
    u32::from_le_bytes([
        buf[offset],
        buf[offset + 1],
        buf[offset + 2],
        buf[offset + 3],
    ])
}
