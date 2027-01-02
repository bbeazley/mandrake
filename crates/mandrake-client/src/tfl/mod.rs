mod dev_console_host;
mod game_scene;
mod headless;
mod input;
pub mod metaserver;
mod replay_theater;
mod scene;
mod shell;

#[cfg(test)]
mod view_tests;
#[cfg(test)]
mod window_tests;

pub(crate) use scene::{tag_blend_table, tfl_landscape_texels, tfl_region, world_frame};
#[cfg(not(target_arch = "wasm32"))]
pub(crate) use shell::{NETWORK_GAME_MODE, run_tfl_spectator_window};
pub(crate) use shell::{run_tfl, run_tfl_net_window};
