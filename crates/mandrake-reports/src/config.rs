use std::collections::BTreeSet;
use std::fmt;
use std::path::{Path, PathBuf};
use std::time::Duration;

use mandrake_common::report::{DEFAULT_POW_DIFFICULTY, MAX_BODY_BYTES, MAX_UNCOMPRESSED_BYTES};

pub const DEFAULT_LISTEN: &str = "0.0.0.0:8082";
pub const DEFAULT_DATA_DIR: &str = "/reports";
pub const DEFAULT_ALLOWED_ORIGIN: &str = "https://myth.beaz.dev";
pub const DEFAULT_MAX_CONNECTIONS: usize = 16;
pub const DEFAULT_IP_LIMIT_10M: usize = 3;
pub const DEFAULT_IP_LIMIT_24H: usize = 10;
pub const DEFAULT_GLOBAL_LIMIT_1H: usize = 30;
pub const DEFAULT_GLOBAL_LIMIT_24H: usize = 100;
pub const DEFAULT_MAX_DUPES_PER_SIG_24H: usize = 10;
pub const DEFAULT_MAX_STORAGE_BYTES: u64 = 512 * 1024 * 1024;
pub const DEFAULT_MAX_REPORTS: usize = 500;
pub const DEFAULT_MIN_FREE_BYTES: u64 = 2 * 1024 * 1024 * 1024;
pub const DEFAULT_HEADER_TIMEOUT: Duration = Duration::from_secs(5);
pub const DEFAULT_BODY_TIMEOUT: Duration = Duration::from_secs(15);
pub const DEFAULT_WRITE_TIMEOUT: Duration = Duration::from_secs(5);
pub const DEFAULT_MAX_HEADER_BYTES: usize = 8 * 1024;

#[derive(Debug, Clone, PartialEq, Eq)]
pub struct ConfigError(String);

impl fmt::Display for ConfigError {
    fn fmt(&self, f: &mut fmt::Formatter<'_>) -> fmt::Result {
        f.write_str(&self.0)
    }
}

impl std::error::Error for ConfigError {}

#[derive(Debug, Clone)]
pub struct ReportsConfig {
    pub listen: String,
    pub data_dir: PathBuf,
    pub trust_cf_header: bool,
    pub allowed_origins: Vec<String>,
    pub pow_difficulty: u8,
    pub max_body_bytes: usize,
    pub max_uncompressed_bytes: usize,
    pub max_connections: usize,
    pub ip_limit_10m: usize,
    pub ip_limit_24h: usize,
    pub global_limit_1h: usize,
    pub global_limit_24h: usize,
    pub max_dupes_per_sig_24h: usize,
    pub max_storage_bytes: u64,
    pub max_reports: usize,
    pub min_free_bytes: u64,
    pub header_timeout: Duration,
    pub body_timeout: Duration,
    pub write_timeout: Duration,
    pub max_header_bytes: usize,
}

impl Default for ReportsConfig {
    fn default() -> Self {
        Self {
            listen: DEFAULT_LISTEN.to_owned(),
            data_dir: PathBuf::from(DEFAULT_DATA_DIR),
            trust_cf_header: true,
            allowed_origins: vec![DEFAULT_ALLOWED_ORIGIN.to_owned()],
            pow_difficulty: DEFAULT_POW_DIFFICULTY,
            max_body_bytes: MAX_BODY_BYTES,
            max_uncompressed_bytes: MAX_UNCOMPRESSED_BYTES,
            max_connections: DEFAULT_MAX_CONNECTIONS,
            ip_limit_10m: DEFAULT_IP_LIMIT_10M,
            ip_limit_24h: DEFAULT_IP_LIMIT_24H,
            global_limit_1h: DEFAULT_GLOBAL_LIMIT_1H,
            global_limit_24h: DEFAULT_GLOBAL_LIMIT_24H,
            max_dupes_per_sig_24h: DEFAULT_MAX_DUPES_PER_SIG_24H,
            max_storage_bytes: DEFAULT_MAX_STORAGE_BYTES,
            max_reports: DEFAULT_MAX_REPORTS,
            min_free_bytes: DEFAULT_MIN_FREE_BYTES,
            header_timeout: DEFAULT_HEADER_TIMEOUT,
            body_timeout: DEFAULT_BODY_TIMEOUT,
            write_timeout: DEFAULT_WRITE_TIMEOUT,
            max_header_bytes: DEFAULT_MAX_HEADER_BYTES,
        }
    }
}

impl ReportsConfig {
    pub fn load(path: &Path) -> Result<Self, ConfigError> {
        let text = std::fs::read_to_string(path)
            .map_err(|e| ConfigError(format!("config {}: {e}", path.display())))?;
        Self::parse(&text).map_err(|e| ConfigError(format!("config {}: {e}", path.display())))
    }

    pub fn parse(text: &str) -> Result<Self, ConfigError> {
        let doc = toml_edit::Document::parse(text.to_owned())
            .map_err(|e| ConfigError(format!("invalid TOML: {e}")))?;
        let mut keys = TableKeys::new(doc.as_table());
        let defaults = Self::default();

        let listen = opt_str(&mut keys, "listen", &defaults.listen)?;
        let data_dir = PathBuf::from(opt_str(
            &mut keys,
            "data_dir",
            defaults.data_dir.to_str().unwrap_or(DEFAULT_DATA_DIR),
        )?);
        let trust_cf_header = opt_bool(&mut keys, "trust_cf_header", defaults.trust_cf_header)?;
        let allowed_origins = match keys.get("allowed_origins") {
            None => defaults.allowed_origins,
            Some(item) => {
                let arr = item
                    .as_array()
                    .ok_or_else(|| ConfigError("allowed_origins: not an array".to_owned()))?;
                let mut out = Vec::with_capacity(arr.len());
                for val in arr.iter() {
                    let s = val
                        .as_str()
                        .ok_or_else(|| ConfigError("allowed_origins: not a string".to_owned()))?;
                    out.push(s.to_owned());
                }
                out
            }
        };

        let pow_difficulty = opt_u8(&mut keys, "pow_difficulty", defaults.pow_difficulty)?;
        let max_body_bytes = opt_usize(&mut keys, "max_body_bytes", defaults.max_body_bytes)?;
        let max_uncompressed_bytes = opt_usize(
            &mut keys,
            "max_uncompressed_bytes",
            defaults.max_uncompressed_bytes,
        )?;
        let max_connections = opt_usize(&mut keys, "max_connections", defaults.max_connections)?;

        let ip_limit_10m = opt_usize(&mut keys, "ip_limit_10m", defaults.ip_limit_10m)?;
        let ip_limit_24h = opt_usize(&mut keys, "ip_limit_24h", defaults.ip_limit_24h)?;
        let global_limit_1h = opt_usize(&mut keys, "global_limit_1h", defaults.global_limit_1h)?;
        let global_limit_24h = opt_usize(&mut keys, "global_limit_24h", defaults.global_limit_24h)?;
        let max_dupes_per_sig_24h = opt_usize(
            &mut keys,
            "max_dupes_per_sig_24h",
            defaults.max_dupes_per_sig_24h,
        )?;

        let max_storage_bytes =
            opt_u64(&mut keys, "max_storage_bytes", defaults.max_storage_bytes)?;
        let max_reports = opt_usize(&mut keys, "max_reports", defaults.max_reports)?;
        let min_free_bytes = opt_u64(&mut keys, "min_free_bytes", defaults.min_free_bytes)?;

        keys.finish()?;

        let config = Self {
            listen,
            data_dir,
            trust_cf_header,
            allowed_origins,
            pow_difficulty,
            max_body_bytes,
            max_uncompressed_bytes,
            max_connections,
            ip_limit_10m,
            ip_limit_24h,
            global_limit_1h,
            global_limit_24h,
            max_dupes_per_sig_24h,
            max_storage_bytes,
            max_reports,
            min_free_bytes,
            ..defaults
        };
        config.validate()?;
        Ok(config)
    }

    pub fn validate(&self) -> Result<(), ConfigError> {
        if self.pow_difficulty > 32 {
            return Err(ConfigError(format!(
                "pow_difficulty {} exceeds maximum 32",
                self.pow_difficulty
            )));
        }
        if self.max_body_bytes == 0 {
            return Err(ConfigError("max_body_bytes must be > 0".to_owned()));
        }
        if self.max_uncompressed_bytes == 0 {
            return Err(ConfigError("max_uncompressed_bytes must be > 0".to_owned()));
        }
        if self.max_connections == 0 {
            return Err(ConfigError("max_connections must be > 0".to_owned()));
        }
        if self.max_header_bytes < 256 {
            return Err(ConfigError("max_header_bytes must be >= 256".to_owned()));
        }
        for origin in &self.allowed_origins {
            if origin.trim() == "*" {
                return Err(ConfigError(
                    "allowed_origins must not contain wildcard '*'".to_owned(),
                ));
            }
            if origin.bytes().any(|b| b <= 0x1f || b == 0x7f) {
                return Err(ConfigError(
                    "allowed_origins must not contain control characters".to_owned(),
                ));
            }
        }
        Ok(())
    }

    pub fn is_origin_allowed(&self, origin: &str) -> bool {
        if origin == "*" {
            return false;
        }
        self.allowed_origins
            .iter()
            .any(|allowed| allowed != "*" && allowed == origin)
    }
}

struct TableKeys<'a> {
    table: &'a dyn toml_edit::TableLike,
    seen: BTreeSet<&'static str>,
}

impl<'a> TableKeys<'a> {
    fn new(table: &'a dyn toml_edit::TableLike) -> Self {
        Self {
            table,
            seen: BTreeSet::new(),
        }
    }

    fn get(&mut self, key: &'static str) -> Option<&'a toml_edit::Item> {
        self.seen.insert(key);
        self.table.get(key)
    }

    fn finish(self) -> Result<(), ConfigError> {
        for (key, _) in self.table.iter() {
            if !self.seen.contains(key) {
                return Err(ConfigError(format!("unknown key {key:?}")));
            }
        }
        Ok(())
    }
}

fn opt_str(
    keys: &mut TableKeys<'_>,
    key: &'static str,
    default: &str,
) -> Result<String, ConfigError> {
    match keys.get(key) {
        None => Ok(default.to_owned()),
        Some(item) => item
            .as_str()
            .map(str::to_owned)
            .ok_or_else(|| ConfigError(format!("{key}: not a string"))),
    }
}

fn opt_bool(
    keys: &mut TableKeys<'_>,
    key: &'static str,
    default: bool,
) -> Result<bool, ConfigError> {
    match keys.get(key) {
        None => Ok(default),
        Some(item) => item
            .as_bool()
            .ok_or_else(|| ConfigError(format!("{key}: not a boolean"))),
    }
}

fn opt_u8(keys: &mut TableKeys<'_>, key: &'static str, default: u8) -> Result<u8, ConfigError> {
    match keys.get(key) {
        None => Ok(default),
        Some(item) => {
            let v = item
                .as_integer()
                .ok_or_else(|| ConfigError(format!("{key}: not an integer")))?;
            u8::try_from(v).map_err(|_| ConfigError(format!("{key}: out of u8 range")))
        }
    }
}

fn opt_usize(
    keys: &mut TableKeys<'_>,
    key: &'static str,
    default: usize,
) -> Result<usize, ConfigError> {
    match keys.get(key) {
        None => Ok(default),
        Some(item) => {
            let v = item
                .as_integer()
                .ok_or_else(|| ConfigError(format!("{key}: not an integer")))?;
            usize::try_from(v).map_err(|_| ConfigError(format!("{key}: must be non-negative")))
        }
    }
}

fn opt_u64(keys: &mut TableKeys<'_>, key: &'static str, default: u64) -> Result<u64, ConfigError> {
    match keys.get(key) {
        None => Ok(default),
        Some(item) => {
            let v = item
                .as_integer()
                .ok_or_else(|| ConfigError(format!("{key}: not an integer")))?;
            u64::try_from(v).map_err(|_| ConfigError(format!("{key}: must be non-negative")))
        }
    }
}

#[cfg(test)]
mod tests {
    use super::*;

    #[test]
    fn parse_empty_uses_spec_defaults() {
        let cfg = ReportsConfig::parse("").unwrap();
        assert_eq!(cfg.listen, "0.0.0.0:8082");
        assert_eq!(cfg.data_dir, PathBuf::from("/reports"));
        assert!(cfg.trust_cf_header);
        assert_eq!(cfg.allowed_origins, vec!["https://myth.beaz.dev"]);
        assert_eq!(cfg.pow_difficulty, 16);
        assert_eq!(cfg.max_body_bytes, 4_194_304);
        assert_eq!(cfg.max_uncompressed_bytes, 8_388_608);
        assert_eq!(cfg.max_connections, 16);
        assert_eq!(cfg.ip_limit_10m, 3);
        assert_eq!(cfg.ip_limit_24h, 10);
        assert_eq!(cfg.global_limit_1h, 30);
        assert_eq!(cfg.global_limit_24h, 100);
        assert_eq!(cfg.max_dupes_per_sig_24h, 10);
        assert_eq!(cfg.max_storage_bytes, 536_870_912);
        assert_eq!(cfg.max_reports, 500);
        assert_eq!(cfg.min_free_bytes, 2_147_483_648);
    }

    #[test]
    fn rejects_unknown_keys_and_wildcard_origin() {
        assert!(ReportsConfig::parse("unknown_option = 1").is_err());
        assert!(ReportsConfig::parse(r#"allowed_origins = ["*"]"#).is_err());
        assert!(ReportsConfig::parse("pow_difficulty = 33").is_err());
        assert!(ReportsConfig::parse("max_connections = 0").is_err());
    }
}
