mod atomic_write;
mod dialogs;
mod launch;
#[cfg(test)]
mod tests;

pub use atomic_write::{write_replacing, write_replacing_private};
pub use dialogs::{
    DialogKind, open_in_os, open_url, pick_folder, pick_open_file, pick_open_file_multi_ext,
    pick_open_files, pick_open_image_file, pick_save_file, show_message_dialog,
};
pub use launch::{
    BoundedTailBuffer, ENV_LAUNCHED_BY_LAUNCHER, LaunchCommand, LaunchOutcome,
    STDERR_RING_CAPACITY, quote_arg, read_bounded_tail, resolve_ballistic_binary,
    resolve_ballistic_binary_from, resolve_mandrake_binary, resolve_mandrake_binary_from,
    resolve_mandrake_launcher_binary, resolve_mandrake_launcher_binary_from, resolve_server_binary,
    resolve_server_binary_from, run_mandrake_blocking, run_mandrake_blocking_with_env,
    spawn_detached_command, truncate_stderr_tail,
};

#[cfg(any(test, target_os = "windows"))]
pub(crate) use dialogs::clean_extensions;
#[cfg(target_os = "windows")]
pub(crate) use dialogs::sanitize_dialog_text;
