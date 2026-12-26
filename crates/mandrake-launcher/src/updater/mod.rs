mod github;
mod install;
mod location;
mod tar;
mod version;

#[cfg(test)]
mod tests;

pub use github::{
    CURRENT_VERSION, GITHUB_RELEASES_API_URL, GITHUB_RELEASES_PAGE_URL, ReleaseAsset, ReleaseInfo,
    download_file_with_sha256, fetch_checksums_text, fetch_latest_release, lookup_sha256sum,
    parse_github_release, sha256_file_hex, verify_sha256_digest,
};
pub(crate) use github::{is_valid_sha256_hex, verify_sha256_hex};
pub use install::{
    download_verify_and_install, install_linux_tar_gz, install_macos_staged, install_macos_zip,
    install_windows_zip,
};
pub use location::{
    InstallLocation, InstallOutcome, check_can_self_update, check_can_self_update_current,
    check_install_writable, cleanup_stale_backups_for_current_exe, cleanup_stale_backups_in,
    detect_install_location, forwarded_relaunch_args, forwarded_relaunch_args_with_overrides,
    is_allowed_macos_bundle, is_allowed_release_file, looks_like_dev_build, relaunch_launcher,
    relaunch_launcher_with_overrides,
};
pub use mandrake_common::report::{Sha256, hex_encode, sha256_hex};
pub use tar::{TarExtractedEntry, extract_tar_gz_to_dir, extract_tar_reader_to_dir};
pub use version::{ArchiveFormat, ReleaseTarget, SemVer, is_newer_version};
