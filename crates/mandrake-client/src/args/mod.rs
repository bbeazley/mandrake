mod parsers;
mod policy;
mod types;

#[cfg(test)]
mod tests;

pub(crate) use parsers::parse_game;
pub(crate) use policy::*;
#[cfg(test)]
pub(crate) use types::{Ao, DetailTextures, HdSprites, ReflectionSoftEdge};
pub use types::{Args, AsyncStreaming, HrtfMode, M3Ragdolls, ReverbMode, Sound3d};
pub(crate) use types::{
    BudgetOverlay, CutsceneHd, DEFAULT_STREAM_BUDGET_MB, EnhancementPackSelection, Fire, Fog,
    ForceEnd, HdrMode, Lighting, MAX_STREAM_BUDGET_MB, MIN_STREAM_BUDGET_MB, PluginAutoFetch,
    ScriptStep, TenBit, TflExtras, Vsync, Water,
};
