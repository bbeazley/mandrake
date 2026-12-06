use anyhow::{Result, anyhow, bail};
use egui::{ColorImage, RichText, TextureHandle, TextureOptions, Vec2};
use mandrake_common::FourCC;
use mandrake_tag::m3::{TxstFormat, TxstStack, TxstTag, TxstTexture, collapse_terrain_detail};

use crate::catalog::{TagCatalog, TagKey};
use crate::importers::LoadedImage;
use crate::project::PluginProject;
use crate::theme::BallisticPalette;

pub const TXST_STACK_FLAG_DO_NOT_DOWNSAMPLE: u16 = 0x0001;

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum TxstUseKind {
    BaseColor = 0,
    DetailMask = 1,
    DetailTexture = 2,
    SkinBlend = 3,
    TeamLogoMask = 4,
    SkinGlowMask = 5,
    SkinReflectionMask = 6,
}

impl TxstUseKind {
    pub const ALL: [Self; 7] = [
        Self::BaseColor,
        Self::DetailMask,
        Self::DetailTexture,
        Self::SkinBlend,
        Self::TeamLogoMask,
        Self::SkinGlowMask,
        Self::SkinReflectionMask,
    ];

    pub fn from_u8(v: u8) -> Self {
        match v {
            0 => Self::BaseColor,
            1 => Self::DetailMask,
            2 => Self::DetailTexture,
            3 => Self::SkinBlend,
            4 => Self::TeamLogoMask,
            5 => Self::SkinGlowMask,
            6 => Self::SkinReflectionMask,
            _ => Self::BaseColor,
        }
    }

    pub const fn label(self) -> &'static str {
        match self {
            Self::BaseColor => "Base Colormap",
            Self::DetailMask => "Detail Mask",
            Self::DetailTexture => "Detail Texture",
            Self::SkinBlend => "Skin Blend",
            Self::TeamLogoMask => "Apply Team Logo (Logo Mask)",
            Self::SkinGlowMask => "Skin Glow Mask",
            Self::SkinReflectionMask => "Skin Reflection Mask",
        }
    }
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub struct TxstTextureInfo {
    pub origin: [i16; 2],
    pub du: [i16; 2],
    pub dv: [i16; 2],
    pub use_kind: TxstUseKind,
    pub layer_index: u8,
}

pub fn txst_texture_info(tex: &TxstTexture) -> TxstTextureInfo {
    TxstTextureInfo {
        origin: [
            (tex.metadata[0] >> 16) as i16,
            (tex.metadata[0] & 0xffff) as i16,
        ],
        du: [
            (tex.metadata[1] >> 16) as i16,
            (tex.metadata[1] & 0xffff) as i16,
        ],
        dv: [
            (tex.metadata[2] >> 16) as i16,
            (tex.metadata[2] & 0xffff) as i16,
        ],
        use_kind: TxstUseKind::from_u8((tex.flags >> 8) as u8),
        layer_index: (tex.flags & 0xff) as u8,
    }
}

pub fn set_txst_texture_info(tex: &mut TxstTexture, info: TxstTextureInfo) {
    let pack = |a: i16, b: i16| ((u32::from(a as u16)) << 16) | u32::from(b as u16);
    tex.metadata = [
        pack(info.origin[0], info.origin[1]),
        pack(info.du[0], info.du[1]),
        pack(info.dv[0], info.dv[1]),
    ];
    tex.flags = (u16::from(info.use_kind as u8) << 8) | u16::from(info.layer_index);
}

pub fn txst_format_channels(format: TxstFormat) -> usize {
    match format {
        TxstFormat::Raw8 | TxstFormat::Jpeg8 => 1,
        TxstFormat::RawRgb24 | TxstFormat::JpegRgb => 3,
        TxstFormat::RawRgba32 | TxstFormat::JpegRgba => 4,
        TxstFormat::Unknown(_) => 4,
    }
}

pub fn txst_format_label(format: TxstFormat) -> &'static str {
    match format {
        TxstFormat::Raw8 => "Raw 8-bit Luma",
        TxstFormat::Jpeg8 => "JPEG 8-bit Luma",
        TxstFormat::RawRgb24 => "Raw RGB24",
        TxstFormat::JpegRgb => "JPEG RGB",
        TxstFormat::RawRgba32 => "Raw RGBA32",
        TxstFormat::JpegRgba => "JPEG RGBA",
        TxstFormat::Unknown(_) => "Unknown",
    }
}

pub fn txst_recompress_texture(tex: &mut TxstTexture, jpeg_quality: Option<u8>) -> Result<()> {
    let channels = txst_format_channels(tex.format);
    let saved_flags = tex.flags;
    let saved_meta = tex.metadata;
    let w = tex.width;
    let h = tex.height;

    let rebuilt = match (channels, jpeg_quality) {
        (1, Some(q)) => {
            let luma = tex.decode_luma()?;
            TxstTexture::encode_jpeg_luma(w, h, &luma, q)?
        }
        (1, None) => {
            let luma = tex.decode_luma()?;
            TxstTexture {
                format: TxstFormat::Raw8,
                flags: saved_flags,
                width: w,
                height: h,
                metadata: saved_meta,
                data: luma,
            }
        }
        (3, Some(q)) => {
            let rgba = tex.decode_rgba()?;
            let mut rgb = Vec::with_capacity(usize::from(w) * usize::from(h) * 3);
            for px in rgba.as_chunks::<4>().0 {
                rgb.extend_from_slice(&px[0..3]);
            }
            TxstTexture::encode_jpeg_rgb(w, h, &rgb, q)?
        }
        (3, None) => {
            let rgba = tex.decode_rgba()?;
            let mut rgb = Vec::with_capacity(usize::from(w) * usize::from(h) * 3);
            for px in rgba.as_chunks::<4>().0 {
                rgb.extend_from_slice(&px[0..3]);
            }
            TxstTexture {
                format: TxstFormat::RawRgb24,
                flags: saved_flags,
                width: w,
                height: h,
                metadata: saved_meta,
                data: rgb,
            }
        }
        (_, Some(q)) => {
            let rgba = tex.decode_rgba()?;
            TxstTexture::encode_jpeg_rgba(w, h, &rgba, q)?
        }
        (_, None) => {
            let rgba = tex.decode_rgba()?;
            TxstTexture {
                format: TxstFormat::RawRgba32,
                flags: saved_flags,
                width: w,
                height: h,
                metadata: saved_meta,
                data: rgba,
            }
        }
    };

    tex.format = rebuilt.format;
    tex.flags = saved_flags;
    tex.metadata = saved_meta;
    tex.data = rebuilt.data;
    Ok(())
}

pub fn txst_recompress_stack(stack: &mut TxstStack, jpeg_quality: Option<u8>) -> Result<()> {
    for tex in &mut stack.textures {
        txst_recompress_texture(tex, jpeg_quality)?;
    }
    Ok(())
}

pub fn txst_recompress_all(txst: &mut TxstTag, jpeg_quality: Option<u8>) -> Result<()> {
    for stack in &mut txst.stacks {
        txst_recompress_stack(stack, jpeg_quality)?;
    }
    Ok(())
}

pub fn txst_preview_recompressed_size(
    tex: &TxstTexture,
    jpeg_quality: Option<u8>,
) -> Result<usize> {
    let mut clone = tex.clone();
    txst_recompress_texture(&mut clone, jpeg_quality)?;
    Ok(clone.data.len())
}

pub fn txst_split_rgba(tex: &TxstTexture) -> Result<(Vec<u8>, Vec<u8>)> {
    let rgba = tex.decode_rgba()?;
    let pixel_count = usize::from(tex.width) * usize::from(tex.height);
    let mut rgb = Vec::with_capacity(pixel_count * 3);
    let mut alpha = Vec::with_capacity(pixel_count);
    for px in rgba.as_chunks::<4>().0 {
        rgb.extend_from_slice(&px[0..3]);
        alpha.push(px[3]);
    }
    Ok((rgb, alpha))
}

pub fn txst_merge_rgb_and_alpha(
    rgb_img: &LoadedImage,
    alpha_w: u32,
    alpha_h: u32,
    alpha_luma: &[u8],
    jpeg_quality: Option<u8>,
) -> Result<TxstTexture> {
    if rgb_img.width == 0 || rgb_img.height == 0 || alpha_w == 0 || alpha_h == 0 {
        bail!("Merge images must have non-zero dimensions");
    }
    let w = u16::try_from(rgb_img.width)
        .map_err(|_| anyhow!("Image width {} exceeds 65535", rgb_img.width))?;
    let h = u16::try_from(rgb_img.height)
        .map_err(|_| anyhow!("Image height {} exceeds 65535", rgb_img.height))?;
    if w > TxstTexture::MAX_DIMENSION || h > TxstTexture::MAX_DIMENSION {
        bail!(
            "Image dimensions {}x{} exceed maximum {}x{}",
            w,
            h,
            TxstTexture::MAX_DIMENSION,
            TxstTexture::MAX_DIMENSION
        );
    }
    let expected_rgba = rgb_img.validated_rgba_len()?;
    let aw =
        usize::try_from(alpha_w).map_err(|_| anyhow!("Alpha width {alpha_w} overflows usize"))?;
    let ah =
        usize::try_from(alpha_h).map_err(|_| anyhow!("Alpha height {alpha_h} overflows usize"))?;
    let expected_alpha = aw
        .checked_mul(ah)
        .ok_or_else(|| anyhow!("Alpha dimensions {alpha_w}x{alpha_h} overflow"))?;
    if alpha_luma.len() != expected_alpha {
        bail!(
            "Alpha buffer length {} != expected {expected_alpha} ({alpha_w}x{alpha_h})",
            alpha_luma.len()
        );
    }

    let rw = rgb_img.width as usize;
    let rh = rgb_img.height as usize;
    let mut rgba = Vec::with_capacity(expected_rgba);
    for y in 0..rh {
        let ay = if ah == rh {
            y
        } else {
            (((y as f32 + 0.5) * (ah as f32 / rh as f32)).floor() as usize).min(ah - 1)
        };
        for x in 0..rw {
            let ax = if aw == rw {
                x
            } else {
                (((x as f32 + 0.5) * (aw as f32 / rw as f32)).floor() as usize).min(aw - 1)
            };
            let off = (y * rw + x) * 4;
            let a = alpha_luma[ay * aw + ax];
            rgba.extend_from_slice(&[
                rgb_img.rgba[off],
                rgb_img.rgba[off + 1],
                rgb_img.rgba[off + 2],
                a,
            ]);
        }
    }

    match jpeg_quality {
        Some(q) => Ok(TxstTexture::encode_jpeg_rgba(w, h, &rgba, q)?),
        None => Ok(TxstTexture {
            format: TxstFormat::RawRgba32,
            flags: 0,
            width: w,
            height: h,
            metadata: [0; 3],
            data: rgba,
        }),
    }
}

pub fn txst_encode_from_image(
    img: &LoadedImage,
    jpeg_quality: Option<u8>,
    force_luma: bool,
) -> Result<TxstTexture> {
    let w =
        u16::try_from(img.width).map_err(|_| anyhow!("Image width {} exceeds 65535", img.width))?;
    let h = u16::try_from(img.height)
        .map_err(|_| anyhow!("Image height {} exceeds 65535", img.height))?;
    if w == 0 || h == 0 || w > TxstTexture::MAX_DIMENSION || h > TxstTexture::MAX_DIMENSION {
        bail!(
            "Image dimensions {}x{} out of range 1..={}",
            w,
            h,
            TxstTexture::MAX_DIMENSION
        );
    }
    img.validated_rgba_len()?;
    if force_luma {
        let luma = img.to_luma();
        return match jpeg_quality {
            Some(q) => Ok(TxstTexture::encode_jpeg_luma(w, h, &luma, q)?),
            None => Ok(TxstTexture {
                format: TxstFormat::Raw8,
                flags: 0,
                width: w,
                height: h,
                metadata: [0; 3],
                data: luma,
            }),
        };
    }
    if img.has_non_opaque_alpha() {
        match jpeg_quality {
            Some(q) => Ok(TxstTexture::encode_jpeg_rgba(w, h, &img.rgba, q)?),
            None => Ok(TxstTexture {
                format: TxstFormat::RawRgba32,
                flags: 0,
                width: w,
                height: h,
                metadata: [0; 3],
                data: img.rgba.clone(),
            }),
        }
    } else {
        let rgb = img.to_rgb();
        match jpeg_quality {
            Some(q) => Ok(TxstTexture::encode_jpeg_rgb(w, h, &rgb, q)?),
            None => Ok(TxstTexture {
                format: TxstFormat::RawRgb24,
                flags: 0,
                width: w,
                height: h,
                metadata: [0; 3],
                data: rgb,
            }),
        }
    }
}

pub fn run_collapse_terrain_detail(
    project: &mut PluginProject,
    catalog: Option<&TagCatalog>,
    terrain_id: FourCC,
    detail_id: FourCC,
    output_id: FourCC,
    output_name: &str,
    quality: u8,
) -> Result<TagKey> {
    let txst_group = FourCC(*b"txst");
    let (_, _, terrain_bytes) =
        project.resolve_tag(catalog, TagKey::new(txst_group, terrain_id))?;
    let (_, _, detail_bytes) = project.resolve_tag(catalog, TagKey::new(txst_group, detail_id))?;
    let terrain_txst = TxstTag::from_bytes(&terrain_bytes)?;
    let detail_txst = TxstTag::from_bytes(&detail_bytes)?;
    let collapsed = collapse_terrain_detail(&terrain_txst, &detail_txst, quality.clamp(1, 100))?;
    let out_bytes = collapsed.to_bytes()?;
    let out_key = TagKey::new(txst_group, output_id);
    if project.contains(out_key) {
        project.replace_tag_data(out_key, out_bytes);
    } else {
        let name = if output_name.trim().is_empty() {
            format!("Collapsed {terrain_id}")
        } else {
            output_name.trim().to_owned()
        };
        project.create_tag(txst_group, output_id, &name)?;
        project.replace_tag_data(out_key, out_bytes);
    }
    Ok(out_key)
}

#[derive(Clone, Copy, Debug, PartialEq, Eq)]
pub enum RecompressScope {
    SelectedLayer,
    SelectedStack,
    AllStacks,
}

#[derive(Clone, Debug)]
pub enum TxstUiAction {
    Apply { bytes: Vec<u8>, status: String },
    Revert,
    CopyToPlugin,
    ImportReplaceLayer { stack_idx: usize, layer_idx: usize },
    ExportLayerPng { stack_idx: usize, layer_idx: usize },
    SplitRgbaPng { stack_idx: usize, layer_idx: usize },
    MergeRgbAlpha { stack_idx: usize, layer_idx: usize },
    OpenCollapseDetailDialog,
    Error(String),
}

pub struct TxstEditorState {
    pub txst: TxstTag,
    pub selected_stack: usize,
    pub selected_layer: usize,
    pub dirty: bool,
    pub recompress_use_jpeg: bool,
    pub recompress_quality: u8,
    pub recompress_scope: RecompressScope,
    preview_cache_key: Option<(usize, usize, u64)>,
    preview_texture: Option<TextureHandle>,
    preview_error: Option<String>,
    size_preview_key: Option<(usize, usize, bool, u8, u64)>,
    size_preview_bytes: Option<usize>,
    revision: u64,
}

impl TxstEditorState {
    pub fn from_bytes(data: &[u8]) -> Result<Self> {
        let txst = TxstTag::from_bytes(data)?;
        Ok(Self {
            txst,
            selected_stack: 0,
            selected_layer: 0,
            dirty: false,
            recompress_use_jpeg: true,
            recompress_quality: 85,
            recompress_scope: RecompressScope::SelectedLayer,
            preview_cache_key: None,
            preview_texture: None,
            preview_error: None,
            size_preview_key: None,
            size_preview_bytes: None,
            revision: 1,
        })
    }

    pub fn bump_revision(&mut self) {
        self.revision = self.revision.wrapping_add(1);
        self.preview_cache_key = None;
        self.size_preview_key = None;
    }

    pub fn clamp_selection(&mut self) {
        if self.txst.stacks.is_empty() {
            self.selected_stack = 0;
            self.selected_layer = 0;
            return;
        }
        self.selected_stack = self.selected_stack.min(self.txst.stacks.len() - 1);
        let layer_len = self.txst.stacks[self.selected_stack].textures.len();
        if layer_len == 0 {
            self.selected_layer = 0;
        } else {
            self.selected_layer = self.selected_layer.min(layer_len - 1);
        }
    }

    pub fn current_texture(&self) -> Option<&TxstTexture> {
        self.txst
            .stacks
            .get(self.selected_stack)
            .and_then(|s| s.textures.get(self.selected_layer))
    }

    pub fn current_texture_mut(&mut self) -> Option<&mut TxstTexture> {
        self.txst
            .stacks
            .get_mut(self.selected_stack)
            .and_then(|s| s.textures.get_mut(self.selected_layer))
    }

    fn ensure_preview(&mut self, ctx: &egui::Context, tag_key: TagKey) {
        self.clamp_selection();
        let cache_key = (self.selected_stack, self.selected_layer, self.revision);
        if self.preview_cache_key == Some(cache_key) {
            return;
        }
        self.preview_cache_key = Some(cache_key);
        self.preview_texture = None;
        self.preview_error = None;

        let Some(tex) = self.current_texture() else {
            return;
        };
        if tex.width == 0 || tex.height == 0 {
            self.preview_error = Some("Texture has zero dimensions".to_owned());
            return;
        }
        match tex.decode_rgba() {
            Ok(rgba) => {
                let image = ColorImage::from_rgba_unmultiplied(
                    [usize::from(tex.width), usize::from(tex.height)],
                    &rgba,
                );
                let handle = ctx.load_texture(
                    format!(
                        "txst_edit_{}_{}_{}_{}_{}",
                        tag_key.id,
                        self.selected_stack,
                        self.selected_layer,
                        tex.width,
                        self.revision
                    ),
                    image,
                    TextureOptions::LINEAR,
                );
                self.preview_texture = Some(handle);
            }
            Err(e) => {
                self.preview_error = Some(format!("Decode failed: {e}"));
            }
        }
    }

    fn ensure_size_preview(&mut self) {
        let key = (
            self.selected_stack,
            self.selected_layer,
            self.recompress_use_jpeg,
            self.recompress_quality,
            self.revision,
        );
        if self.size_preview_key == Some(key) {
            return;
        }
        self.size_preview_key = Some(key);
        let quality = self.recompress_use_jpeg.then_some(self.recompress_quality);
        self.size_preview_bytes = self
            .current_texture()
            .and_then(|t| txst_preview_recompressed_size(t, quality).ok());
    }

    pub fn render_ui(
        &mut self,
        ui: &mut egui::Ui,
        tag_key: TagKey,
        read_only: bool,
        actions: &mut Vec<TxstUiAction>,
    ) {
        let ctx = ui.ctx().clone();
        let palette = BallisticPalette::for_ui(ui);
        self.ensure_preview(&ctx, tag_key);
        self.ensure_size_preview();

        ui.horizontal_wrapped(|ui| {
            if read_only {
                if ui
                    .add(
                        egui::Button::new(
                            RichText::new("Copy to Active Plugin to Edit")
                                .strong()
                                .color(palette.primary_btn_text),
                        )
                        .fill(palette.primary_btn_bg),
                    )
                    .clicked()
                {
                    actions.push(TxstUiAction::CopyToPlugin);
                }
            } else {
                if ui
                    .add_enabled(self.dirty, egui::Button::new("Apply Changes"))
                    .clicked()
                {
                    match self.txst.to_bytes() {
                        Ok(bytes) => {
                            self.dirty = false;
                            actions.push(TxstUiAction::Apply {
                                bytes,
                                status: format!("Saved txst {tag_key}"),
                            });
                        }
                        Err(e) => actions.push(TxstUiAction::Error(format!(
                            "Failed to serialize txst: {e}"
                        ))),
                    }
                }
                if ui
                    .add_enabled(self.dirty, egui::Button::new("Revert"))
                    .clicked()
                {
                    actions.push(TxstUiAction::Revert);
                }
            }
            if ui.button("Collapse Terrain Detail...").clicked() {
                actions.push(TxstUiAction::OpenCollapseDetailDialog);
            }
            if self.dirty {
                ui.colored_label(palette.status_warn_text, "Modified");
            }
        });
        ui.separator();

        let avail = ui.available_size();
        let left_w = 210.0f32.min((avail.x * 0.24).max(160.0));
        let right_w = 290.0f32.min((avail.x * 0.34).max(220.0));
        let center_w = (avail.x - left_w - right_w - 24.0).max(200.0);

        ui.horizontal_top(|ui| {
            ui.vertical(|ui| {
                ui.set_width(left_w);
                ui.horizontal(|ui| {
                    ui.label(
                        RichText::new(format!("Stacks ({})", self.txst.stacks.len())).strong(),
                    );
                    if !read_only && ui.small_button("+ Stack").clicked() {
                        let rgb = vec![0x80u8; 16 * 16 * 3];
                        if let Ok(tex) = TxstTexture::encode_jpeg_rgb(16, 16, &rgb, 85) {
                            self.txst.stacks.push(TxstStack {
                                flags: 0,
                                textures: vec![tex],
                            });
                            self.selected_stack = self.txst.stacks.len() - 1;
                            self.selected_layer = 0;
                            self.dirty = true;
                            self.bump_revision();
                        }
                    }
                    if !read_only
                        && self.txst.stacks.len() > 1
                        && ui.small_button("-").on_hover_text("Remove stack").clicked()
                    {
                        self.txst.stacks.remove(self.selected_stack);
                        self.clamp_selection();
                        self.dirty = true;
                        self.bump_revision();
                    }
                });
                egui::ScrollArea::vertical()
                    .id_salt(("txst_stacks", tag_key.id.0))
                    .max_height(180.0)
                    .show(ui, |ui| {
                        let stack_counts: Vec<usize> =
                            self.txst.stacks.iter().map(|s| s.textures.len()).collect();
                        for (si, count) in stack_counts.into_iter().enumerate() {
                            let label = format!(
                                "Stack {si} ({count} layer{})",
                                if count == 1 { "" } else { "s" }
                            );
                            if ui
                                .selectable_label(self.selected_stack == si, label)
                                .clicked()
                            {
                                self.selected_stack = si;
                                self.selected_layer = 0;
                                self.clamp_selection();
                            }
                        }
                    });

                ui.add_space(8.0);
                ui.separator();

                let layer_count = self
                    .txst
                    .stacks
                    .get(self.selected_stack)
                    .map_or(0, |s| s.textures.len());
                ui.horizontal(|ui| {
                    ui.label(RichText::new(format!("Layers ({layer_count})")).strong());
                    if !read_only
                        && ui.small_button("+ Layer").clicked()
                        && let Some(stack) = self.txst.stacks.get_mut(self.selected_stack)
                    {
                        let luma = vec![0xffu8; 16 * 16];
                        if let Ok(mut tex) = TxstTexture::encode_jpeg_luma(16, 16, &luma, 85) {
                            tex.flags = (u16::from(TxstUseKind::DetailMask as u8) << 8)
                                | (stack.textures.len().saturating_sub(1) as u16 & 0xff);
                            stack.textures.push(tex);
                            self.selected_layer = stack.textures.len() - 1;
                            self.dirty = true;
                            self.bump_revision();
                        }
                    }
                    if !read_only
                        && layer_count > 1
                        && ui.small_button("-").on_hover_text("Remove layer").clicked()
                        && let Some(stack) = self.txst.stacks.get_mut(self.selected_stack)
                    {
                        stack.textures.remove(self.selected_layer);
                        self.clamp_selection();
                        self.dirty = true;
                        self.bump_revision();
                    }
                });
                egui::ScrollArea::vertical()
                    .id_salt(("txst_layers", tag_key.id.0))
                    .max_height(220.0)
                    .show(ui, |ui| {
                        if let Some(stack) = self.txst.stacks.get(self.selected_stack) {
                            for (li, tex) in stack.textures.iter().enumerate() {
                                let info = txst_texture_info(tex);
                                let label = format!(
                                    "[{li}] {}x{} {}",
                                    tex.width,
                                    tex.height,
                                    info.use_kind.label()
                                );
                                if ui
                                    .selectable_label(self.selected_layer == li, label)
                                    .clicked()
                                {
                                    self.selected_layer = li;
                                }
                            }
                        }
                    });
            });

            ui.separator();

            ui.vertical(|ui| {
                ui.set_width(center_w);
                if let Some(tex) = self.current_texture() {
                    ui.horizontal_wrapped(|ui| {
                        ui.label(RichText::new(format!("{} x {}", tex.width, tex.height)).strong());
                        ui.label(format!("| {}", txst_format_label(tex.format)));
                        ui.label(format!("| {} bytes", tex.data.len()));
                        ui.label(format!("| flags {:#06x}", tex.flags));
                    });
                    ui.add_space(6.0);
                    if let Some(handle) = &self.preview_texture {
                        let max_w = (center_w - 12.0).max(128.0);
                        let max_h = (avail.y - 120.0).clamp(180.0, 520.0);
                        let aspect = f32::from(tex.width) / f32::from(tex.height).max(1.0);
                        let mut draw_w = max_w.min(f32::from(tex.width) * 2.0);
                        let mut draw_h = draw_w / aspect;
                        if draw_h > max_h {
                            draw_h = max_h;
                            draw_w = draw_h * aspect;
                        }
                        ui.image(egui::load::SizedTexture::new(
                            handle.id(),
                            Vec2::new(draw_w.max(32.0), draw_h.max(32.0)),
                        ));
                    } else if let Some(err) = &self.preview_error {
                        ui.colored_label(palette.status_error_text, err);
                    }
                    ui.add_space(8.0);
                    ui.horizontal_wrapped(|ui| {
                        let si = self.selected_stack;
                        let li = self.selected_layer;
                        if ui
                            .add_enabled(!read_only, egui::Button::new("Import / Replace..."))
                            .clicked()
                        {
                            actions.push(TxstUiAction::ImportReplaceLayer {
                                stack_idx: si,
                                layer_idx: li,
                            });
                        }
                        if ui.button("Export PNG...").clicked() {
                            actions.push(TxstUiAction::ExportLayerPng {
                                stack_idx: si,
                                layer_idx: li,
                            });
                        }
                        if ui.button("Split RGBA...").clicked() {
                            actions.push(TxstUiAction::SplitRgbaPng {
                                stack_idx: si,
                                layer_idx: li,
                            });
                        }
                        if ui
                            .add_enabled(!read_only, egui::Button::new("Merge RGB + A..."))
                            .clicked()
                        {
                            actions.push(TxstUiAction::MergeRgbAlpha {
                                stack_idx: si,
                                layer_idx: li,
                            });
                        }
                    });
                } else {
                    ui.label("No texture layer selected.");
                }
            });

            ui.separator();

            ui.vertical(|ui| {
                ui.set_width(right_w);
                ui.label(RichText::new("Texture Info").strong());
                ui.add_enabled_ui(!read_only, |ui| {
                    if let Some(stack) = self.txst.stacks.get_mut(self.selected_stack) {
                        let mut no_down = (stack.flags & TXST_STACK_FLAG_DO_NOT_DOWNSAMPLE) != 0;
                        if ui
                            .checkbox(&mut no_down, "Do Not Downsample (Stack)")
                            .changed()
                        {
                            if no_down {
                                stack.flags |= TXST_STACK_FLAG_DO_NOT_DOWNSAMPLE;
                            } else {
                                stack.flags &= !TXST_STACK_FLAG_DO_NOT_DOWNSAMPLE;
                            }
                            self.dirty = true;
                        }
                    }

                    if let Some(tex) = self.current_texture_mut() {
                        let mut info = txst_texture_info(tex);
                        let mut info_changed = false;

                        egui::ComboBox::from_id_salt(("txst_use_kind", tag_key.id.0))
                            .selected_text(info.use_kind.label())
                            .show_ui(ui, |ui| {
                                for kind in TxstUseKind::ALL {
                                    if ui
                                        .selectable_value(&mut info.use_kind, kind, kind.label())
                                        .changed()
                                    {
                                        info_changed = true;
                                    }
                                }
                            });

                        let mut team_logo = info.use_kind == TxstUseKind::TeamLogoMask;
                        if ui.checkbox(&mut team_logo, "Apply Team Logo").changed() {
                            info.use_kind = if team_logo {
                                TxstUseKind::TeamLogoMask
                            } else {
                                TxstUseKind::BaseColor
                            };
                            info_changed = true;
                        }

                        egui::Grid::new(("txst_meta_grid", tag_key.id.0))
                            .num_columns(3)
                            .spacing([6.0, 4.0])
                            .show(ui, |ui| {
                                ui.label("Layer");
                                info_changed |= ui
                                    .add(egui::DragValue::new(&mut info.layer_index))
                                    .changed();
                                ui.end_row();

                                ui.label("Origin X / Y");
                                info_changed |=
                                    ui.add(egui::DragValue::new(&mut info.origin[0])).changed();
                                info_changed |=
                                    ui.add(egui::DragValue::new(&mut info.origin[1])).changed();
                                ui.end_row();

                                ui.label("dU X / Y");
                                info_changed |=
                                    ui.add(egui::DragValue::new(&mut info.du[0])).changed();
                                info_changed |=
                                    ui.add(egui::DragValue::new(&mut info.du[1])).changed();
                                ui.end_row();

                                ui.label("dV X / Y");
                                info_changed |=
                                    ui.add(egui::DragValue::new(&mut info.dv[0])).changed();
                                info_changed |=
                                    ui.add(egui::DragValue::new(&mut info.dv[1])).changed();
                                ui.end_row();
                            });

                        if info_changed {
                            set_txst_texture_info(tex, info);
                            self.dirty = true;
                        }
                    }
                });

                ui.add_space(10.0);
                ui.separator();
                ui.label(RichText::new("Recompress Texture").strong());

                ui.horizontal(|ui| {
                    ui.radio_value(&mut self.recompress_use_jpeg, true, "JPEG");
                    ui.radio_value(&mut self.recompress_use_jpeg, false, "Uncompressed");
                });
                if self.recompress_use_jpeg {
                    ui.add(
                        egui::Slider::new(&mut self.recompress_quality, 1..=100).text("Quality"),
                    );
                }
                if let Some(est) = self.size_preview_bytes {
                    let cur = self.current_texture().map_or(0, |t| t.data.len());
                    ui.label(
                        RichText::new(format!("Estimated layer size: {est} B (current: {cur} B)"))
                            .small(),
                    );
                }
                ui.radio_value(
                    &mut self.recompress_scope,
                    RecompressScope::SelectedLayer,
                    "Selected layer only",
                );
                ui.radio_value(
                    &mut self.recompress_scope,
                    RecompressScope::SelectedStack,
                    "All textures in stack",
                );
                ui.radio_value(
                    &mut self.recompress_scope,
                    RecompressScope::AllStacks,
                    "All stacks in tag",
                );

                if ui
                    .add_enabled(!read_only, egui::Button::new("Recompress Now"))
                    .clicked()
                {
                    let quality = self.recompress_use_jpeg.then_some(self.recompress_quality);
                    let res = match self.recompress_scope {
                        RecompressScope::SelectedLayer => self
                            .current_texture_mut()
                            .ok_or_else(|| anyhow!("No texture selected"))
                            .and_then(|t| txst_recompress_texture(t, quality)),
                        RecompressScope::SelectedStack => self
                            .txst
                            .stacks
                            .get_mut(self.selected_stack)
                            .ok_or_else(|| anyhow!("No stack selected"))
                            .and_then(|s| txst_recompress_stack(s, quality)),
                        RecompressScope::AllStacks => txst_recompress_all(&mut self.txst, quality),
                    };
                    match res {
                        Ok(()) => {
                            self.dirty = true;
                            self.bump_revision();
                        }
                        Err(e) => {
                            actions.push(TxstUiAction::Error(format!("Recompress failed: {e}")))
                        }
                    }
                }
            });
        });
    }
}
