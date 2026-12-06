use std::io;
use std::path::Path;
use std::time::{SystemTime, UNIX_EPOCH};

pub trait DiskSpaceProbe: Send + Sync {
    fn free_bytes(&self, path: &Path) -> io::Result<u64>;
}

pub struct OsDiskSpaceProbe;

impl DiskSpaceProbe for OsDiskSpaceProbe {
    fn free_bytes(&self, path: &Path) -> io::Result<u64> {
        os_free_bytes(path)
    }
}

pub trait Clock: Send + Sync {
    fn now_unix(&self) -> u64;
}

pub struct SystemClock;

impl Clock for SystemClock {
    fn now_unix(&self) -> u64 {
        SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_secs())
            .unwrap_or(0)
    }
}

pub trait LogSink: Send + Sync {
    fn log_line(&self, line: &str);
}

pub struct StdoutLogSink;

impl LogSink for StdoutLogSink {
    fn log_line(&self, line: &str) {
        use std::io::Write as _;
        let mut out = io::stdout().lock();
        let _ = writeln!(out, "{line}");
        let _ = out.flush();
    }
}

#[cfg(unix)]
pub fn fill_random(buf: &mut [u8]) -> io::Result<()> {
    use std::fs::File;
    use std::io::Read as _;

    let mut f = File::open("/dev/urandom")?;
    f.read_exact(buf)
}

#[cfg(not(unix))]
pub fn fill_random(buf: &mut [u8]) -> io::Result<()> {
    use std::collections::hash_map::RandomState;
    use std::hash::{BuildHasher as _, Hasher as _};
    use std::sync::atomic::{AtomicU64, Ordering};
    use std::time::Instant;

    use mandrake_common::report::Sha256;

    static COUNTER: AtomicU64 = AtomicU64::new(0);

    let mut offset = 0;
    while offset < buf.len() {
        let mut h = Sha256::new();
        let rs1 = RandomState::new();
        let rs2 = RandomState::new();
        h.update(&rs1.build_hasher().finish().to_le_bytes());
        h.update(&rs2.build_hasher().finish().to_le_bytes());
        let nanos = SystemTime::now()
            .duration_since(UNIX_EPOCH)
            .map(|d| d.as_nanos())
            .unwrap_or(0);
        h.update(&nanos.to_le_bytes());
        let tick = COUNTER.fetch_add(1, Ordering::Relaxed);
        h.update(&tick.to_le_bytes());
        h.update(&(Instant::now().elapsed().as_nanos()).to_le_bytes());
        let digest = h.finalize();
        let take = (buf.len() - offset).min(digest.len());
        buf[offset..offset + take].copy_from_slice(&digest[..take]);
        offset += take;
    }
    Ok(())
}

#[cfg(all(target_os = "linux", target_pointer_width = "64"))]
fn os_free_bytes(path: &Path) -> io::Result<u64> {
    use std::ffi::{CString, c_char, c_int, c_ulong};
    use std::os::unix::ffi::OsStrExt as _;

    #[repr(C)]
    struct StatVfs {
        f_bsize: c_ulong,
        f_frsize: c_ulong,
        f_blocks: u64,
        f_bfree: u64,
        f_bavail: u64,
        f_files: u64,
        f_ffree: u64,
        f_favail: u64,
        f_fsid: c_ulong,
        f_flag: c_ulong,
        f_namemax: c_ulong,
        f_spare: [c_int; 6],
    }

    unsafe extern "C" {
        fn statvfs(path: *const c_char, buf: *mut StatVfs) -> c_int;
    }

    let c_path = CString::new(path.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path contains interior NUL"))?;
    let mut stat = std::mem::MaybeUninit::<StatVfs>::zeroed();
    // SAFETY: `c_path` is NUL-terminated and `stat` points to a valid `StatVfs` buffer.
    let rc = unsafe { statvfs(c_path.as_ptr(), stat.as_mut_ptr()) };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `statvfs` succeeded and initialized `stat`.
    let stat = unsafe { stat.assume_init() };
    let unit = if stat.f_frsize > 0 {
        stat.f_frsize
    } else {
        stat.f_bsize
    };
    Ok(stat.f_bavail.saturating_mul(unit))
}

#[cfg(all(target_os = "linux", target_pointer_width = "32"))]
fn os_free_bytes(path: &Path) -> io::Result<u64> {
    use std::ffi::{CString, c_char, c_int, c_ulong};
    use std::os::unix::ffi::OsStrExt as _;

    #[repr(C)]
    struct StatVfs64 {
        f_bsize: c_ulong,
        f_frsize: c_ulong,
        f_blocks: u64,
        f_bfree: u64,
        f_bavail: u64,
        f_files: u64,
        f_ffree: u64,
        f_favail: u64,
        f_fsid: c_ulong,
        f_unused: c_int,
        f_flag: c_ulong,
        f_namemax: c_ulong,
        f_spare: [c_int; 8],
    }

    unsafe extern "C" {
        fn statvfs64(path: *const c_char, buf: *mut StatVfs64) -> c_int;
    }

    let c_path = CString::new(path.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path contains interior NUL"))?;
    let mut stat = std::mem::MaybeUninit::<StatVfs64>::zeroed();
    // SAFETY: `c_path` is NUL-terminated and `stat` points to a valid `StatVfs64` buffer.
    let rc = unsafe { statvfs64(c_path.as_ptr(), stat.as_mut_ptr()) };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `statvfs64` succeeded and initialized `stat`.
    let stat = unsafe { stat.assume_init() };
    let unit = if stat.f_frsize > 0 {
        stat.f_frsize as u64
    } else {
        stat.f_bsize as u64
    };
    Ok(stat.f_bavail.saturating_mul(unit))
}

#[cfg(target_os = "macos")]
fn os_free_bytes(path: &Path) -> io::Result<u64> {
    use std::ffi::{CString, c_char, c_int, c_ulong};
    use std::os::unix::ffi::OsStrExt as _;

    #[repr(C)]
    struct StatVfs {
        f_bsize: c_ulong,
        f_frsize: c_ulong,
        f_blocks: u32,
        f_bfree: u32,
        f_bavail: u32,
        f_files: u32,
        f_ffree: u32,
        f_favail: u32,
        f_fsid: c_ulong,
        f_flag: c_ulong,
        f_namemax: c_ulong,
    }

    unsafe extern "C" {
        fn statvfs(path: *const c_char, buf: *mut StatVfs) -> c_int;
    }

    let c_path = CString::new(path.as_os_str().as_bytes())
        .map_err(|_| io::Error::new(io::ErrorKind::InvalidInput, "path contains interior NUL"))?;
    let mut stat = std::mem::MaybeUninit::<StatVfs>::zeroed();
    // SAFETY: `c_path` is NUL-terminated and `stat` points to a valid `StatVfs` buffer.
    let rc = unsafe { statvfs(c_path.as_ptr(), stat.as_mut_ptr()) };
    if rc != 0 {
        return Err(io::Error::last_os_error());
    }
    // SAFETY: `statvfs` succeeded and initialized `stat`.
    let stat = unsafe { stat.assume_init() };
    #[allow(clippy::unnecessary_cast)]
    let unit = if stat.f_frsize > 0 {
        stat.f_frsize as u64
    } else {
        stat.f_bsize as u64
    };
    #[allow(clippy::unnecessary_cast)]
    Ok((stat.f_bavail as u64).saturating_mul(unit))
}

#[cfg(not(any(target_os = "linux", target_os = "macos")))]
fn os_free_bytes(_path: &Path) -> io::Result<u64> {
    Ok(u64::MAX)
}

#[derive(Debug, Clone, Copy, PartialEq, Eq)]
pub struct UtcDateTime {
    pub year: i32,
    pub month: u8,
    pub day: u8,
    pub hour: u8,
    pub minute: u8,
    pub second: u8,
}

impl UtcDateTime {
    pub fn from_unix(secs: u64) -> Self {
        let days = (secs / 86_400) as i64;
        let sod = (secs % 86_400) as u32;
        let hour = (sod / 3_600) as u8;
        let minute = ((sod % 3_600) / 60) as u8;
        let second = (sod % 60) as u8;

        let z = days + 719_468;
        let era = z.div_euclid(146_097);
        let doe = z.rem_euclid(146_097) as u64;
        let yoe = (doe - doe / 1_460 + doe / 36_524 - doe / 146_096) / 365;
        let y = yoe as i64 + era * 400;
        let doy = doe - (365 * yoe + yoe / 4 - yoe / 100);
        let mp = (5 * doy + 2) / 153;
        let day = (doy - (153 * mp + 2) / 5 + 1) as u8;
        let month = if mp < 10 { mp + 3 } else { mp - 9 } as u8;
        let year = (y + i64::from(month <= 2)) as i32;

        Self {
            year,
            month,
            day,
            hour,
            minute,
            second,
        }
    }

    pub fn format_yyyymmdd(self) -> String {
        format!("{:04}{:02}{:02}", self.year, self.month, self.day)
    }

    pub fn format_yyyy_mm_dd(self) -> String {
        format!("{:04}-{:02}-{:02}", self.year, self.month, self.day)
    }

    pub fn format_iso8601(self) -> String {
        format!(
            "{:04}-{:02}-{:02}T{:02}:{:02}:{:02}Z",
            self.year, self.month, self.day, self.hour, self.minute, self.second
        )
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn utc_dates_match_known_epochs() {
        assert_eq!(
            UtcDateTime::from_unix(0).format_iso8601(),
            "1970-01-01T00:00:00Z"
        );
        assert_eq!(
            UtcDateTime::from_unix(951_782_400).format_yyyy_mm_dd(),
            "2000-02-29"
        );
        assert_eq!(
            UtcDateTime::from_unix(1_709_164_800).format_yyyy_mm_dd(),
            "2024-02-29"
        );
        assert_eq!(
            UtcDateTime::from_unix(1_796_474_101).format_yyyymmdd(),
            "20261205"
        );
    }

    #[test]
    fn os_random_and_statvfs_work() {
        let mut a = [0u8; 32];
        let mut b = [0u8; 32];
        fill_random(&mut a).unwrap();
        fill_random(&mut b).unwrap();
        assert_ne!(a, b);

        let free = OsDiskSpaceProbe.free_bytes(Path::new(".")).unwrap();
        assert!(free > 0);
    }
}
