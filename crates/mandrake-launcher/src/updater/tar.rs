use std::collections::HashSet;
use std::fs::{self, File};
use std::io::{self, Read, Write};
use std::path::Path;

use flate2::read::GzDecoder;

#[cfg(unix)]
use super::location::is_executable_release_file;

pub(super) const TAR_BLOCK_SIZE: usize = 512;
pub(super) const MAX_TAR_ENTRIES: usize = 512;
const MAX_TAR_HEADERS: usize = MAX_TAR_ENTRIES * 2;
const MAX_TAR_ENTRY_BYTES: u64 = 256 * 1024 * 1024;
const MAX_TAR_TOTAL_BYTES: u64 = 512 * 1024 * 1024;
const MAX_TAR_META_BYTES: u64 = 64 * 1024;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct TarExtractedEntry {
    pub rel_path: String,
    pub mode: u32,
    pub size: u64,
}

fn sanitize_archive_rel_path(
    raw: &str,
    strip_top_dir: Option<&str>,
) -> Result<Option<String>, String> {
    if raw.contains('\0') {
        return Err(format!("Refused archive entry with NUL byte: `{raw}`"));
    }
    if raw.contains('\\') {
        return Err(format!(
            "Refused archive entry containing backslash: `{raw}`"
        ));
    }
    let trimmed = raw.trim_end_matches('/');
    if trimmed.is_empty() || trimmed == "." {
        return Ok(None);
    }
    if trimmed.starts_with('/') {
        return Err(format!("Refused absolute archive path `{raw}`"));
    }

    let mut parts: Vec<&str> = Vec::new();
    for segment in trimmed.split('/') {
        if segment.is_empty() || segment == "." {
            continue;
        }
        if segment == ".." {
            return Err(format!("Refused path-traversal archive entry `{raw}`"));
        }
        if parts.is_empty() && segment.contains(':') {
            return Err(format!("Refused drive-prefixed archive entry `{raw}`"));
        }
        parts.push(segment);
    }

    if let Some(prefix) = strip_top_dir
        && parts.first().copied() == Some(prefix)
    {
        parts.remove(0);
    }

    if parts.is_empty() {
        return Ok(None);
    }
    Ok(Some(parts.join("/")))
}

fn parse_tar_octal(field: &[u8]) -> Result<u64, String> {
    if field.first().is_some_and(|&b| (b & 0x80) != 0) {
        let mut val = u64::from(field[0] & 0x7f);
        for &b in &field[1..] {
            val = val
                .checked_shl(8)
                .ok_or_else(|| "Tar binary integer overflow".to_owned())?
                | u64::from(b);
        }
        return Ok(val);
    }

    let end = field.iter().position(|&b| b == 0).unwrap_or(field.len());
    let text = std::str::from_utf8(&field[..end])
        .map_err(|_| "Invalid UTF-8 in tar numeric field".to_owned())?
        .trim();
    if text.is_empty() {
        return Ok(0);
    }
    u64::from_str_radix(text, 8).map_err(|e| format!("Invalid octal tar field `{text}`: {e}"))
}

fn parse_tar_str(field: &[u8]) -> Result<String, String> {
    let end = field.iter().position(|&b| b == 0).unwrap_or(field.len());
    std::str::from_utf8(&field[..end])
        .map(str::to_owned)
        .map_err(|_| "Invalid UTF-8 in tar header path".to_owned())
}

fn verify_tar_checksum(header: &[u8; TAR_BLOCK_SIZE]) -> Result<(), String> {
    let stored = parse_tar_octal(&header[148..156])?;
    let mut unsigned_sum = 0u64;
    let mut signed_sum = 0i64;
    for (idx, &b) in header.iter().enumerate() {
        let v = if (148..156).contains(&idx) { b' ' } else { b };
        unsigned_sum += u64::from(v);
        signed_sum += i64::from(v as i8);
    }
    if stored == unsigned_sum || (signed_sum >= 0 && stored == signed_sum as u64) {
        Ok(())
    } else {
        Err(format!(
            "Invalid tar header checksum (stored {stored}, computed {unsigned_sum})."
        ))
    }
}

fn read_exact_or_eof(reader: &mut impl Read, buf: &mut [u8]) -> io::Result<bool> {
    let mut offset = 0;
    while offset < buf.len() {
        match reader.read(&mut buf[offset..]) {
            Ok(0) if offset == 0 => return Ok(false),
            Ok(0) => {
                return Err(io::Error::new(
                    io::ErrorKind::UnexpectedEof,
                    "truncated tar archive block",
                ));
            }
            Ok(n) => offset += n,
            Err(e) if e.kind() == io::ErrorKind::Interrupted => continue,
            Err(e) => return Err(e),
        }
    }
    Ok(true)
}

fn parse_pax_records(data: &[u8]) -> (Option<String>, Option<u64>) {
    let mut path = None;
    let mut size = None;
    let mut cursor = 0usize;
    while cursor < data.len() {
        let Some(sp_rel) = data[cursor..].iter().position(|&b| b == b' ') else {
            break;
        };
        let len_str = match std::str::from_utf8(&data[cursor..cursor + sp_rel]) {
            Ok(s) => s,
            Err(_) => break,
        };
        let Ok(record_len) = len_str.parse::<usize>() else {
            break;
        };
        if record_len == 0 || cursor + record_len > data.len() {
            break;
        }
        let body_start = cursor + sp_rel + 1;
        let body_end = (cursor + record_len).saturating_sub(1);
        if body_start < body_end
            && let Ok(kv) = std::str::from_utf8(&data[body_start..body_end])
            && let Some((k, v)) = kv.split_once('=')
        {
            match k {
                "path" => path = Some(v.to_owned()),
                "size" => size = v.parse::<u64>().ok(),
                _ => {}
            }
        }
        cursor += record_len;
    }
    (path, size)
}

fn skip_exact(reader: &mut impl Read, mut remaining: u64) -> io::Result<()> {
    let mut discard = [0u8; 8192];
    while remaining > 0 {
        let chunk = (remaining as usize).min(discard.len());
        reader.read_exact(&mut discard[..chunk])?;
        remaining -= chunk as u64;
    }
    Ok(())
}

pub fn extract_tar_gz_to_dir(
    archive_path: &Path,
    dest_dir: &Path,
    strip_top_dir: Option<&str>,
) -> Result<Vec<TarExtractedEntry>, String> {
    let file = File::open(archive_path)
        .map_err(|e| format!("Failed to open {}: {e}", archive_path.display()))?;
    let mut gz = GzDecoder::new(file);
    extract_tar_reader_to_dir(&mut gz, dest_dir, strip_top_dir)
}

pub fn extract_tar_reader_to_dir<R: Read>(
    reader: &mut R,
    dest_dir: &Path,
    strip_top_dir: Option<&str>,
) -> Result<Vec<TarExtractedEntry>, String> {
    fs::create_dir_all(dest_dir)
        .map_err(|e| format!("Failed to create extraction directory: {e}"))?;

    let mut extracted = Vec::new();
    let mut seen_paths = HashSet::new();
    let mut header_count = 0usize;
    let mut entry_count = 0usize;
    let mut total_bytes = 0u64;
    let mut zero_blocks = 0u8;
    let mut next_long_name: Option<String> = None;
    let mut next_pax_path: Option<String> = None;
    let mut next_pax_size: Option<u64> = None;
    let mut header = [0u8; TAR_BLOCK_SIZE];
    let mut copy_buf = [0u8; 32 * 1024];

    loop {
        let got_block = read_exact_or_eof(reader, &mut header)
            .map_err(|e| format!("Failed reading tar header: {e}"))?;
        if !got_block {
            break;
        }
        if header.iter().all(|&b| b == 0) {
            zero_blocks += 1;
            if zero_blocks >= 2 {
                break;
            }
            continue;
        }
        zero_blocks = 0;

        verify_tar_checksum(&header)?;

        header_count += 1;
        if header_count > MAX_TAR_HEADERS {
            return Err(format!(
                "Tar archive exceeds maximum header limit ({MAX_TAR_HEADERS})."
            ));
        }

        let typeflag = header[156];
        let mode = parse_tar_octal(&header[100..108])? as u32;
        let header_size = parse_tar_octal(&header[124..136])?;
        let size = next_pax_size.take().unwrap_or(header_size);
        let pad = (TAR_BLOCK_SIZE as u64 - (size % TAR_BLOCK_SIZE as u64)) % TAR_BLOCK_SIZE as u64;

        if typeflag == b'L' {
            if size > MAX_TAR_META_BYTES {
                return Err("Tar GNU long name header exceeds safety limit.".to_owned());
            }
            total_bytes = total_bytes
                .checked_add(size)
                .ok_or_else(|| "Tar archive total size overflow.".to_owned())?;
            if total_bytes > MAX_TAR_TOTAL_BYTES {
                return Err(format!(
                    "Tar archive uncompressed total exceeds limit ({MAX_TAR_TOTAL_BYTES} bytes)."
                ));
            }
            let mut raw = vec![0u8; size as usize];
            reader
                .read_exact(&mut raw)
                .map_err(|e| format!("Truncated tar GNU long name entry: {e}"))?;
            skip_exact(reader, pad).map_err(|e| format!("Truncated tar padding: {e}"))?;
            while raw.last() == Some(&0) {
                raw.pop();
            }
            next_long_name = Some(
                String::from_utf8(raw)
                    .map_err(|_| "Invalid UTF-8 in tar GNU long name".to_owned())?,
            );
            continue;
        }

        if typeflag == b'x' || typeflag == b'g' {
            if size > MAX_TAR_META_BYTES {
                return Err("Tar PAX header exceeds safety limit.".to_owned());
            }
            total_bytes = total_bytes
                .checked_add(size)
                .ok_or_else(|| "Tar archive total size overflow.".to_owned())?;
            if total_bytes > MAX_TAR_TOTAL_BYTES {
                return Err(format!(
                    "Tar archive uncompressed total exceeds limit ({MAX_TAR_TOTAL_BYTES} bytes)."
                ));
            }
            let mut raw = vec![0u8; size as usize];
            reader
                .read_exact(&mut raw)
                .map_err(|e| format!("Truncated tar PAX header: {e}"))?;
            skip_exact(reader, pad).map_err(|e| format!("Truncated tar padding: {e}"))?;
            if typeflag == b'x' {
                let (pax_path, pax_size) = parse_pax_records(&raw);
                if pax_path.is_some() {
                    next_pax_path = pax_path;
                }
                if pax_size.is_some() {
                    next_pax_size = pax_size;
                }
            }
            continue;
        }

        let raw_name = if let Some(p) = next_pax_path.take() {
            next_long_name = None;
            p
        } else if let Some(p) = next_long_name.take() {
            p
        } else {
            let name = parse_tar_str(&header[0..100])?;
            let magic = &header[257..263];
            let prefix = if magic == b"ustar\0" || magic == b"ustar " {
                parse_tar_str(&header[345..500])?
            } else {
                String::new()
            };
            if prefix.is_empty() {
                name
            } else {
                format!("{prefix}/{name}")
            }
        };

        entry_count += 1;
        if entry_count > MAX_TAR_ENTRIES {
            return Err(format!(
                "Tar archive exceeds maximum entry limit ({MAX_TAR_ENTRIES})."
            ));
        }

        let skip_len = size
            .checked_add(pad)
            .ok_or_else(|| "Tar entry size overflow.".to_owned())?;

        let Some(rel_path) = sanitize_archive_rel_path(&raw_name, strip_top_dir)? else {
            if typeflag == b'5' && size != 0 {
                return Err(format!(
                    "Refused tar directory entry `{raw_name}` with non-zero size ({size} bytes)."
                ));
            }
            if size > MAX_TAR_ENTRY_BYTES {
                return Err(format!(
                    "Tar entry `{raw_name}` ({size} bytes) exceeds maximum entry size."
                ));
            }
            total_bytes = total_bytes
                .checked_add(size)
                .ok_or_else(|| "Tar archive total size overflow.".to_owned())?;
            if total_bytes > MAX_TAR_TOTAL_BYTES {
                return Err(format!(
                    "Tar archive uncompressed total exceeds limit ({MAX_TAR_TOTAL_BYTES} bytes)."
                ));
            }
            skip_exact(reader, skip_len)
                .map_err(|e| format!("Failed skipping root tar entry: {e}"))?;
            continue;
        };

        match typeflag {
            b'5' => {
                if size != 0 {
                    return Err(format!(
                        "Refused tar directory entry `{rel_path}` with non-zero size ({size} bytes)."
                    ));
                }
                let dir_path = dest_dir.join(&rel_path);
                fs::create_dir_all(&dir_path)
                    .map_err(|e| format!("Failed creating directory `{rel_path}`: {e}"))?;
            }
            b'0' | b'\0' => {
                if !seen_paths.insert(rel_path.clone()) {
                    return Err(format!("Refused duplicate tar entry `{rel_path}`."));
                }
                if size > MAX_TAR_ENTRY_BYTES {
                    return Err(format!(
                        "Tar entry `{rel_path}` ({size} bytes) exceeds maximum entry size."
                    ));
                }
                total_bytes = total_bytes
                    .checked_add(size)
                    .ok_or_else(|| "Tar archive total size overflow.".to_owned())?;
                if total_bytes > MAX_TAR_TOTAL_BYTES {
                    return Err(format!(
                        "Tar archive uncompressed total exceeds limit ({MAX_TAR_TOTAL_BYTES} bytes)."
                    ));
                }

                let out_path = dest_dir.join(&rel_path);
                if let Some(parent) = out_path.parent() {
                    fs::create_dir_all(parent).map_err(|e| {
                        format!("Failed creating parent directory for `{rel_path}`: {e}")
                    })?;
                }
                let mut out_file = File::create(&out_path)
                    .map_err(|e| format!("Failed creating extracted file `{rel_path}`: {e}"))?;

                let mut remaining = size;
                while remaining > 0 {
                    let to_read = (remaining as usize).min(copy_buf.len());
                    reader
                        .read_exact(&mut copy_buf[..to_read])
                        .map_err(|e| format!("Truncated tar entry `{rel_path}`: {e}"))?;
                    out_file
                        .write_all(&copy_buf[..to_read])
                        .map_err(|e| format!("Failed writing extracted file `{rel_path}`: {e}"))?;
                    remaining -= to_read as u64;
                }
                out_file
                    .flush()
                    .and_then(|()| out_file.sync_all())
                    .map_err(|e| format!("Failed syncing extracted file `{rel_path}`: {e}"))?;
                drop(out_file);

                skip_exact(reader, pad)
                    .map_err(|e| format!("Truncated tar padding after `{rel_path}`: {e}"))?;

                apply_unix_permissions(&out_path, &rel_path, mode)?;

                extracted.push(TarExtractedEntry {
                    rel_path,
                    mode,
                    size,
                });
            }
            other => {
                return Err(format!(
                    "Refused unsupported tar entry `{rel_path}` (type flag 0x{other:02x})."
                ));
            }
        }
    }

    Ok(extracted)
}

#[cfg(unix)]
fn apply_unix_permissions(path: &Path, rel_path: &str, tar_mode: u32) -> Result<(), String> {
    use std::os::unix::fs::PermissionsExt;
    let file_name = Path::new(rel_path)
        .file_name()
        .and_then(|n| n.to_str())
        .unwrap_or(rel_path);
    let mode = if (tar_mode & 0o111) != 0 || is_executable_release_file(file_name) {
        0o755
    } else {
        0o644
    };
    fs::set_permissions(path, fs::Permissions::from_mode(mode))
        .map_err(|e| format!("Failed setting permissions on `{rel_path}`: {e}"))
}

#[cfg(not(unix))]
fn apply_unix_permissions(_path: &Path, _rel_path: &str, _tar_mode: u32) -> Result<(), String> {
    Ok(())
}
