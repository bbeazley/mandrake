#[cfg(not(target_arch = "wasm32"))]
use std::io;
#[cfg(not(target_arch = "wasm32"))]
use std::path::{Path, PathBuf};

#[cfg(not(target_arch = "wasm32"))]
use mandrake_common::report::{running_lock_path, unix_timestamp_secs};

#[cfg(not(target_arch = "wasm32"))]
pub struct RunningSentinel {
    path: Option<PathBuf>,
}

#[cfg(target_arch = "wasm32")]
pub struct RunningSentinel;

impl RunningSentinel {
    #[cfg(not(target_arch = "wasm32"))]
    pub fn acquire() -> Option<Self> {
        if cfg!(test) {
            return None;
        }
        let config_dir = crate::user_dirs::config_dir()?;
        Self::acquire_in(&config_dir).ok()
    }

    #[cfg(target_arch = "wasm32")]
    pub fn acquire() -> Option<Self> {
        None
    }

    #[cfg(not(target_arch = "wasm32"))]
    pub fn acquire_in(config_dir: &Path) -> io::Result<Self> {
        let path = running_lock_path(config_dir);
        let payload = format!(
            "pid={}\nstarted_at={}\n",
            std::process::id(),
            unix_timestamp_secs()
        );
        mandrake_common::desktop::write_replacing(&path, payload)?;
        Ok(Self { path: Some(path) })
    }
}

#[cfg(not(target_arch = "wasm32"))]
impl Drop for RunningSentinel {
    fn drop(&mut self) {
        if let Some(path) = self.path.take() {
            let _ = std::fs::remove_file(path);
        }
    }
}

#[cfg(not(target_arch = "wasm32"))]
pub fn has_stale_running_sentinel(config_dir: &Path) -> bool {
    running_lock_path(config_dir).is_file()
}

#[cfg(not(target_arch = "wasm32"))]
pub fn clear_running_sentinel(config_dir: &Path) {
    let _ = std::fs::remove_file(running_lock_path(config_dir));
}
