mod gpu;
mod weights;

pub use gpu::{Rife46Gpu, Rife46Output};
pub use weights::Rife46Weights;

/// Default download URL for the compact f16 `rife46.m2rw` weights archive.
/// Overridable via `SPRITE_INTERP_WEIGHTS_URL`.
pub const DEFAULT_WEIGHTS_URL: Option<&str> =
    Some("https://github.com/bbeazley/mandrake/releases/download/weights-v1/rife46.m2rw");
/// Upstream Practical-RIFE / vs-rife MIT weights fallback when `DEFAULT_WEIGHTS_URL` is `None`.
pub const RIFE46_WEIGHTS_URL: &str =
    "https://github.com/HolyWu/vs-rife/releases/download/model/flownet_v4.6.pkl";
pub const RIFE46_PKL_SHA256: &str =
    "008646e761f0e67cb77f0c6c44cfe3c3e5a05d9d9465311b9681ca650ce030db";
pub const RIFE46_M2RW_SHA256: &str =
    "cf7f2a5f98737c20c79134e4a0ee8ece6b84de303226c605ff9a3cd311a73a9b";
pub const RIFE46_M2RW_FILE: &str = "rife46.m2rw";

pub const RIFE46_SHADER_SRC: &str = include_str!("../../shaders/rife46.wgsl");

pub(super) const BLOCK_SPECS: [(usize, usize, f32); 4] =
    [(7, 192, 8.0), (12, 128, 4.0), (12, 96, 2.0), (12, 64, 1.0)];

pub(super) const RES_BLOCKS: usize = 8;
pub(super) const LAST_CONV_OUT: usize = 24;
pub(super) const LAST_CONV_USED_OUT: usize = 20;
