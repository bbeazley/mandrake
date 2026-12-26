pub(crate) use mandrake_view::billboard::*;

mod atlas;
mod atlas_pack;
mod mipmap;
mod multi_shard;
mod renderer;
#[cfg(test)]
mod tests;

pub use atlas::{
    AtlasBudget, AtlasFrameRef, AtlasShard, BILLBOARD_INSTANCE_ATTRIBS, PreparedAtlasCell,
    TextureAtlas, atlas_max_cell_dim, build_atlas_cell_rgba, build_atlas_pages,
    create_atlas_from_collection, create_atlas_from_images, create_atlas_from_images_with_offsets,
    create_atlas_from_images_with_offsets_max_dim,
    create_atlas_from_images_with_offsets_with_budget, create_atlas_from_shared_images,
    create_atlas_from_shared_images_with_budget, create_atlas_from_shared_images_with_progress,
    create_texture_from_rgba, frame_to_rgba_image, grow_atlas_append,
    grow_atlas_append_with_budget, grow_atlas_from_images_with_offsets,
    grow_atlas_from_images_with_offsets_max_dim, grow_atlas_from_images_with_offsets_with_budget,
    write_rgba8_rows, write_rgba8_rows_layer,
};
pub use mipmap::{downsample_mip_level, sprite_mip_chain};
pub use multi_shard::{MULTI_ATLAS_SLOTS, UNUSED_ATLAS_SLOT_KEY, for_each_multi_shard_chunk};
pub use renderer::{BillboardRenderer, MultiBillboardDraw, MultiReflectionDraw};
