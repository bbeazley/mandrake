use std::cmp::Ordering;
use std::fmt;

#[derive(Clone, Debug, PartialEq, Eq)]
pub struct SemVer {
    pub major: u64,
    pub minor: u64,
    pub patch: u64,
    pub prerelease: Option<String>,
}

impl SemVer {
    pub fn parse(raw: &str) -> Option<Self> {
        let trimmed = raw.trim();
        let without_v = trimmed
            .strip_prefix('v')
            .or_else(|| trimmed.strip_prefix('V'))
            .unwrap_or(trimmed);
        let without_build = without_v
            .split_once('+')
            .map_or(without_v, |(before, _)| before);
        let (core, prerelease) = match without_build.split_once('-') {
            Some((c, pre)) => {
                if pre.is_empty() {
                    return None;
                }
                (c, Some(pre.to_owned()))
            }
            None => (without_build, None),
        };

        let mut parts = core.split('.');
        let major_s = parts.next()?;
        let minor_s = parts.next()?;
        let patch_s = parts.next().unwrap_or("0");
        if parts.next().is_some() {
            return None;
        }
        if major_s.is_empty()
            || minor_s.is_empty()
            || patch_s.is_empty()
            || !major_s.bytes().all(|b| b.is_ascii_digit())
            || !minor_s.bytes().all(|b| b.is_ascii_digit())
            || !patch_s.bytes().all(|b| b.is_ascii_digit())
        {
            return None;
        }

        Some(Self {
            major: major_s.parse().ok()?,
            minor: minor_s.parse().ok()?,
            patch: patch_s.parse().ok()?,
            prerelease,
        })
    }
}

impl fmt::Display for SemVer {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        write!(f, "{}.{}.{}", self.major, self.minor, self.patch)?;
        if let Some(pre) = &self.prerelease {
            write!(f, "-{pre}")?;
        }
        Ok(())
    }
}

impl Ord for SemVer {
    fn cmp(&self, other: &Self) -> Ordering {
        (self.major, self.minor, self.patch)
            .cmp(&(other.major, other.minor, other.patch))
            .then_with(|| match (&self.prerelease, &other.prerelease) {
                (None, None) => Ordering::Equal,
                (None, Some(_)) => Ordering::Greater,
                (Some(_), None) => Ordering::Less,
                (Some(a), Some(b)) => compare_prerelease(a, b),
            })
    }
}

impl PartialOrd for SemVer {
    fn partial_cmp(&self, other: &Self) -> Option<Ordering> {
        Some(self.cmp(other))
    }
}

fn compare_prerelease(a: &str, b: &str) -> Ordering {
    let mut a_parts = a.split('.');
    let mut b_parts = b.split('.');
    loop {
        match (a_parts.next(), b_parts.next()) {
            (None, None) => return Ordering::Equal,
            (None, Some(_)) => return Ordering::Less,
            (Some(_), None) => return Ordering::Greater,
            (Some(ap), Some(bp)) => {
                let ord = match (ap.parse::<u64>(), bp.parse::<u64>()) {
                    (Ok(an), Ok(bn)) => an.cmp(&bn),
                    (Ok(_), Err(_)) => Ordering::Less,
                    (Err(_), Ok(_)) => Ordering::Greater,
                    (Err(_), Err(_)) => ap.cmp(bp),
                };
                if ord != Ordering::Equal {
                    return ord;
                }
            }
        }
    }
}

pub fn is_newer_version(current: &str, candidate: &str) -> Option<bool> {
    let curr = SemVer::parse(current)?;
    let cand = SemVer::parse(candidate)?;
    Some(cand > curr)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum ArchiveFormat {
    Zip,
    TarGz,
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct ReleaseTarget {
    pub os: &'static str,
    pub arch: &'static str,
}

impl ReleaseTarget {
    pub const fn current() -> Self {
        Self {
            os: std::env::consts::OS,
            arch: std::env::consts::ARCH,
        }
    }

    pub fn expected_asset_name(&self, tag: &str) -> Option<(String, ArchiveFormat)> {
        match (self.os, self.arch) {
            ("windows", "x86_64") => Some((
                format!("mandrake-{tag}-windows-x86_64.zip"),
                ArchiveFormat::Zip,
            )),
            ("windows", "aarch64") => Some((
                format!("mandrake-{tag}-windows-arm64.zip"),
                ArchiveFormat::Zip,
            )),
            ("macos", "aarch64") => Some((
                format!("mandrake-{tag}-macos-arm64.zip"),
                ArchiveFormat::Zip,
            )),
            ("macos", "x86_64") => Some((
                format!("mandrake-{tag}-macos-x86_64.zip"),
                ArchiveFormat::Zip,
            )),
            ("linux", "x86_64") => Some((
                format!("mandrake-{tag}-linux-x86_64.tar.gz"),
                ArchiveFormat::TarGz,
            )),
            ("linux", "aarch64") => Some((
                format!("mandrake-{tag}-linux-arm64.tar.gz"),
                ArchiveFormat::TarGz,
            )),
            _ => None,
        }
    }

    pub fn display_name(&self) -> String {
        let arch_label = match self.arch {
            "aarch64" => "arm64",
            other => other,
        };
        format!("{}-{arch_label}", self.os)
    }
}
