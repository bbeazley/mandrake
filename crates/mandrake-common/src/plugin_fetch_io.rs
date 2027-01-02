#[cfg(not(target_arch = "wasm32"))]
use std::fs::{self, File};
#[cfg(not(target_arch = "wasm32"))]
use std::io::{Read, Write};
use std::path::Path;
#[cfg(not(target_arch = "wasm32"))]
use std::path::PathBuf;
#[cfg(not(target_arch = "wasm32"))]
use std::sync::atomic::{AtomicBool, AtomicU64, Ordering};
#[cfg(not(target_arch = "wasm32"))]
use std::time::{Duration, SystemTime};

use crate::VirtualFileSystem;
use crate::plugin_registry::{ParsedUrl, validate_fetch_url, validate_redirect_target_url};
#[cfg(not(target_arch = "wasm32"))]
use crate::plugin_registry::{PluginRegistryManifest, resolve_redirect_url};

pub const MAX_HTTP_REDIRECTS: usize = 5;
pub const MANIFEST_CACHE_TTL_SECS: u64 = 15 * 60;
pub const PLUGIN_REGISTRY_SIDECAR_NAMES: &[&str] = &[
    "plugin-registry.toml",
    "plugin-registry.json",
    "plugin_registry.json",
];

#[derive(Clone, Debug)]
pub struct FetchUrlPolicy {
    pub allowed_hosts: Vec<String>,
    pub allow_insecure_loopback_http: bool,
    pub allow_external_redirects: bool,
}

impl FetchUrlPolicy {
    pub fn production(allowed_hosts: Vec<String>) -> Self {
        Self {
            allowed_hosts,
            allow_insecure_loopback_http: false,
            allow_external_redirects: false,
        }
    }

    pub fn for_loopback_tests(allowed_hosts: Vec<String>) -> Self {
        Self {
            allowed_hosts,
            allow_insecure_loopback_http: true,
            allow_external_redirects: false,
        }
    }

    pub fn with_external_redirects(mut self, allow: bool) -> Self {
        self.allow_external_redirects = allow;
        self
    }

    pub fn validate_url(&self, url: &str) -> Result<ParsedUrl, String> {
        validate_fetch_url(url, &self.allowed_hosts, self.allow_insecure_loopback_http)
            .map_err(|e| e.to_string())
    }

    pub fn validate_redirect_url(&self, url: &str) -> Result<ParsedUrl, String> {
        if self.allow_external_redirects {
            validate_redirect_target_url(url, self.allow_insecure_loopback_http)
                .map_err(|e| e.to_string())
        } else {
            self.validate_url(url)
        }
    }
}

pub fn resolve_existing_ci_vfs_path(
    vfs: &dyn VirtualFileSystem,
    dir: &str,
    file_name: &str,
) -> String {
    let dir_clean = dir.trim_end_matches(['/', '\\']);
    if let Some(found) = crate::fs_ci::vfs_find_ci_child_file(vfs, Path::new(dir_clean), file_name)
    {
        return found.to_string_lossy().into_owned();
    }
    if dir_clean.is_empty() {
        file_name.to_owned()
    } else {
        format!("{dir_clean}/{file_name}")
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub fn resolve_existing_ci_path(dir: &Path, file_name: &str) -> PathBuf {
    crate::fs_ci::find_ci_child(dir, file_name).unwrap_or_else(|| dir.join(file_name))
}

#[cfg(not(target_arch = "wasm32"))]
pub fn resolve_plugin_registry_sidecar(config_dir: &Path) -> PathBuf {
    for &name in PLUGIN_REGISTRY_SIDECAR_NAMES {
        let candidate = config_dir.join(name);
        if candidate.is_file() {
            return candidate;
        }
    }
    config_dir.join(PLUGIN_REGISTRY_SIDECAR_NAMES[0])
}

#[cfg(not(target_arch = "wasm32"))]
pub fn plugin_registry_cache_path_in_dir(config_dir: &Path, registry_url: &str) -> PathBuf {
    let mut hasher = crate::report::Sha256::new();
    hasher.update(registry_url.trim().as_bytes());
    let key = crate::report::hex_encode(&hasher.finalize());
    config_dir
        .join("cache")
        .join(format!("plugin_registry_{}.json", &key[..16]))
}

#[cfg(not(target_arch = "wasm32"))]
#[derive(Clone, Debug)]
pub struct HttpResponseHead {
    pub status: u16,
    pub location: Option<String>,
    pub content_length: Option<u64>,
}

#[cfg(not(target_arch = "wasm32"))]
pub fn http_get_with_validated_redirects<R>(
    initial_url: &str,
    policy: &FetchUrlPolicy,
    mut send_get: impl FnMut(&str) -> Result<(HttpResponseHead, R), String>,
) -> Result<(String, HttpResponseHead, R), String> {
    let mut current_url = initial_url.trim().to_owned();
    let mut parsed = policy.validate_url(&current_url)?;
    for hop in 0..=MAX_HTTP_REDIRECTS {
        let (head, resp) = send_get(&current_url)?;
        if matches!(head.status, 301 | 302 | 303 | 307 | 308) {
            if hop == MAX_HTTP_REDIRECTS {
                return Err(format!(
                    "too many redirects (exceeded limit of {MAX_HTTP_REDIRECTS}) starting from {initial_url}"
                ));
            }
            let location = head
                .location
                .as_deref()
                .ok_or_else(|| format!("redirect HTTP {} missing Location header", head.status))?;
            let next_url = resolve_redirect_url(&parsed, location).map_err(|e| e.to_string())?;
            parsed = policy.validate_redirect_url(&next_url)?;
            current_url = next_url;
            continue;
        }
        if head.status != 200 {
            return Err(format!(
                "server returned HTTP {} for {current_url}",
                head.status
            ));
        }
        return Ok((current_url, head, resp));
    }
    Err(format!("too many redirects from {initial_url}"))
}

#[cfg(not(target_arch = "wasm32"))]
pub fn read_bounded_stream(
    reader: &mut dyn Read,
    content_length: Option<u64>,
    max_bytes: u64,
    cancel: Option<&AtomicBool>,
) -> Result<Vec<u8>, String> {
    if let Some(len) = content_length
        && len > max_bytes
    {
        return Err(format!(
            "response size {len} bytes exceeds limit of {max_bytes}"
        ));
    }
    let mut out = Vec::new();
    let mut buf = [0u8; 16 * 1024];
    loop {
        if cancel.is_some_and(|c| c.load(Ordering::SeqCst)) {
            return Err("cancelled".to_owned());
        }
        let n = reader
            .read(&mut buf)
            .map_err(|e| format!("failed reading HTTP body: {e}"))?;
        if n == 0 {
            break;
        }
        let next_len = (out.len() as u64).saturating_add(n as u64);
        if next_len > max_bytes {
            return Err(format!("response exceeded limit of {max_bytes} bytes"));
        }
        out.extend_from_slice(&buf[..n]);
    }
    Ok(out)
}

#[cfg(not(target_arch = "wasm32"))]
pub struct StagingPartFile {
    path: PathBuf,
}

#[cfg(not(target_arch = "wasm32"))]
impl StagingPartFile {
    pub fn create(dir: &Path, prefix: &str) -> Result<(Self, File), String> {
        static PART_SEQ: AtomicU64 = AtomicU64::new(0);
        fs::create_dir_all(dir).map_err(|e| format!("{}: {e}", dir.display()))?;
        let pid = std::process::id();
        loop {
            let seq = PART_SEQ.fetch_add(1, Ordering::Relaxed);
            let path = dir.join(format!(".{prefix}-{pid}-{seq}.part"));
            match fs::OpenOptions::new()
                .write(true)
                .create_new(true)
                .open(&path)
            {
                Ok(file) => return Ok((Self { path }, file)),
                Err(e) if e.kind() == std::io::ErrorKind::AlreadyExists => continue,
                Err(e) => return Err(format!("{}: {e}", path.display())),
            }
        }
    }

    pub fn path(&self) -> &Path {
        &self.path
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for StagingPartFile {
    fn drop(&mut self) {
        let _ = fs::remove_file(&self.path);
    }
}

#[cfg(not(target_arch = "wasm32"))]
#[allow(clippy::too_many_arguments)]
pub fn stream_to_staging_file(
    reader: &mut dyn Read,
    mut part_file: File,
    label: &str,
    content_length: Option<u64>,
    expected_size: u64,
    max_bytes: u64,
    cancel: Option<&AtomicBool>,
    on_progress: &mut dyn FnMut(u64, u64),
) -> Result<u64, String> {
    if let Some(len) = content_length
        && len > max_bytes
    {
        return Err(format!(
            "{label}: response Content-Length {len} exceeds cap of {max_bytes} bytes"
        ));
    }
    let expected_total = if expected_size > 0 {
        expected_size
    } else {
        content_length.unwrap_or(0)
    };
    on_progress(0, expected_total);

    let mut buf = [0u8; 32 * 1024];
    let mut downloaded = 0u64;
    loop {
        if cancel.is_some_and(|c| c.load(Ordering::SeqCst)) {
            return Err("cancelled".to_owned());
        }
        let n = reader
            .read(&mut buf)
            .map_err(|e| format!("failed downloading {label}: {e}"))?;
        if n == 0 {
            break;
        }
        downloaded = downloaded.saturating_add(n as u64);
        if downloaded > max_bytes {
            return Err(format!(
                "{label}: downloaded stream exceeds cap of {max_bytes} bytes"
            ));
        }
        part_file
            .write_all(&buf[..n])
            .map_err(|e| format!("failed writing staging file: {e}"))?;
        on_progress(downloaded, expected_total.max(downloaded));
    }
    part_file
        .sync_all()
        .map_err(|e| format!("failed flushing staging file: {e}"))?;
    drop(part_file);

    if expected_size > 0 && downloaded != expected_size {
        return Err(format!(
            "{label}: downloaded size {downloaded} bytes does not match manifest size {expected_size} bytes"
        ));
    }
    Ok(downloaded)
}

#[cfg(not(target_arch = "wasm32"))]
pub fn read_cached_manifest_if_fresh(
    cache_path: &Path,
    parse_manifest: fn(&[u8]) -> Result<PluginRegistryManifest, String>,
) -> Option<PluginRegistryManifest> {
    let meta = fs::metadata(cache_path).ok()?;
    let modified = meta.modified().ok()?;
    let age = SystemTime::now().duration_since(modified).ok()?;
    if age > Duration::from_secs(MANIFEST_CACHE_TTL_SECS) {
        return None;
    }
    let bytes = fs::read(cache_path).ok()?;
    parse_manifest(&bytes).ok()
}

#[cfg(not(target_arch = "wasm32"))]
pub fn write_manifest_cache(cache_path: &Path, manifest: &PluginRegistryManifest) {
    let Ok(bytes) = manifest.to_json_vec() else {
        return;
    };
    let _ = crate::desktop::write_replacing(cache_path, &bytes);
}

#[cfg(not(target_arch = "wasm32"))]
#[allow(clippy::too_many_arguments)]
pub fn fetch_manifest_with_sidecar_and_cache(
    registry_url: &str,
    cache_path: Option<&Path>,
    sidecar_path: Option<&Path>,
    policy: &FetchUrlPolicy,
    force_refresh: bool,
    empty_url_err: &str,
    parse_manifest: fn(&[u8]) -> Result<PluginRegistryManifest, String>,
    fetch_remote: impl FnOnce(&str) -> Result<Vec<u8>, String>,
) -> Result<PluginRegistryManifest, String> {
    let trimmed_url = registry_url.trim();
    if trimmed_url.is_empty() {
        if let Some(sidecar) = sidecar_path
            && sidecar.is_file()
        {
            let bytes = fs::read(sidecar).map_err(|e| format!("{}: {e}", sidecar.display()))?;
            return parse_manifest(&bytes);
        }
        return Err(empty_url_err.to_owned());
    }

    policy.validate_url(trimmed_url)?;
    if !force_refresh
        && let Some(cache) = cache_path
        && let Some(cached) = read_cached_manifest_if_fresh(cache, parse_manifest)
    {
        return Ok(cached);
    }

    let fetch_res = (|| -> Result<PluginRegistryManifest, String> {
        let bytes = fetch_remote(trimmed_url)?;
        let manifest = parse_manifest(&bytes)?;
        if let Some(cache) = cache_path {
            write_manifest_cache(cache, &manifest);
        }
        Ok(manifest)
    })();

    if fetch_res.is_err()
        && let Some(cache) = cache_path
        && cache.is_file()
        && let Ok(bytes) = fs::read(cache)
        && let Ok(stale) = parse_manifest(&bytes)
    {
        return Ok(stale);
    }
    fetch_res
}

#[cfg(test)]
mod tests {
    use super::*;
    use crate::MemoryVfs;

    #[test]
    fn vfs_case_insensitive_lookup_reuses_existing_casing() {
        struct CaseInsensitiveFileVfs {
            files: Vec<String>,
            list_enabled: bool,
        }

        impl VirtualFileSystem for CaseInsensitiveFileVfs {
            fn read_file(&self, path: &str) -> Result<Vec<u8>, crate::M2Error> {
                Err(crate::M2Error::Io(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    path,
                )))
            }

            fn open_reader(
                &self,
                path: &str,
            ) -> Result<Box<dyn crate::SeekableRead + Send>, crate::M2Error> {
                Err(crate::M2Error::Io(std::io::Error::new(
                    std::io::ErrorKind::NotFound,
                    path,
                )))
            }

            fn exists(&self, path: &str) -> bool {
                self.is_file(path)
            }

            fn is_file(&self, path: &str) -> bool {
                self.files.iter().any(|f| f.eq_ignore_ascii_case(path))
            }

            fn list_dir(&self, dir: &str) -> Vec<String> {
                if !self.list_enabled {
                    return Vec::new();
                }
                let prefix = format!("{}/", dir.trim_end_matches('/'));
                self.files
                    .iter()
                    .filter(|f| {
                        f.len() > prefix.len() && f[..prefix.len()].eq_ignore_ascii_case(&prefix)
                    })
                    .cloned()
                    .collect()
            }
        }

        let vfs = MemoryVfs::new();
        vfs.insert("/game/plugins/chimera", b"old".to_vec());
        assert_eq!(
            resolve_existing_ci_vfs_path(&vfs, "/game/plugins", "Chimera"),
            "/game/plugins/chimera"
        );
        assert_eq!(
            resolve_existing_ci_vfs_path(&vfs, "/game/plugins", "NewMod"),
            "/game/plugins/NewMod"
        );

        vfs.insert("/game/plugins/Chimera", b"upper".to_vec());
        assert_eq!(
            resolve_existing_ci_vfs_path(&vfs, "/game/plugins", "chimera"),
            "/game/plugins/chimera"
        );
        assert_eq!(
            resolve_existing_ci_vfs_path(&vfs, "/game/plugins", "Chimera"),
            "/game/plugins/Chimera"
        );
        assert_eq!(
            resolve_existing_ci_vfs_path(&vfs, "/game/plugins", "CHIMERA"),
            "/game/plugins/Chimera"
        );

        let ci_vfs = CaseInsensitiveFileVfs {
            files: vec!["/game/plugins/Chimera".to_owned()],
            list_enabled: true,
        };
        assert!(ci_vfs.is_file("/game/plugins/chimera"));
        assert_eq!(
            resolve_existing_ci_vfs_path(&ci_vfs, "/game/plugins", "chimera"),
            "/game/plugins/Chimera"
        );

        let no_list_ci_vfs = CaseInsensitiveFileVfs {
            files: vec!["/game/plugins/Chimera".to_owned()],
            list_enabled: false,
        };
        assert_eq!(
            resolve_existing_ci_vfs_path(&no_list_ci_vfs, "/game/plugins", "chimera"),
            "/game/plugins/chimera"
        );
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn disk_case_insensitive_lookup_preserves_on_disk_casing_and_prefers_exact() {
        let dir =
            std::env::temp_dir().join(format!("mandrake-common-ci-path-{}", std::process::id()));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        fs::write(dir.join("Chimera"), b"v1").unwrap();
        assert_eq!(
            resolve_existing_ci_path(&dir, "chimera"),
            dir.join("Chimera")
        );
        assert_eq!(
            resolve_existing_ci_path(&dir, "CHIMERA"),
            dir.join("Chimera")
        );
        assert_eq!(
            resolve_existing_ci_path(&dir, "Chimera"),
            dir.join("Chimera")
        );
        assert_eq!(resolve_existing_ci_path(&dir, "NewMod"), dir.join("NewMod"));
        assert_eq!(
            resolve_existing_ci_path(&dir.join("missing"), "NewMod"),
            dir.join("missing").join("NewMod")
        );

        fs::write(dir.join("chimera"), b"v2").unwrap();
        if fs::read_dir(&dir).unwrap().count() == 2 {
            assert_eq!(
                resolve_existing_ci_path(&dir, "chimera"),
                dir.join("chimera")
            );
            assert_eq!(
                resolve_existing_ci_path(&dir, "Chimera"),
                dir.join("Chimera")
            );
            assert_eq!(
                resolve_existing_ci_path(&dir, "CHIMERA"),
                dir.join("Chimera")
            );
        }

        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn sidecar_resolution_prefers_toml_then_hyphen_json_then_underscore_json() {
        let dir = std::env::temp_dir().join(format!(
            "mandrake-common-sidecar-order-{}",
            std::process::id()
        ));
        let _ = fs::remove_dir_all(&dir);
        fs::create_dir_all(&dir).unwrap();

        assert_eq!(
            resolve_plugin_registry_sidecar(&dir),
            dir.join("plugin-registry.toml")
        );

        fs::write(dir.join("plugin_registry.json"), b"{}").unwrap();
        assert_eq!(
            resolve_plugin_registry_sidecar(&dir),
            dir.join("plugin_registry.json")
        );

        fs::write(dir.join("plugin-registry.json"), b"{}").unwrap();
        assert_eq!(
            resolve_plugin_registry_sidecar(&dir),
            dir.join("plugin-registry.json")
        );

        fs::write(dir.join("plugin-registry.toml"), b"schema_version = 1\n").unwrap();
        assert_eq!(
            resolve_plugin_registry_sidecar(&dir),
            dir.join("plugin-registry.toml")
        );

        let _ = fs::remove_dir_all(&dir);
    }

    #[cfg(not(target_arch = "wasm32"))]
    #[test]
    fn redirects_enforce_allowlist_by_default_and_allow_https_cdn_when_opted_in() {
        let strict_policy = FetchUrlPolicy::production(vec!["tain.totalcodex.net".to_owned()]);
        let r2_url = "https://699e794559d0126e4c3e6ddd90576150.r2.cloudflarestorage.com/tain-storage/files/HM_RM05.zip";

        let err_external = http_get_with_validated_redirects(
            "https://tain.totalcodex.net/items/download/heroes-and-madmen-remix-v05",
            &strict_policy,
            |_| -> Result<(HttpResponseHead, ()), String> {
                Ok((
                    HttpResponseHead {
                        status: 302,
                        location: Some(r2_url.to_owned()),
                        content_length: None,
                    },
                    (),
                ))
            },
        )
        .unwrap_err();
        assert!(err_external.contains("allowed_hosts"), "{err_external}");

        let policy = strict_policy.with_external_redirects(true);

        // Allowlisted origin redirecting to external HTTPS object storage succeeds when opted in.
        let (final_url, _head, body) = http_get_with_validated_redirects(
            "https://tain.totalcodex.net/items/download/heroes-and-madmen-remix-v05",
            &policy,
            |url| {
                if url.contains("tain.totalcodex.net") {
                    Ok((
                        HttpResponseHead {
                            status: 302,
                            location: Some(r2_url.to_owned()),
                            content_length: None,
                        },
                        Vec::<u8>::new(),
                    ))
                } else {
                    Ok((
                        HttpResponseHead {
                            status: 200,
                            location: None,
                            content_length: Some(4),
                        },
                        b"zip!".to_vec(),
                    ))
                }
            },
        )
        .expect("HTTPS redirect from allowlisted origin should succeed when opted in");
        assert_eq!(final_url, r2_url);
        assert_eq!(body, b"zip!");

        // Unallowlisted initial origin is still rejected.
        let err_origin = http_get_with_validated_redirects(
            "https://untrusted.example/plugin.zip",
            &policy,
            |_| -> Result<(HttpResponseHead, ()), String> {
                unreachable!("must not contact untrusted origin")
            },
        )
        .unwrap_err();
        assert!(err_origin.contains("allowed_hosts"), "{err_origin}");

        // HTTP downgrade on redirect is still rejected.
        let err_http = http_get_with_validated_redirects(
            "https://tain.totalcodex.net/items/download/hm",
            &policy,
            |_| {
                Ok((
                    HttpResponseHead {
                        status: 302,
                        location: Some("http://cdn.example/hm.zip".to_owned()),
                        content_length: None,
                    },
                    (),
                ))
            },
        )
        .unwrap_err();
        assert!(err_http.contains("HTTPS"), "{err_http}");

        // SSRF IP on redirect is still rejected.
        let err_ssrf = http_get_with_validated_redirects(
            "https://tain.totalcodex.net/items/download/hm",
            &policy,
            |_| {
                Ok((
                    HttpResponseHead {
                        status: 302,
                        location: Some("https://169.254.169.254/latest/meta-data".to_owned()),
                        content_length: None,
                    },
                    (),
                ))
            },
        )
        .unwrap_err();
        assert!(err_ssrf.contains("private or reserved"), "{err_ssrf}");
    }
}
