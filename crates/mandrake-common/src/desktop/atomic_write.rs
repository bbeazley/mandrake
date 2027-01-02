use std::collections::hash_map::RandomState;
use std::ffi::{OsStr, OsString};
use std::fs::{self, OpenOptions};
use std::hash::BuildHasher;
use std::io::{self, Write};
use std::path::{Path, PathBuf};
use std::sync::atomic::{AtomicU64, Ordering};

const MAX_TEMP_ATTEMPTS: usize = 64;

static WRITE_TEMP_SEQ: AtomicU64 = AtomicU64::new(0);

pub(super) fn next_temp_nonce(pid: u32, seq: u64) -> u64 {
    RandomState::new().hash_one((pid, seq))
}

pub(super) fn make_temp_file_name(file_name: &OsStr, pid: u32, seq: u64, nonce: u64) -> OsString {
    let mut temp_name = OsString::from(".");
    temp_name.push(file_name);
    temp_name.push(format!(".{pid}.{seq}.{nonce:016x}.tmp"));
    temp_name
}

#[cfg(target_os = "windows")]
pub(super) fn replace_file(temp: &Path, target: &Path) -> io::Result<()> {
    use std::os::windows::ffi::OsStrExt;
    use std::thread;
    use std::time::Duration;

    const MOVEFILE_REPLACE_EXISTING: u32 = 0x0000_0001;
    const MOVEFILE_WRITE_THROUGH: u32 = 0x0000_0008;
    const ERROR_ACCESS_DENIED: i32 = 5;
    const ERROR_SHARING_VIOLATION: i32 = 32;
    const ERROR_LOCK_VIOLATION: i32 = 33;
    const MAX_REPLACE_ATTEMPTS: u64 = 25;

    #[link(name = "kernel32")]
    unsafe extern "system" {
        fn MoveFileExW(
            lp_existing_file_name: *const u16,
            lp_new_file_name: *const u16,
            dw_flags: u32,
        ) -> i32;
    }

    fn to_wide_nul(path: &Path) -> io::Result<Vec<u16>> {
        let mut wide: Vec<u16> = path.as_os_str().encode_wide().collect();
        if wide.contains(&0) {
            return Err(io::Error::new(
                io::ErrorKind::InvalidInput,
                "path contains interior NUL",
            ));
        }
        wide.push(0);
        Ok(wide)
    }

    let src = to_wide_nul(temp)?;
    let dst = to_wide_nul(target)?;
    // NTFS can transiently fail concurrent MoveFileExW replacements on the same target with
    // access, sharing, or lock errors while another writer or scanner holds the file.
    let mut attempt = 0u64;
    loop {
        // SAFETY: `src` and `dst` are valid NUL-terminated UTF-16 paths alive for the duration of the call.
        let ok = unsafe {
            MoveFileExW(
                src.as_ptr(),
                dst.as_ptr(),
                MOVEFILE_REPLACE_EXISTING | MOVEFILE_WRITE_THROUGH,
            )
        };
        if ok != 0 {
            return Ok(());
        }
        let err = io::Error::last_os_error();
        let transient = matches!(
            err.raw_os_error(),
            Some(ERROR_ACCESS_DENIED | ERROR_SHARING_VIOLATION | ERROR_LOCK_VIOLATION)
        );
        attempt += 1;
        if !transient || attempt >= MAX_REPLACE_ATTEMPTS {
            return Err(err);
        }
        thread::sleep(Duration::from_millis(attempt.min(8)));
    }
}

#[cfg(not(target_os = "windows"))]
pub(super) fn replace_file(temp: &Path, target: &Path) -> io::Result<()> {
    fs::rename(temp, target)
}

fn write_replacing_impl(path: &Path, bytes: &[u8], private: bool) -> io::Result<()> {
    let file_name = path.file_name().ok_or_else(|| {
        io::Error::new(
            io::ErrorKind::InvalidInput,
            format!("target path has no file name: {}", path.display()),
        )
    })?;
    let parent = path.parent().filter(|p| !p.as_os_str().is_empty());
    if let Some(dir) = parent {
        fs::create_dir_all(dir)?;
    }

    let pid = std::process::id();
    let mut attempt = 0usize;
    let (temp, mut file) = loop {
        let seq = WRITE_TEMP_SEQ.fetch_add(1, Ordering::Relaxed);
        let nonce = next_temp_nonce(pid, seq);
        let temp_name = make_temp_file_name(file_name, pid, seq, nonce);
        let candidate = match parent {
            Some(dir) => dir.join(temp_name),
            None => PathBuf::from(temp_name),
        };
        let mut opts = OpenOptions::new();
        opts.write(true).create_new(true);
        #[cfg(unix)]
        if private {
            use std::os::unix::fs::OpenOptionsExt;
            opts.mode(0o600);
        }
        #[cfg(not(unix))]
        let _ = private;
        match opts.open(&candidate) {
            Ok(f) => break (candidate, f),
            Err(e)
                if e.kind() == io::ErrorKind::AlreadyExists && attempt + 1 < MAX_TEMP_ATTEMPTS =>
            {
                attempt += 1;
                continue;
            }
            Err(e) => return Err(e),
        }
    };

    let write_res = (|| -> io::Result<()> {
        #[cfg(unix)]
        if private {
            use std::os::unix::fs::PermissionsExt;
            file.set_permissions(fs::Permissions::from_mode(0o600))?;
        }
        file.write_all(bytes)?;
        file.flush()?;
        file.sync_all()?;
        Ok(())
    })();
    drop(file);

    if let Err(e) = write_res {
        let _ = fs::remove_file(&temp);
        return Err(e);
    }

    if let Err(e) = replace_file(&temp, path) {
        let _ = fs::remove_file(&temp);
        return Err(e);
    }

    Ok(())
}

pub fn write_replacing(path: &Path, bytes: impl AsRef<[u8]>) -> io::Result<()> {
    write_replacing_impl(path, bytes.as_ref(), false)
}

pub fn write_replacing_private(path: &Path, bytes: impl AsRef<[u8]>) -> io::Result<()> {
    write_replacing_impl(path, bytes.as_ref(), true)
}
